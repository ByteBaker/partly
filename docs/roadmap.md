# Roadmap

## Available

- ✅ One self-hosted Rust executable, SQLite, and the bundled dashboard.
- ✅ Boolean, string, integer, float, named enum, and flat JSON record results.
- ✅ Everyone, percentage, custom-rule, and nobody rollouts; local evaluation in all SDKs.
- ✅ Python, Rust, Go, and Node.js SDKs with Partly providers for the official OpenFeature SDKs.
- ✅ Standard typed getters, named-type metadata, and optional native exact-type assertions. See [typed results](typed-results.md).
- ✅ Environment-scoped shared flags, app assignments, API Key rotation/revocation, and usage reports.
- ✅ Individual accounts, RBAC, transactional audits, HTTPS, backup/restore, and operational logging.
- ✅ OpenAPI contract generated from Rust and checked against real responses.

## Current hardening work

Keep changes small and reuse the current evaluator, audit history, and test harness.
Prerelease formats may change. Reject incompatible databases without modifying
them; no migration or automatic reset is included in this work.
The changes below are implemented locally, not yet in the published downloads.

| Job | Focused tests and regressions | User-facing pass condition |
| --- | --- | --- |
| Reject stale flag edits | Version/impact guards; existing flag, audit and browser tests | Two editors cannot silently overwrite or delete a newer flag; a rejected draft survives. |
| Store API Key hashes only | Issuance, masking, scope, revocation and incompatible databases; key/RBAC/usage/OpenAPI tests | Copy a new key once, initialize an SDK, rotate and revoke it. Lists and SQLite never expose its secret. |
| Persist SDK policy explicitly | Scope, bounded parsing, atomic files, lock contention, revocation and retries; all four native/OpenFeature contracts | Initialize, stop the server, restart the application with its cache, evaluate, reconnect, and receive updates. Without a valid cache, initialization fails explicitly. |
| Back up a running server | Destination/error handling and coherent snapshots; stopped-backup/recovery tests | Back up during writes, restore to a new path, sign in, and use the same key. Flags and audits agree. |
| Restore previous flag settings | Current-version/type checks and permissions; flag/audit/browser tests | Preview the previous settings of the latest flag update and save through normal confirmation. Other flags, keys and assignments remain unchanged. |
| Simplify package installation | Archive/module metadata, native loading and clean-consumer tests | Install released packages outside this checkout and run the real SDK lifecycle without a Rust toolchain for Python/Go/Node. Go still needs a C compiler. |
| Qualify Python 3.12–3.14 and Linux ARM64 | Version-specific wheels and native runner package contracts | Each advertised target installs and evaluates a real flag. Mark targets pending until execution passes; cross-compilation alone does not qualify them. |
| Measure update propagation | Reuse passing SDK/API tests, then bounded polling measurements | Record delay, request/error counts and resource use for a connected disable. Add SSE only if polling cannot meet an agreed operating budget. |

Cache configuration is explicit. Keep the last accepted policy during ordinary
outages, including an authenticated server restore to an older revision. Disk
failures must be observable without discarding a valid live policy. A confirmed
revocation clears policy and prevents the persisted key from being reused.
Disconnected applications cannot discover new revocations. No bootstrap API,
expiry scheduler, automatic flag deletion, or new monitoring service is planned.

Run `task lint`, applicable unit tests, the API/SDK/browser suites, vulnerability
scans and isolated package checks before declaring this work verified. Extend
existing tests rather than duplicating suites. Measurement-only work needs no new
application unit tests; the existing correctness suites remain its baseline.
Registry uploads, release replacement and tag deletion are separate actions.

Local package checks cover macOS ARM64 on CPython 3.12–3.14, all four SDKs,
and ordinary npm/Go installation. Linux ARM64 has passed native Rust and Node
checks; its complete release artifacts still need the native release workflow.
See [measured polling behavior](releasing.md#benchmarks) before proposing SSE.

## Finish the alpha release

- ⬜ Pass the full build, vulnerability, packaged-consumer, and release workflows on the final commit.
- ⬜ Publish verified binaries and SDK archives to [GitHub Releases](https://github.com/ByteBaker/partly/releases).
- ⬜ Complete registry distribution and verify first use on clean machines. See [publishing](publishing.md).

## Evaluate next

- ⬜ Git integration: start with reviewed export/import and clear ownership of changes. Automatic two-way synchronization needs a separate decision.
- ⬜ Flag lifecycle: expiry reminders and lightweight ownership. Usage reports cannot prove a flag is unused; never delete automatically.
- ⬜ Review newer OpenFeature baselines and upstream Rust gaps. Do not claim full conformance. [Coverage and limits](openfeature.md#coverage-and-limits).

## Outside the current scope

- ❌ HA, Redis, required external databases, SSO, billing, or premium activation.
- ❌ Browser/mobile SDKs or additional server languages before demand justifies them.
- ❌ Arrays, optional fields, nested records, generated application classes, arbitrary rule code, or weighted experiments.
- ❌ Reusable audiences, stored user profiles, per-evaluation analytics, and automatic flag removal.

The typed-result design and limits are recorded in [the implementation guide](typed-results.md). Boolean-only applications retain policy v1; typed applications use v2. New SDKs accept both. Upgrade before assigning typed flags. SQLite remains development schema v1: incompatible databases are rejected and preserved, never reset automatically.
