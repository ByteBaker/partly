// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

// Package partly downloads policies and evaluates flags locally through Rust.
package partly

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

type Decision string

const (
	Enabled  Decision = "enabled"
	Disabled Decision = "disabled"
)

var (
	ErrFlagNotFound   = errors.New("flag not found")
	ErrInvalidContext = errors.New("invalid context")
	ErrContextType    = errors.New("wrong context type")
	ErrResultType     = errors.New("wrong result type")
	ErrNamedType      = errors.New("wrong named result type")
	ErrPolicyNotReady = errors.New("no policy loaded; call Init first")
	ErrKeyRevoked     = errors.New("API Key revoked; build a new client with a valid key")
	ErrAuthentication = errors.New("API Key rejected")
	ErrInvalidPolicy  = errors.New("invalid policy")
	ErrRefresh        = errors.New("policy request failed")
	ErrClientClosed   = errors.New("client is closed")
)

// Error provides structured context details without including context values.
type Error struct {
	Kind         error
	Message      string
	FlagKey      string
	K            string
	Op           string
	ExpectedType string
	ActualType   string
}

func (e *Error) Error() string { return e.Kind.Error() + ": " + e.Message }
func (e *Error) Unwrap() error { return e.Kind }
func (e *Error) Is(target error) bool {
	return e.Kind == target || (e.Kind == ErrContextType && target == ErrInvalidContext) || (e.Kind == ErrNamedType && target == ErrResultType)
}

type ClientBuilder struct {
	url, key, ca, environment, applicationID, cacheDir string
	cacheConfigured                                    bool
	interval, timeout                                  time.Duration
}

func NewClientBuilder() *ClientBuilder {
	return &ClientBuilder{interval: 30 * time.Second, timeout: 5 * time.Second}
}
func (b *ClientBuilder) URL(value string) *ClientBuilder           { b.url = value; return b }
func (b *ClientBuilder) SecretKey(value string) *ClientBuilder     { b.key = value; return b }
func (b *ClientBuilder) Environment(value string) *ClientBuilder   { b.environment = value; return b }
func (b *ClientBuilder) ApplicationID(value string) *ClientBuilder { b.applicationID = value; return b }
func (b *ClientBuilder) CacheDir(path string) *ClientBuilder {
	b.cacheDir, b.cacheConfigured = path, true
	return b
}
func (b *ClientBuilder) CABundle(value string) *ClientBuilder { b.ca = value; return b }
func (b *ClientBuilder) PollInterval(value time.Duration) *ClientBuilder {
	b.interval = value
	return b
}
func (b *ClientBuilder) Timeout(value time.Duration) *ClientBuilder { b.timeout = value; return b }
func (b *ClientBuilder) Build() (*Client, error) {
	u, err := url.Parse(b.url)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Hostname() == "" ||
		u.User != nil || (u.Path != "" && u.Path != "/") || strings.ContainsAny(b.url, "?#\\") ||
		strings.ContainsFunc(b.url, func(r rune) bool { return r <= 32 || r == 127 }) {
		return nil, errors.New("supply an HTTP(S) origin without credentials or a path")
	}
	if u.Port() != "" {
		port, err := strconv.Atoi(u.Port())
		if err != nil || port < 1 || port > 65535 {
			return nil, errors.New("invalid URL port")
		}
	}
	if b.key == "" || strings.ContainsFunc(b.key, func(r rune) bool { return r < 33 || r > 126 }) {
		return nil, errors.New("supply a nonempty ASCII API Key without whitespace")
	}
	for _, value := range []string{b.environment, b.applicationID} {
		if len(value) == 0 || len(value) > 64 || strings.ContainsFunc(value, func(r rune) bool { return !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '_' || r == '-') }) {
			return nil, errors.New("supply an environment name and application ID")
		}
	}
	if b.interval <= 0 || b.timeout <= 0 {
		return nil, errors.New("interval and timeout must be positive")
	}
	var cache *policyCache
	if b.cacheConfigured {
		if b.cacheDir == "" || strings.ContainsRune(b.cacheDir, 0) {
			return nil, errors.New("supply a nonempty cache directory path")
		}
		cache = newCache(b)
		if cache == nil {
			return nil, errors.New("invalid cache origin or directory")
		}
	}
	ctx, cancel := context.WithCancel(context.Background())
	return &Client{cache: cache, wakePoll: make(chan struct{}, 1), config: *b, serial: make(chan struct{}, 1), stopped: ctx, cancel: cancel, usage: usageState{last: time.Now()}}, nil
}

