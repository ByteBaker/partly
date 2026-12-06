# End-to-end tests

One Rust harness starts real Partly processes in temporary directories. It tests
the HTTP API, SQLite persistence and recovery, TLS, SDKs, examples, and dashboard.
Your development database is never used.

## Layout

```text
tests/e2e/
├── Cargo.toml
├── README.md
├── src/bin/install_browsers.rs
└── tests/
    ├── e2e.rs          # One integration-test target
    ├── api/            # HTTP API, permissions, storage, recovery, and TLS
    ├── sdk/            # Shared language contracts, examples, and Go relinking
    ├── dashboard/      # Browser workflows, keyboard access, and layout
    └── support/        # Server fixtures, language drivers, HTTP stubs, browser helpers
```

Cargo discovers `tests/e2e.rs` as the `e2e` target. It includes the suites as
modules; shared helpers are compiled once within that target.

API and dashboard suites are grouped by workflow. `sdk/contract.rs` registers each
language; `sdk/contract/` separates native evaluation, refresh/revocation,
OpenFeature, typed results, and lifecycle checks. `support/` separates API helpers, server
processes, TLS, command execution, and browser utilities. Language drivers keep
process communication in `driver.rs`, source builds in `driver/source.rs`, and
release installation in `driver/packages.rs`.

## Run

Install the development tools and Python 3.14 SDK as described in
[release checks](../../docs/releasing.md). Activate that Python environment first.
Rust, Go, and Node must also be available; missing SDKs or tools fail the tests.
`task test` builds the components, prepares the SDKs and Chromium, and runs unit
tests plus this complete suite. Use the commands below for focused E2E runs.

```sh
cargo build --locked -p partly-server

# API, operations, native SDKs, OpenFeature, and examples; no browsers needed.
cargo test --locked -p partly-e2e --test e2e -- --test-threads=4

# Install browsers matching the pinned playwright-rs driver.
# Add --with-deps on Linux to install browser system dependencies.
cargo run --locked -p partly-e2e --features browser --bin partly-test-browsers -- chromium firefox webkit

cargo test --locked -p partly-e2e --features browser --test e2e dashboard:: -- --test-threads=4
PARTLY_BROWSER=firefox cargo test --locked -p partly-e2e --features browser --test e2e dashboard:: -- --test-threads=4
PARTLY_BROWSER=webkit cargo test --locked -p partly-e2e --features browser --test e2e dashboard:: -- --test-threads=4
```

The optional `playground` feature verifies the built public simulator under `/partly/`
using the real WebAssembly evaluator. Build the static files first. The test fails
if any required asset is missing. Set `PARTLY_BROWSER` to `firefox` or `webkit` to
repeat the same test on those engines.

```sh
task playground:build
PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD=1 cargo test --locked -p partly-e2e --features playground --test e2e playground::
```

Use a module filter to select `api::`, `sdk::`, or `dashboard::`, or narrow it to
`sdk::contract::python::` or `api::operations::`.
`PARTLY_BINARY` selects a built server; `PARTLY_PYTHON` selects
the Python interpreter. Both accept absolute paths. `PARTLY_SDK_PACKAGES` selects
release archives to test from fresh consumer directories; install the matching
Python wheel first.

Browser failures save a screenshot and Playwright trace under
`test-results/<browser>/<test>/`. These files are ignored by Git. Each browser
test closes its context on success, failure, or timeout.

## Coverage

| Files | Checks |
| --- | --- |
| `tests/api/{control_plane,flags,keys,applications,rbac}.rs` | Setup, authentication, scoped flags and keys, confirmation, audits, roles |
| `tests/api/types.rs`, `tests/dashboard/types.rs` | Named types, all result inputs, immutable contracts, permissions, readable audits, and v1/v2 policy scoping |
| `tests/api/{config,simulation}.rs` | Portable configuration, atomic reviewed imports, saved/draft simulation, exact numbers, permissions and context privacy |
| `tests/api/usage.rs` | Exact per-key/flag writes, scope, rollback, retention, revocation, and schema compatibility |
| `tests/api/{operations,recovery,https}.rs` | Restart, crash recovery, backups, password recovery, TLS validation, graceful shutdown |
| `tests/api/openapi.rs` | CLI/HTTP export, generated contract consistency, every API operation, and JSON Schema validation |
| `tests/api/logging.rs` | Operational events, quiet polling, log levels, throttling, and credential/data redaction |
| `tests/sdk/contract.rs`, `tests/sdk/contract/` | Four native SDKs and OpenFeature providers, typed results and rules, refresh, offline cache, revocation, invalid responses |
| `tests/sdk/usage.rs` | Real native and OpenFeature usage batches in all four languages, HTTPS, deduplication, and shutdown |
| `tests/sdk/{examples,go_build}.rs` | Runnable documentation, package installation, native Go relinking |
| `tests/dashboard/` | Forms, navigation, keyboard access, responsive layout, feedback, audits, users, SDK integration |

Language drivers in `../sdk_contract/` call the actual SDK bindings. Python remains
necessary to test the Python SDK; it no longer runs the E2E harness. SDK unit tests
remain in their own languages.

Routine CI runs compiler and lint checks with `PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD=1`.
Build checks split API, SDK and Chromium tests into parallel jobs. Release checks
run Firefox, WebKit and isolated package consumers alongside them. Each browser
has its own job, so a failure does not prevent the others from running. Workspace unit tests exclude `partly-e2e` so E2E runs once in
its own step.
