# Roadmap

✅ Implemented and locally verified · ⬜ Development candidate · ❌ Outside scope

## Implemented

### Core and integrations

- ✅ One self-hosted Rust executable, embedded SQLite, and a bundled dashboard.
- ✅ Boolean, string, integer, float, named enum, and flat JSON record results.
- ✅ Everyone, percentage, custom-rule, and nobody rollouts; local evaluation in every SDK.
- ✅ Python, Rust, Go, and Node.js SDKs with providers for the official OpenFeature SDKs. [Coverage and limits](openfeature.md#coverage-and-limits).
- ✅ Standard typed getters, named-type metadata, and native exact-type assertions. [Typed results](typed-results.md).
- ✅ Environments, shared flags, application assignments, and per-key last-reported usage.
- ✅ Generated OpenAPI contract, checked against real responses.

### Security and reliability

- ✅ Individual accounts, environment roles, transactional audits, and HTTPS.
- ✅ Hashed API Keys, issuance-only secrets, rotation, and terminal SDK revocation.
- ✅ Stale-edit protection and confirmation of affected applications before flag changes.
- ✅ Opt-in filesystem SDK caching, offline restart, last-known-good policies, and observable cache failures.
- ✅ Polling backoff, jitter, Retry-After, and explicit evaluation/refresh errors.
- ✅ Bounded connections, requests, parsing, and regex work; operational logs without secrets or context values.
- ✅ Live and stopped-server backup/restore; an editable V0 schema with incompatible files preserved unchanged.
- ✅ Restore previous flag settings through the normal confirmation and audit flow.

### Configuration, diagnostics, and performance

- ✅ Versioned JSON import/export for flags, named types, applications, and assignments. Preview changes, preserve omitted items, and apply atomically; exclude credentials, statistics, and history.
- ✅ Local evaluation explanations in all four SDKs, with rule outcomes and no context-value disclosure or usage reporting.
- ✅ Dashboard simulator for saved flags and drafts; no configuration, audit, or usage changes.
- ✅ Standalone WebAssembly simulator using the same Rust evaluator, tested in Chromium, Firefox, and WebKit.
- ✅ Repeatable comparison against Flipt and GO Feature Flag, including Python binding overhead. [Measurements and scope](benchmarks.md).
- ✅ Bounded policy/credential caches with atomic invalidation, body-based ETags, and cheaper unchanged polls.
- ✅ Measured polling propagation; SSE deferred unless an agreed latency budget requires it.

### Developer experience

- ✅ `task run` builds and starts the server; shared Task commands cover checks, builds, and tests.
- ✅ Pre-push checks, language lint/type checks, four vulnerability scans, and separate CI quality/build/test stages.
- ✅ Native and OpenFeature SDK contracts, API tests, and three-browser dashboard tests.
- ✅ Standalone SDK packages with native libraries; CPython 3.12–3.14 wheels verified locally on macOS ARM64. [Platform checks](releasing.md#distribution-targets).
- ✅ Rust MSRV 1.89.0, with development and security checks on 1.100.0.

## Development candidates

These are scoped options, not a commitment to build every item.

| Work | Focused tests and regressions | User-facing pass condition |
| --- | --- | --- |
| ⬜ Git integration beyond reviewed import/export | Extend config tests for automated authorization, stale state, conflicts, and no-op applies; rerun config API, audit, and SDK contracts. | Apply reviewed configuration from CI; SDK refresh sees the intended flags and audits identify the change. Two-way synchronization needs a separate decision. |
| ⬜ Lightweight flag lifecycle | Add owner/expiry validation, time-boundary and permission tests; rerun flag, audit, and browser suites. | An owner and expiry reminder are visible without changing evaluation. Usage reports never prove a flag is unused; no automatic deletion. |
| ⬜ Newer OpenFeature baselines | Extend provider tests for each adopted requirement; rerun all four native/OpenFeature contracts. | Existing integrations retain typed results, context mapping, and explicit errors; supported requirements and upstream gaps are documented without claiming full conformance. |

## Outside scope

- ❌ HA, Redis, required external databases, SSO, billing, or premium activation.
- ❌ Browser/mobile SDKs or additional SDK languages without demonstrated demand.
- ❌ Arrays, optional fields, nested records, generated application classes, arbitrary rule code, or weighted experiments.
- ❌ Reusable audiences, stored user profiles, per-evaluation analytics, and automatic flag removal.
- ❌ Mandatory persistent caching, remote cache stores, supplied bootstrap policies, or configurable cache expiry. Opt-in filesystem caching meets the current scope.
