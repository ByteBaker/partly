# Partly control plane

One executable serves the dashboard and API, with Axum and embedded SQLite. No separate assets or frontend runtime are needed.

## Source layout

| Location | Responsibility |
| --- | --- |
| `src/main.rs`, `cli.rs`, `server.rs` | Entry point, commands, listening, and shutdown |
| `src/api/handlers/` | HTTP handlers grouped by resource |
| `src/api/{models,openapi,error}.rs` | Request/response types, contract generation, HTTP errors |
| `src/store/` | Database operations grouped by resource; stored types in `models.rs` |
| `src/{auth,state,transport,logging}.rs` | Authentication limits, shared state, HTTP security, operational logs |
| `src/dashboard.rs` | Bundled dashboard routes and assets |

Unit tests live beside their module in `tests.rs`; process and browser tests are in [the E2E harness](../../tests/e2e/README.md). See the [Rust style rules](../../docs/releasing.md#rust-structure-and-formatting).

## Build and run locally

From the repository root:

```sh
task run
```

This builds the release server if needed and starts it at `http://127.0.0.1:8080` with `./partly.db`. Pass options with `task run -- --port 9090 --db ./another.db`. Use `task build:server` to build without starting it. The database's parent directory must exist. Reuse the same path on restart. Ctrl+C or SIGTERM stops the server, allowing up to three seconds for requests to finish. Account sessions expire after 12 hours or a restart.

## Request and policy limits

The server accepts up to 128 connections, including TLS handshakes, and 64 active requests. Excess connections close immediately; excess requests receive `503` with `Retry-After: 1`. TLS handshakes, HTTP protocol detection, and HTTP/1 headers each have a 10-second deadline. Trickle bytes do not extend these deadlines. Connections also close after at most 30 seconds without read or write progress; the HTTP/1 header deadline can close them sooner. HTTP/2 also sends a ping after 10 seconds without protocol activity and requires an acknowledgement within 10 seconds, so incomplete frames cannot hold a connection open. Healthy connections can stay open across requests.

Request bodies must finish within 10 seconds, even when bytes keep arriving. Configuration preview and import accept up to 2 MiB per request. A simulation accepts up to 32 KiB for a draft flag and its sample context. Other requests accept up to 16 KiB. Slow bodies receive `408`; oversized bodies receive `413`.

Saved policies reuse compiled rules across applications. Each SDK poll hashes the presented key and checks its environment and application. The server keeps up to 256 verified key bindings and 32 serialized application policies with their ETags. A matching request can return the existing bytes or a bodyless `304`. Cache misses authenticate against SQLite, including the current revocation status and application revision. A policy, assignment or key change clears these entries as it commits. Rejected writes preserve the previous policy. Make live changes through Partly; stop the server before direct SQLite maintenance.

Each cached policy is at most 1 MiB; in-flight responses can retain references to evicted bytes. The shared evaluator enforces [rule and regex limits](../../docs/evaluation.md#custom-rules) in the server and every SDK. Existing databases that exceed these limits are rejected without modification; review their rules before upgrading.

## Logging

Operational logs go to standard error (`stderr`), with a timestamp, level, and named fields. The default `info` level records startup, shutdown, setup state, and successful setup, login, logout, and dashboard write requests. It also includes warnings and errors. Successful reads, assets, policy downloads (`200`/`304`), and usage reports (`204`) stay quiet at this level.

Warnings cover failed logins (`401`), denied requests (`403`), rejected hostnames (`421`), and the first throttled login for each peer IP in a rate-limit window. Further `429` responses in that window appear at `debug`. Internal request failures and process failures are errors.

For request summaries, including routine polling and ordinary `4xx` responses, enable `debug`:

```sh
./target/release/partly serve --db ./partly.db --log-level debug
```

The global `--log-level` option accepts `off`, `error`, `warn`, `info`, `debug`, or `trace`. It controls Partly logs only. Dependency logs remain disabled, and `RUST_LOG` is ignored.

Request entries include the HTTP method, matched route template, status, elapsed milliseconds, and actual peer IP, ignoring forwarded addresses. A route template such as `/api/environments/{env}/flags/{key}` keeps names out of logs. SQLite failures include safe error codes. Request and response bodies, headers, query strings, raw path values, credentials, and policy or context values are omitted.

Use your service manager to capture and retain `stderr`; Partly does not create or rotate log files. The listening message and password-reset confirmation go to standard output (`stdout`).

Operational logs describe server activity and request results. A successful write request can save the same values without changing data. Use **Audits** for the saved changes, who made them, and their before/after states. Audit entries are stored in SQLite in the same transaction as each change.

## HTTPS

Complete setup on `127.0.0.1` first. Stop the server, then restart with a certificate and key:

```sh
./target/release/partly serve --host 0.0.0.0 --port 8443 --db ./partly.db \
  --tls-cert ./certs/fullchain.pem --tls-key ./certs/privkey.pem \
  --hostname flags.example.com
```

Use `https://flags.example.com:8443` in the browser and SDK. Point that DNS name to the server and use a certificate covering it. `--hostname` accepts one DNS name without a scheme or port; direct IPs and `localhost` also remain accepted. `0.0.0.0` listens on all IPv4 interfaces.

- Supply both TLS flags. The certificate PEM must list the server certificate first, then intermediates. The matching private key must be unencrypted PEM.
- Invalid TLS configuration stops startup. HTTPS supports TLS 1.2/1.3 and HTTP/1.1/2, with no plaintext fallback or redirect. Omit both TLS flags for local HTTP.
- For a private certificate authority, trust its root in the browser and configure the [SDK CA bundle](../../sdk/python/README.md#https-and-private-certificate-authorities). Keep the private key on the server.
- Obtain and renew certificates externally, then restart Partly to load them.

## Setup and storage

Missing database: Partly shows setup on a loopback address without creating files. Submitting valid credentials creates the database, the initial administrator, and Development and Production environments in one transaction.

Existing database: Partly checks its schema, integrity, credentials, and policies before serving requests. Invalid or incompatible files are rejected, never reset. Schema V0 has no upgrade migrations; older incompatible POC databases need a fresh `--db` path.

Passwords use salted Argon2id hashes. New API Keys contain 256 random bits. SQLite stores their SHA-256 hashes and masked identifiers. Copy the secret when you create the key or its application. If you lose it, issue a replacement and revoke the old key. Keep databases and backups private, and rotate keys that may have been exposed.

A persistent `<database>.lock` file prevents concurrent servers or password resets. Do not remove it while Partly is running; the OS releases the lock on exit. Unix databases with multiple hard links are rejected; remove extra links or use an independent copy. Symbolic links share the original database lock.

## Users and permissions

The initial administrator creates individual accounts in **Users**. Passwords are required; email invitations and SSO are not included. Assign a role independently for each environment, or grant instance administrator access.

| Access | Viewer | Editor | Manager | Instance administrator |
| --- | --- | --- | --- | --- |
| Read flags, types, app selections, masked key identifiers, and audits | ✅ | ✅ | ✅ | ✅ |
| Create, change, and delete flags | ❌ | ✅ | ✅ | ✅ |
| Manage types, apps, assignments, and keys | ❌ | ❌ | ✅ | ✅ |
| Manage users and permissions; access every environment | ❌ | ❌ | ❌ | ✅ |

Roles apply only to assigned environments. Accounts without assignments can sign in but cannot read environment data. Changes to permissions, passwords, or account status invalidate all of that account's sessions. Existing API Keys are application credentials: disabling their creator does not revoke those keys. Revoke them separately when needed.

Usernames cannot be renamed. Disable accounts instead of deleting them so audit identities remain clear. The initial administrator cannot be disabled or demoted; the offline recovery command resets that account's password only.

## Password recovery

Stop the server before changing or recovering the admin password. From a terminal with access to the database, run:

```sh
python3 -c 'import getpass; print(getpass.getpass("New admin password: "))' | \
  ./target/release/partly reset-password --db ./partly.db
```

Passwords must be 12–1024 UTF-8 bytes. The command reads one line from standard input and refuses direct terminal input; the prompt above hides your typing. Keep passwords out of command arguments and shell history.

The username, flags, and API Keys stay unchanged. The password reset is recorded in each environment's audit log as `offline recovery`, without the password or its hash. If that audit write fails, the password stays unchanged. Restart afterward and sign in again. Missing or invalid databases are rejected without replacement.

## Backup, restore, and upgrades

Back up a running or stopped Partly instance to a new file with the bundled command.

```sh
./target/release/partly backup --db ./partly.db --output ./partly-backup.db
```

SQLite takes a consistent snapshot of committed changes, including writes in its journal. Partly validates the snapshot before publishing the file with owner-only permissions on Unix. Choose a new filename such as `backup.db`. SQLite journal and Partly lock filename suffixes are reserved. An existing output file is preserved. If the process is killed, a private `.partly-backup-*` working directory may remain beside the requested output. Restore only from the completed output file. Protect backups because they contain account password hashes, policies and audit history. A live database also needs its journal files, so use the backup command instead of copying it.

To restore, stop the server, copy the backup to a **new** path, and start Partly with that path:

```sh
cp -p ./partly-backup.db ./partly-restored.db
chmod 600 ./partly-restored.db
./target/release/partly serve --db ./partly-restored.db
```

For HTTPS, add your usual TLS flags. Sign in and check flags, assignments and key access. Clients refresh to the restored policy on their next successful poll. A backup can restore keys revoked after its creation. Reconcile these revocations before exposing the restored server to applications. Keep the original database for recovery.

Before upgrading, back up the database using its matching version and keep the old executable. Fresh instances use the single [V0 schema](migrations/000_initial.sql), with SQLite user version 0. Partly checks the existing layout on every open and preserves incompatible files. This alpha has no upgrade migrations. If a future upgrade changes the schema, rollback requires the matching older executable and its pre-upgrade backup.

## Dashboard

One server can manage several applications. Each app selects shared flags in its environment, and its API Keys download only that selection. Applications may run on other machines; evaluation stays inside their SDKs.

```mermaid
flowchart LR
    CP[Partly control plane] -->|Policy refresh| A[Billing app: local SDK]
    CP -->|Policy refresh| B[API service: local SDK]
    CP -->|Policy refresh| C[Worker: local SDK]
```

Use a current browser; dropdowns require the Popover API. Sign in at `/`. The environment selector reloads the page with the environment in the URL, such as `/environments/production/flags`.

- **Feature flags:** create and edit flags in the current environment. Choose a result type and an everyone, percentage, custom-rule, or nobody rollout. Unsaved changes trigger navigation warnings; saving one flag preserves other drafts. Existing edits and deletions always list affected apps (including an empty list) and require the exact `environment/flag_name`. A newer change to the flag invalidates the open editor. Changes to affected applications invalidate the confirmation.
- **Apps & Keys:** create an app, select its flags, and copy its permanent application ID. A Default API Key is generated automatically. Copy the secret from its new key row before leaving or reloading the page. Create extra keys for rotation, and rename or revoke active keys. Revoked keys remain in history with a partial identifier and dates, but no copy/reveal. Apps are separate in each environment; newly created flags are not automatically assigned.
- **Types:** define named enums and flat JSON records for flag results. Names and definitions stay fixed. Managers can create types and delete unused ones; other environment members can inspect them.
- **Audits:** browse readable state changes, affected applications, and action/application filters. Updates show before → after; creation shows the initial state. Entries and their changes are saved in one transaction. Editors can open the latest update to an existing flag, choose **Restore previous settings**, review the affected apps, and confirm. Restoring saves a new audited edit and preserves current assignments. Older changes and deleted or recreated flags cannot be restored this way. Each change identifies the signed-in account. User and permission changes are recorded too.
- **Docs:** choose Python, Rust, Go, or Node.js, then Quickstart or Typed results. Copy the tested example and replace its URL, environment, application ID, and API Key constants. Each initializes once, reuses the client for local evaluation, handles errors, and closes at shutdown.
- **Users** (administrators only): create accounts, set environment roles, reset passwords, or disable access. Changes sign the affected user out. The initial administrator stays enabled for offline recovery.

API Keys read policies and report usage; they cannot edit flags or accounts. The application list shows only masked identifiers, including for administrators. When a policy or usage response confirms revocation, the SDK clears its policy and stops evaluation and background work. Disconnected SDKs cannot discover revocation until they communicate again. Ordinary network and server failures preserve the accepted policy.

![Audit history with before and after states and affected applications](../../docs/images/audits.png)

## Transfer an environment configuration

An environment member can export its named types, flag definitions and application assignments with `GET /api/environments/{env}/config`. The file uses application names so it can be reviewed in Git or applied to another environment. For example:

```json
{
  "format_version": 1,
  "types": {},
  "flags": {"checkout": {"mode": "percentage", "percentage": 25}},
  "applications": {"Store": ["checkout"]}
}
```

To import as a manager:

1. Send the document to `POST /api/environments/{env}/config/preview`. Review the changes and the applications that currently use or would receive each changed flag.
2. Send `{"config": <document>, "token": <preview token>, "confirmations": [...]}` to `POST /api/environments/{env}/config/import`. Include the exact case-sensitive `environment/flag_name` for every updated flag. If the target or file changes, preview again.

Missing items are added. Omitted items keep their existing settings. Each listed application receives its full listed selection. Named types and each flag's result type are fixed. Reimporting identical settings leaves revisions and audits unchanged. All changes and audit entries commit together. A flag audit records the applications assigned when the flag is written. The following application audits record selection changes made in the same import.

The import request, including confirmations, must fit within 2 MiB. Each item must fit the ordinary 16 KiB editor limit, including its name or key. Split larger configurations into smaller imports. Import the types and flags first, then the applications that select them.

Matching application names keep their IDs and existing keys. Each newly imported application gets a fresh ID and starts without keys. Open **Apps & Keys** to issue a key in the target environment. Configuration transfers omit accounts, sessions, permissions, credentials, usage, audit history and server revisions. Use a [database backup](#backup-restore-and-upgrades) to recover the whole instance.

## Usage reporting

The SDK remembers distinct known flag checks, including disabled decisions and checks with invalid context or the wrong result type. During evaluation it schedules a background report when 128 names are pending or 60 seconds have elapsed. It sends up to 128 names per request; repeated checks of the same flag use one entry. Evaluation never waits for that request. Failures retain pending names and wait at least 60 seconds before another evaluation can retry. Idle clients do not send; shutdown cancels reports and discards pending names.

The server stores one row per API Key and flag, using server receipt time. Each batch updates only the distinct flags still assigned to that key's app. Names removed since the SDK's last refresh are ignored. Policy contents, ETags, revisions, and audits are unaffected. Usage survives application edits and key revocation. Deleting a flag removes its usage; the key's displayed time is the maximum of its remaining flag rows.

**Feature flags** shows **Last reported use**, expandable by application and key. **Apps & Keys** shows each key's last reported use. Reload the page for updated activity. An empty history says **No usage reported**. These are cleanup hints: an idle, disconnected, closed, crashed, or older SDK may not report a flag it still uses. No evaluation contexts, outcomes, counts, or event history are sent.

Usage uses the initial V0 schema. Earlier development databases without its table are rejected without modification; use a fresh database path. No upgrade migration is included in this alpha.

## HTTP contract

[OpenAPI JSON](../../docs/openapi.json) is the API reference: routes, request/response schemas, status codes, authentication, headers, and limits. Development and release servers serve it at `GET /openapi.json` without sign-in, including before setup. The file, CLI export, and HTTP response use compact JSON. It contains no instance data or credentials.

The contract is generated with Utoipa from the registered Axum handlers and Rust types. Do not edit the JSON by hand. After changing the API, run from the repository root:

```sh
task api:export
```

The standalone executable can also export it without opening a database or starting a server:

```sh
./target/release/partly openapi --output openapi.json
```

Omit `--output` to print JSON to standard output. Import the document into your OpenAPI viewer or API client. The dashboard's **Docs** tab remains focused on SDK examples.

Flag list, create, and update responses return `X-Partly-Version`. Preserve that header with the displayed flag and send it with the impact token when saving or deleting. A stale version returns 409.

Dashboard writes use a session cookie and `X-Partly-Request: dashboard`. API Keys use bearer authentication with `X-Partly-Environment` and `X-Partly-Application`; they can only download policy and report usage. Confirmed revocation is a terminal `401` with `code: "key_revoked"` and `X-Partly-Error: key_revoked`. Ordinary failures preserve the SDK's accepted policy.

Contract tests compare the generated document with the checked-in file and validate real responses for every documented operation. They cover nullable/masked keys, typed results and rules, named types, policy caching, revocation, and empty `204`/`304` bodies. Run `cargo test --locked -p partly-server`, then build the server and run `cargo test --locked -p partly-e2e --test e2e api::openapi::`. These run in CI's **Build and test** tier.

Schemas describe wire structure. Validation that depends on stored state or runtime behavior—permissions, unique names, valid Rust regex, impact tokens, and policy size—still runs on the server. Axum extraction failures may be plain text; application errors are JSON. Both are documented.

## Typed flag results

Use **Types** to define immutable enums and flat JSON records, then choose a result type when creating a flag. Both selected and other values must match it. Types are environment-scoped; Managers create/delete them, and Editors may use existing types. Referenced types cannot be deleted, and deleted names remain reserved. Type and flag writes share the existing transactional audits.

[Typed results](../../docs/typed-results.md) describes bounds, OpenFeature getters, native enhancements, and v1/v2 policy compatibility. Upgrade SDKs before assigning typed flags. The type table is part of development schema V0; older incompatible development databases are preserved and rejected, not migrated or reset.
