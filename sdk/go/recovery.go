// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

package partly

import (
	"errors"
	"math/rand/v2"
	"net/http"
	"strconv"
	"strings"
	"time"
)

type transientError struct{ delay time.Duration }

func (e *transientError) Error() string { return ErrRefresh.Error() }
func (e *transientError) Unwrap() error { return ErrRefresh }

func retryAfter(header string) time.Duration {
	if header != "" && !strings.ContainsFunc(header, func(r rune) bool { return r < '0' || r > '9' }) {
		seconds, err := strconv.ParseUint(header, 10, 64)
		if err != nil || seconds > 86400 {
			return 24 * time.Hour
		}
		return time.Duration(seconds) * time.Second
	}
	if deadline, err := http.ParseTime(header); err == nil {
		return min(24*time.Hour, max(0, time.Until(deadline)))
	}
	return 0
}

func (c *Client) cacheOp(op, tag string, body []byte) (cacheEntry, error) {
	if c.cache == nil {
		return cacheEntry{}, nil
	}
	entry := c.cache.run(op, tag, body)
	c.mu.Lock()
	defer c.mu.Unlock()
	if entry.Error == "key_revoked" {
		c.revokeLocked()
		return cacheEntry{}, ErrKeyRevoked
	}
	if op != "close" {
		c.cacheError = nil
	}
	if entry.Error != "" {
		c.cacheError = errors.New(entry.Error)
	}
	return entry, nil
}

func (c *Client) LastCacheError() error {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.cacheError
}

func (c *Client) LastConfirmedAt() time.Time {
	c.mu.RLock()
	defer c.mu.RUnlock()
	return c.confirmedAt
}

func (c *Client) scheduleLocked(failure error) {
	delay := c.config.interval
	var transient *transientError
	if errors.As(failure, &transient) {
		c.failures = min(6, c.failures+1)
		ceiling := delay
		for i := 0; i < c.failures && ceiling < 5*time.Minute; i++ {
			ceiling = min(5*time.Minute, ceiling*2)
		}
		delay = max(delay, transient.delay, ceiling/2+time.Duration(rand.Float64()*float64(ceiling/2)))
	} else {
		c.failures = 0
	}
	c.nextPoll = time.Now().Add(delay)
	select {
	case c.wakePoll <- struct{}{}:
	default:
	}
}

func (c *Client) startPoller() {
	c.poller.Add(1)
	go func() {
		defer c.poller.Done()
		for {
			c.mu.RLock()
			delay := time.Until(c.nextPoll)
			c.mu.RUnlock()
			timer := time.NewTimer(delay)
			select {
			case <-c.stopped.Done():
				timer.Stop()
				return
			case <-c.wakePoll:
				timer.Stop()
			case <-timer.C:
				_, _ = c.refresh(c.stopped, true)
			}
		}
	}()
}
