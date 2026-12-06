# Partly Go SDK

Go handles HTTP and polling; a statically linked Rust library evaluates policies. Call `Init` once during application startup, then keep the client in application state and reuse it across handlers and goroutines. Request handlers use the official OpenFeature client for local checks; call `Close` at application shutdown. See the [complete quickstart](https://github.com/ByteBaker/partly/blob/main/examples/go/main.go).

## Use a release archive

The OpenFeature integration requires Go 1.26+ and a C compiler with cgo enabled. Native-only use supports Go 1.22+. Download the archive for your platform from [GitHub Releases](https://github.com/ByteBaker/partly/releases). Extract it into `third_party/partly-go` in your application, then add:

```go
require (
    github.com/ByteBaker/partly/sdk/go v0.0.1
    github.com/ByteBaker/partly/sdk/go/openfeature v0.0.1
)
replace github.com/ByteBaker/partly/sdk/go => ./third_party/partly-go
replace github.com/ByteBaker/partly/sdk/go/openfeature => ./third_party/partly-go/openfeature
```

The archive includes its Rust library under `native/`; consumers do not need Rust or the Partly checkout. Supported targets are macOS ARM64 and Linux x86_64. The module paths point to GitHub, but plain `go get` cannot supply the native library yet; use the archive and replacements above.

Go 1.22 is the compatibility minimum. Use a supported Go release with current security patches for production; CI builds and scans with Go 1.27.4.

The release workflow also tests versioned native and OpenFeature modules from a local Go proxy. This path supplies the static libraries without a local replacement. See the [Go installation rehearsal](https://github.com/ByteBaker/partly/blob/main/docs/publishing.md#node-and-go-installation-rehearsal).

## Build from source

The OpenFeature example requires Go 1.26+, Rust, and a C compiler. From the repository root:

```sh
task build:go
cd examples/go
go run -a .
```

First replace the URL, environment, application ID, and API Key in [the example](https://github.com/ByteBaker/partly/blob/main/examples/go/main.go). Its `go.mod` replaces both GitHub module paths with the local SDK directories. No custom domain is required.

The build puts the Rust library in `sdk/go/native/<os>_<arch>/`, removing embedded LLVM bitcode that Go rejects. It uses Rust's `llvm-tools-preview` component, installed by `task setup` (or `rustup component add llvm-tools-preview`). Build it for the same machine as the Go application. After replacing the native library, use `go build -a`, `go run -a`, or `go test -a`: Go's cache does not track changes to this archive.

## Native client reference

Build with `NewClientBuilder().URL(url).Environment(env).ApplicationID(appID).SecretKey(key).Build()`. Construction does not contact the server.

| Method | Behavior |
| --- | --- |
| `Init(ctx)` | Loads the first policy and starts one poller; safe to retry after failure |
| `Evaluate(flag, map[string]any)` | Returns `Enabled` or `Disabled`, plus a separate error |
| `Refresh(ctx)` | Returns `true` for an accepted update, `false` for an unchanged response |
| `Close(ctx)` | Cancels downloads and stops polling; safe to repeat |
| `LastRefreshError()` | Latest refresh failure, cleared after success |

Network calls use Go's HTTP client and honor context cancellation. They wait in the calling goroutine. Evaluation never waits for a network response, and the client is safe for concurrent use.

Defaults: polling every 30 seconds, 5-second whole-download timeout, 1 MiB policy limit. Builder `PollInterval` and `Timeout` take `time.Duration`. HTTPS verifies certificates and hostnames; `CABundle(path)` replaces system trust roots with private PEM roots. Redirects and environment proxies are disabled.

Use `errors.Is(err, partly.ErrFlagNotFound)` or the other exported `Err*` values. `ErrContextType` also matches `ErrInvalidContext`. Use `errors.As` with `*partly.Error` for `FlagKey`, `K`, `Op`, `ExpectedType`, and `ActualType`. Errors never choose a fallback decision.

Context accepts strings, booleans, standard integer and float types, and `json.Number`. Use integers or `json.Number` to preserve exact large values. Floats must be finite; pointers, structs, custom marshalers, and nested values are rejected. See [shared rules](https://github.com/ByteBaker/partly/blob/main/docs/evaluation.md).

Ordinary failed refreshes preserve the accepted policy and ETag. Closed clients can still evaluate that policy, but cannot reconnect. Native snapshots are released when no Go references remain.

```sh
cd sdk/go
go test -a -race ./...
```

[Apache-2.0](LICENSE).

## Application scope and revocation

Create an application in **Apps & Keys** and select the flags it can use. Supply its environment and permanent application ID on the builder with `.Environment("development").ApplicationID("YOUR_APPLICATION_ID")`, along with its API Key. All are required; the key must match both scope values. Even the first download is checked against this scope. Removing a selected flag makes it unknown after refresh.

A confirmed revoked-key response clears policy and ETag, stops polling, and makes evaluation, initialization, and refresh return `ErrKeyRevoked`. Build a new client with a valid replacement key. Closing a revoked client does not restore evaluation. Ordinary authentication, network, and validation failures preserve the accepted policy. Offline clients learn about revocation only when a refresh or usage report reaches the server.

## OpenFeature

The optional `github.com/ByteBaker/partly/sdk/go/openfeature` module requires Go 1.26+; the native SDK still supports Go 1.22+. Initialize the native client once, then register `openfeature.New(client)` with the official OpenFeature SDK. Registration makes no network requests; evaluations use the same local policy.

OpenFeature returns your fallback together with an error when evaluation fails. Keep the native client for refresh and close it at shutdown. See the [integration guide](https://github.com/ByteBaker/partly/blob/main/docs/openfeature.md#go) and [tested compatibility](https://github.com/ByteBaker/partly/blob/main/docs/openfeature.md#coverage-and-limits).

## Explain a flag decision

Call `client.Explain("checkout", map[string]any{"id": "user-123"})` on the initialized native client. This Partly diagnostic evaluates the same policy locally without recording usage. Read `Result` and `Rollout` on the returned explanation and handle the returned error. The result contains the value, type and variant. Percentage rollouts show the bucket and threshold. Custom rules show which groups and conditions matched, in dashboard order. Each condition includes its configured operand as exact JSON text. Input context values stay private. Unknown flags, unavailable policies and invalid context produce the usual SDK errors.

## Start during an outage

Add `.CacheDir("/var/lib/my-app/partly")` to the builder to keep the last accepted policy on disk. Use a private directory owned by the application account (mode `0700`). The SDK creates the directory on first use. Each origin, environment, application ID and API Key has its own cache. One client at a time can write each cache. Other clients can keep using live policies while the writer holds the lock.

Startup contacts the control plane first. On a connection failure, timeout, HTTP 429 or HTTP 5xx, the SDK can start from a validated cached policy. Without a usable copy, startup fails. Rejected credentials, certificate verification failures and invalid responses fail startup. A confirmed revocation clears the in-memory policy and writes a marker that blocks future starts with the old key. If the disk write fails, another offline process can still load the old policy. Use a fresh cache directory, or restore write access and confirm revocation online before restarting offline.

The cache has no expiry. Read `LastConfirmedAt()` (a Go time.Time) for the last server confirmation, `LastRefreshError()` for the latest refresh failure, and `LastCacheError()` for disk errors. After a disk error, refresh requests the full policy until it can save a fresh copy. During an outage, a cached policy can predate a change or revocation. Polling continues with a randomized, increasing delay after transient failures. A valid `Retry-After` sets a minimum delay of up to 24 hours. A successful refresh restores the configured interval.

## Flag usage reporting

Evaluations collect the distinct known flag names used by this application, including disabled decisions and invalid-context errors. Unknown flags and existence checks are not counted. Reports contain flag names only, never context values, decisions, or evaluation counts.

A later evaluation sends up to 128 names in the background when 128 distinct names are waiting or 60 seconds have passed since initialization or the last report. There is no reporting timer. Only one report runs at a time; failures retain current flag names and wait at least 60 seconds before another evaluation can retry. Policy refresh removes names that are no longer assigned to the application.

Reporting never waits for a network response during evaluation. Ordinary reporting failures do not change decisions, policy, or refresh diagnostics. Confirmed key revocation uses the same terminal behavior as policy refresh. Closing cancels reporting and discards pending names without sending a final report; cached evaluation after close does not collect usage. These reports are best effort: idle clients, shutdown, or crashes can leave recent usage unreported.

## Typed results

OpenFeature supports Boolean, string, numeric, and object results. Enums use the string getter; named records use the object getter. Check detailed errors before accepting a caller default. Named results include **Partly metadata through OpenFeature** at `partly.result_type`.

Native typed getters are also available. **Partly SDK enhancement:** require an exact named type with a named-evaluation call. Reuse the same initialized client; no second cache or initialization is needed. See [methods, errors, limits, and compatibility](https://github.com/ByteBaker/partly/blob/main/docs/typed-results.md). Upgrade the SDK before assigning typed flags to an application.