// Client is safe for concurrent use. Do not copy it after construction.
type Client struct {
	config      ClientBuilder
	mu          sync.RWMutex
	policy      *snapshot
	etag        string
	closed      bool
	revoked     bool
	lastError   error
	cache       *policyCache
	cacheError  error
	confirmedAt time.Time
	http        *http.Client
	serial      chan struct{}
	stopped     context.Context
	cancel      context.CancelFunc
	poller      sync.WaitGroup
	wakePoll    chan struct{}
	nextPoll    time.Time
	failures    int
	usage       usageState
}

func (c *Client) acquire(ctx context.Context) error {
	select {
	case c.serial <- struct{}{}:
		return nil
	case <-ctx.Done():
		return ctx.Err()
	}
}
func (c *Client) release() { <-c.serial }
func (c *Client) open() error {
	c.mu.RLock()
	defer c.mu.RUnlock()
	if c.revoked {
		return ErrKeyRevoked
	}
	if c.closed {
		return ErrClientClosed
	}
	return nil
}

func (c *Client) Init(ctx context.Context) error {
	if err := c.acquire(ctx); err != nil {
		return err
	}
	defer c.release()
	if err := c.open(); err != nil {
		return err
	}
	c.mu.RLock()
	ready := c.policy != nil
	c.mu.RUnlock()
	if ready {
		return nil
	}
	if _, err := c.cacheOp("check", "", nil); err != nil {
		return err
	}
	if err := c.open(); err != nil {
		return err
	}
	if c.http == nil {
		transport := &http.Transport{
			DisableCompression: true,
			ForceAttemptHTTP2:  true,
			IdleConnTimeout:    90 * time.Second,
			TLSClientConfig:    &tls.Config{MinVersion: tls.VersionTLS12},
		}
		if c.config.ca != "" {
			pem, err := os.ReadFile(c.config.ca)
			if err != nil {
				return &Error{Kind: ErrRefresh, Message: "Cannot read CA bundle"}
			}
			roots := x509.NewCertPool()
			if !roots.AppendCertsFromPEM(pem) {
				return &Error{Kind: ErrRefresh, Message: "Invalid CA bundle"}
			}
			transport.TLSClientConfig.RootCAs = roots
		}
		c.http = &http.Client{Timeout: c.config.timeout, Transport: transport,
			CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	}
	if _, err := c.download(ctx); err != nil {
		var transient *transientError
		if c.cache == nil || !errors.As(err, &transient) || ctx.Err() != nil {
			return err
		}
		cached, cacheErr := c.cacheOp("load", "", nil)
		if cacheErr != nil {
			return cacheErr
		}
		if cached.ETag == "" {
			return err
		}
		policy, parseErr := c.parse([]byte(cached.Body))
		if parseErr != nil {
			if err := c.open(); err != nil {
				return err
			}
			if err := ctx.Err(); err != nil {
				return err
			}
			c.mu.Lock()
			c.cacheError = errors.New("invalid cache")
			c.mu.Unlock()
			return err
		}
		if err := c.accept(ctx, policy, cached.ETag, time.Unix(cached.ConfirmedAt, 0)); err != nil {
			return err
		}
	}
	c.startPoller()
	return nil
}

func (c *Client) Refresh(ctx context.Context) (bool, error) {
	return c.refresh(ctx, false)
}

func (c *Client) refresh(ctx context.Context, scheduled bool) (bool, error) {
	if err := c.acquire(ctx); err != nil {
		return false, err
	}
	defer c.release()
	if err := c.open(); err != nil {
		return false, err
	}
	c.mu.RLock()
	ready := c.policy != nil
	deferPoll := scheduled && time.Now().Before(c.nextPoll)
	c.mu.RUnlock()
	if deferPoll {
		return false, nil
	}
	if !ready {
		return false, ErrPolicyNotReady
	}
	return c.download(ctx)
}

func (c *Client) download(ctx context.Context) (updated bool, failure error) {
	defer func() {
		c.mu.Lock()
		if c.revoked {
			failure = ErrKeyRevoked
			updated = false
		}
		c.lastError = failure
		c.scheduleLocked(failure)
		c.mu.Unlock()
	}()
	ctx, cancel := context.WithCancel(ctx)
	stop := context.AfterFunc(c.stopped, cancel)
	defer func() { stop(); cancel() }()
	request, err := http.NewRequestWithContext(ctx, "GET", strings.TrimSuffix(c.config.url, "/")+"/api/policy", nil)
	if err != nil {
		return false, ErrRefresh
	}
	request.Header.Set("Authorization", "Bearer "+c.config.key)
	request.Header.Set("X-Partly-Environment", c.config.environment)
	request.Header.Set("X-Partly-Application", c.config.applicationID)
	c.mu.RLock()
	etag := c.etag
	if c.cacheError != nil {
		etag = ""
	}
	c.mu.RUnlock()
	if etag != "" {
		request.Header.Set("If-None-Match", etag)
	}
	response, err := c.http.Do(request)
	if err != nil {
		if err := c.open(); err != nil {
			return false, err
		}
		if ctx.Err() != nil {
			return false, ctx.Err()
		}
		var network net.Error
		var dns *net.DNSError
		if errors.As(err, &dns) || (errors.As(err, &network) && network.Timeout()) || errors.Is(err, syscall.ECONNREFUSED) ||
			errors.Is(err, syscall.ECONNRESET) || errors.Is(err, syscall.EHOSTUNREACH) || errors.Is(err, syscall.ENETUNREACH) ||
			errors.Is(err, syscall.EPIPE) || errors.Is(err, io.EOF) {
			return false, &transientError{}
		}
		return false, &Error{Kind: ErrRefresh, Message: "Network, timeout, or TLS failure"}
	}
	defer response.Body.Close()
	switch response.StatusCode {
	case 401, 403:
		if response.StatusCode == 401 && response.Header.Get("X-Partly-Error") == "key_revoked" {
			c.revoke()
			return false, ErrKeyRevoked
		}
		return false, ErrAuthentication
	case 304:
		tag := response.Header.Get("ETag")
		if etag == "" || (tag != "" && tag != etag) {
			return false, ErrInvalidPolicy
		}
		if _, err := c.cacheOp("confirm", etag, nil); err != nil {
			return false, err
		}
		c.mu.Lock()
		if !c.revoked && !c.closed {
			c.confirmedAt = time.Now()
		}
		c.mu.Unlock()
		return false, c.open()
	case 200:
	default:
		if response.StatusCode == 429 || (response.StatusCode >= 500 && response.StatusCode < 600) {
			return false, &transientError{delay: retryAfter(response.Header.Get("Retry-After"))}
		}
		return false, ErrRefresh
	}
	tag := response.Header.Get("ETag")
	if !validETag(tag) {
		return false, ErrInvalidPolicy
	}
	body, err := io.ReadAll(io.LimitReader(response.Body, 1024*1024+1))
	if err != nil {
		if ctx.Err() != nil {
			return false, ctx.Err()
		}
		return false, &transientError{}
	}
	if len(body) > 1024*1024 {
		return false, ErrInvalidPolicy
	}
	policy, err := c.parse(body)
	if err != nil {
		return false, err
	}
	if err := ctx.Err(); err != nil {
		return false, err
	}
	if _, err := c.cacheOp("save", tag, body); err != nil {
		return false, err
	}
	if err := c.accept(ctx, policy, tag, time.Now()); err != nil {
		return false, err
	}
	return true, nil
}

func (c *Client) parse(body []byte) (*snapshot, error) {
	policy, err := newSnapshot(body)
	if err != nil {
		return nil, err
	}
	var scope []string
	if json.Unmarshal([]byte(policy.scope), &scope) != nil || len(scope) != 3 || scope[1] != c.config.environment || scope[2] != c.config.applicationID {
		return nil, ErrInvalidPolicy
	}
	c.mu.RLock()
	defer c.mu.RUnlock()
	if c.policy != nil && c.policy.scope != policy.scope {
		return nil, ErrInvalidPolicy
	}
	return policy, nil
}

func (c *Client) accept(ctx context.Context, policy *snapshot, tag string, confirmed time.Time) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.revoked {
		return ErrKeyRevoked
	}
	if c.closed {
		return ErrClientClosed
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	c.confirmedAt = confirmed
	if c.policy == nil {
		c.usage.last = time.Now()
	}
	c.policy, c.etag = policy, tag
	c.usage.prune(policy)
	return nil
}

func validETag(tag string) bool {
	return len(tag) >= 3 && tag[0] == '"' && tag[len(tag)-1] == '"' &&
		!strings.ContainsFunc(tag[1:len(tag)-1], func(r rune) bool { return r < 33 || r > 126 || r == '"' })
}

func (c *Client) Evaluate(flag string, context map[string]any) (Decision, error) {
	result, err := c.Resolve(flag, context, "boolean", "")
	if err != nil {
		return "", err
	}
	if result.Value == true {
		return Enabled, nil
	}
	return Disabled, nil
}

// Resolve evaluates a built-in kind, or a named type with an exact expectedType.
func (c *Client) Resolve(flag string, context map[string]any, kind, expectedType string) (Resolution, error) {
	policy, err := c.evaluationSnapshot()
	if err != nil {
		return Resolution{}, err
	}
	decision, err := policy.resolve(flag, context, kind, expectedType, nil)
	if !errors.Is(err, ErrFlagNotFound) {
		c.mu.Lock()
		if !c.closed && !c.revoked && (c.policy == policy || (c.policy != nil && c.policy.hasFlag(flag))) {
			c.recordUsageLocked(flag)
		}
		c.mu.Unlock()
	}
	return decision, err
}

// Explain returns the value and its rollout details without recording usage.
func (c *Client) Explain(flag string, context map[string]any) (Explanation, error) {
	policy, err := c.evaluationSnapshot()
	if err != nil {
		return Explanation{}, err
	}
	var explanation Explanation
	if _, err := policy.resolve(flag, context, "", "", &explanation); err != nil {
		return Explanation{}, err
	}
	return explanation, nil
}

func (c *Client) evaluationSnapshot() (*snapshot, error) {
	c.mu.RLock()
	defer c.mu.RUnlock()
	if c.revoked {
		return nil, ErrKeyRevoked
	}
	if c.policy == nil {
		return nil, ErrPolicyNotReady
	}
	return c.policy, nil
}

func (c *Client) LastRefreshError() error {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.lastError
}

// HasFlag checks the loaded policy without evaluating context. Unavailable policies return an error.
func (c *Client) HasFlag(flag string) (bool, error) {
	policy, err := c.evaluationSnapshot()
	if err != nil {
		return false, err
	}
	return policy.hasFlag(flag), nil
}

func (c *Client) Close(ctx context.Context) error {
	c.mu.Lock()
	c.closed = true
	c.cancel()
	done := c.usage.done
	if c.usage.cancel != nil {
		c.usage.cancel()
	}
	c.usage.queue, c.usage.set = nil, nil
	c.mu.Unlock()
	if err := c.acquire(ctx); err != nil {
		return err
	}
	if c.http != nil {
		c.http.CloseIdleConnections()
	}
	c.release()
	c.poller.Wait()
	if done != nil {
		select {
		case <-done:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	c.mu.RLock()
	revoked := c.revoked
	c.mu.RUnlock()
	if revoked {
		_, _ = c.cacheOp("revoke", "", nil)
	}
	_, err := c.cacheOp("close", "", nil)
	return err
}
