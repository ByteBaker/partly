<h1><img src="docs/images/logo.svg" alt="" width="28" height="32"> Partly</h1>

**Open-source, self-hosted feature flags. One Rust binary, SQLite included, local SDK evaluation.**

[Get started](#start-locally) · [SDKs](#sdks) · [Benchmarks](docs/benchmarks.md) · [Simulator](crates/partly-playground/README.md)

![Measured source build: 16.4 MiB idle memory, 0.54 microseconds per local Python evaluation, and 94,916 full policy reads per second at 96 readers](docs/images/benchmarks.svg)

**Highest throughput in 14 of 16 tested cases. Zero failures in 589,824 requests.** Flipt led unchanged-policy reads at 32 readers. [All results, workload details, and reproduction](docs/benchmarks.md).

## Start locally

Requires Rust **1.89.0+**, a C compiler, and [Task](https://taskfile.dev/docs/installation). Development and release builds use Rust **1.100.0**.

```sh
task run
```

1. Open <http://127.0.0.1:8080> and create your administrator account.
2. Create `new_checkout` with **Enabled for everyone**. Under **Apps & Keys**, create an app and select that flag.
3. Copy the application ID and API Key into your [SDK example](#sdks).

`task run` builds the server when needed and starts it with `./partly.db`. Keep that file across restarts. [Server options and HTTPS](crates/partly-server/README.md).

<details>
<summary>Use a prebuilt alpha instead</summary>

Download and extract: [Linux x86_64](https://github.com/ByteBaker/partly/releases/download/v0.0.1/partly-x86_64-unknown-linux-musl.tar.gz) · [macOS ARM64](https://github.com/ByteBaker/partly/releases/download/v0.0.1/partly-aarch64-apple-darwin.tar.gz) · [Checksums](https://github.com/ByteBaker/partly/releases/download/v0.0.1/SHA256SUMS).

```sh
./partly serve
```

No compiler, Task, or Docker needed. Follow the same dashboard steps above.

[All release packages](https://github.com/ByteBaker/partly/releases).

</details>

## What you get

- **Typed flags:** Boolean, string, numbers, named enums, and flat JSON records.
- **Targeting:** percentage rollouts and rules on your application's context.
- **Team control:** environments, app-scoped keys, individual accounts, and RBAC.
- **Change history:** audit logs, flag rollback, and last-reported usage.
- **Configuration tools:** JSON import/export, evaluation explanations, and a simulator.

![Partly dashboard with typed flags, rollout controls, and usage reports](docs/images/dashboard.png)

## SDKs

| Language | Example | Reference |
| --- | --- | --- |
| Python | [Quickstart](examples/python/README.md) | [SDK](sdk/python/README.md) |
| Rust | [Quickstart](examples/rust/README.md) | [SDK](sdk/rust/README.md) |
| Go | [Quickstart](examples/go/README.md) | [SDK](sdk/go/README.md) |
| Node.js / TypeScript | [Quickstart](examples/node/README.md) | [SDK](sdk/node/README.md) |

Initialize once at startup; reuse the client for local decisions. Examples use OpenFeature; native APIs are also available. [OpenFeature coverage](docs/openfeature.md#coverage-and-limits).

## Compare

<details>
<summary>Features and SDK availability</summary>

All five offer a shared, self-hosted control plane. Checked November 2026; paid features are marked.

| Capability | **Partly** | [Flipt](https://docs.flipt.io/v2/introduction) | [GO Feature Flag](https://gofeatureflag.org/docs) | [Unleash](https://docs.getunleash.io/support/oss-comparison) | [Flagsmith](https://docs.flagsmith.com/flagsmith-concepts/platform-architecture) |
| --- | --- | --- | --- | --- | --- |
| Server language | Rust | Go | Go | TypeScript / Node.js | Python / Django |
| Storage | SQLite | Git | Configuration files | PostgreSQL | PostgreSQL |
| Standalone binary | ✅ | ✅ | ✅ | ❌ | ❌ |
| Management dashboard | ✅ | ✅ | ❌ ([flag editor only](https://gofeatureflag.org/docs/configure_flag/create-flags#editor)) | ✅ | ✅ |
| Boolean flags | ✅ | ✅ | ✅ | ✅ | ✅ |
| Percentage rollouts | ✅ | ✅ | ✅ | ✅ | ✅ |
| Context-based targeting | ✅ | ✅ | ✅ | ✅ | ✅ |
| Non-Boolean results | ✅ [Types](docs/typed-results.md) | ✅ [Variants](https://docs.flipt.io/v2/concepts#variant-flags) | ✅ [Values](https://gofeatureflag.org/docs/configure_flag/create-flags) | ✅ [Variants](https://docs.getunleash.io/concepts/strategy-variants) | ✅ [Values](https://docs.flagsmith.com/managing-flags/core-management#remote-config) |
| Local backend evaluation | ✅ | ✅ | ✅ (by provider) | ✅ | ✅ (opt-in) |
| Dashboard roles | ✅ Environment roles | ✅ [Policy-based](https://docs.flipt.io/v2/configuration/authorization) | ❌ | ✅ Basic; advanced paid | ✅ [Enterprise](https://www.flagsmith.com/open-source) |
| Audit / change history | ✅ Audit log | ✅ Git history | [External notifications](https://gofeatureflag.org/docs/concepts/notifier) | ✅ Basic; advanced paid | ✅ [Enterprise](https://www.flagsmith.com/open-source) |
| OpenFeature integration | ✅ [Providers](docs/openfeature.md) | ✅ [Providers / OFREP](https://docs.flipt.io/v2/integration/openfeature) | ✅ [Providers](https://gofeatureflag.org/docs/sdk) | ✅ [Providers](https://docs.getunleash.io/sdks/openfeature) | ✅ [Providers](https://docs.flagsmith.com/integrating-with-flagsmith/openfeature) |

OpenFeature integration does not imply full conformance. Git history and notifications differ from account-level audit logs.

| SDK availability | **Partly** | [Flipt](https://github.com/flipt-io/flipt-client-sdks#language-support) | [GO Feature Flag](https://gofeatureflag.org/docs/sdk) | [Unleash](https://docs.getunleash.io/sdks) | [Flagsmith](https://docs.flagsmith.com/integrating-with-flagsmith/sdks) |
| --- | --- | --- | --- | --- | --- |
| Python, Go, Node.js | ✅ | ✅ | ✅ | ✅ | ✅ |
| Rust | ✅ Local | ✅ [Remote](https://github.com/flipt-io/flipt-server-sdks#language-support) | ✅ [Remote](https://gofeatureflag.org/docs/sdk/server_providers/openfeature_rust) | ✅ | ✅ |
| Java, .NET, Ruby, PHP | ❌ | ✅ | ✅ | ✅ | ✅ |
| Browser, iOS, Android | ❌ | ✅ | ✅ | ✅ | ✅ |

</details>

<details>
<summary>Deployment memory references</summary>

These are **different workloads and deployment sizes**, not a benchmark ranking or minimum requirements.

| RAM reference | **Partly** | [Flipt](https://github.com/flipt-io/helm-charts/blob/main/charts/flipt-v2/values.yaml) | [GO Feature Flag](https://github.com/thomaspoignant/go-feature-flag/blob/main/cmd/relayproxy/helm-charts/relay-proxy/values.yaml) | [Unleash](https://docs.getunleash.io/deploy/configuring-unleash#resource-recommendations) | [Flagsmith](https://docs.flagsmith.com/deployment-self-hosting/scaling-and-performance/sizing-and-scaling#small) |
| --- | --- | --- | --- | --- | --- |
| Server | 16.4 MiB measured idle RSS, 100 flags | Not specified | 128 MiB Helm reservation | 512 MiB–1 GiB recommended | 2 × 2 GB API workers, Small production tier |
| Additional services | SQLite included | None required | None required | PostgreSQL ≥1 GiB | Database 8 GB + task worker 2 GB in that tier |

Partly's [measurement](docs/benchmarks.md) is an observation, not a production sizing recommendation. Flipt leaves resources unset. Flagsmith's task worker is [optional](https://docs.flagsmith.com/deployment-self-hosting/scaling-and-performance/asynchronous-task-processor).

</details>

## Alpha limits

- Single server; no HA or SSO. Release binaries target macOS ARM64 and Linux x86_64.
- Flat records and required fields; no nested values, arrays, or weighted experiments. [Type and policy limits](docs/typed-results.md).
- SDKs keep working during server outages. Opt into `cache_dir` to recover after an application restart. Revocation takes effect when the client receives it.

## Development

`task setup` prepares development tools and hooks. `task check` runs lint and security checks; `task test` builds and tests all components. [Commands and release workflow](docs/releasing.md#build-and-verify).

[Server guide](crates/partly-server/README.md) · [HTTP API](docs/openapi.json) · [Evaluation tools](docs/evaluation.md) · [Roadmap](docs/roadmap.md) · [Apache-2.0 license](LICENSE)
