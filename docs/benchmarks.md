# Local feature flag benchmarks

This benchmark exercises the same backend task in Partly, Flipt v2 and GO Feature Flag. A client fetches the Boolean flag definitions it needs for local evaluation. A separate test times Python application lookups after the server has stopped.

## Results from December 6, 2026

The optimized Partly candidate completed all 196,608 of its policy requests. At 100 flags and 96 readers it served 94,916 successful full reads/s, up from 13,501/s on the original candidate. Flipt still served the most unchanged reads at 32 readers with both flag counts. Both runs used the same three native binaries except for Partly, the same Python SDK wheels, and the same load generator. Each ran on macOS 27.2.1 ARM64 on an Apple M4 Pro with 14 logical CPUs and 48 GiB of memory. [Original measurements](benchmark-results/2026-12-06.json), [optimized measurements](benchmark-results/2026-12-06-optimized.json).

| 100 configured flags | Partly candidate | Flipt v2.14.2 | GO Feature Flag v1.59.1 |
| --- | ---: | ---: | ---: |
| Fresh process startup median / p95 (ms) | 11.71 / 18.95 | 81.01 / 95.66 | 28.99 / 31.38 |
| Idle RSS (MiB) | 16.39 | 65.42 | 62.25 |
| Idle Go heap allocation (MiB) | Unmeasured | 8.55 | 6.79 |
| Installed executable (MiB) | 10.28 | 102.61 | 123.66 |
| Fixture on disk after shutdown (KiB) | 164.00 | 13.73 | 9.44 |
| Full policy body (bytes) | 3,285 | 20,844 | 8,462 |
| Full reads/s at 32 readers | 53,152 | 14,231 | 31,549 |
| Full read p50 / p95 at 32 readers (ms) | 0.439 / 1.399 | 1.605 / 5.704 | 0.836 / 2.145 |
| Server CPU ms per 1,000 full reads at 32 readers | 37.33 | 578.83 | 214.32 |
| Peak sampled RSS at 32 readers, full reads (MiB) | 20.95 | 98.38 | 103.34 |
| Unchanged reads/s at 32 readers | 60,631 | 66,535 | 42,239 |
| Full reads/s at 96 readers | 94,916 | 15,275 | 35,755 |
| Unchanged reads/s at 96 readers | 91,167 | 72,454 | 47,287 |

Every product completed every request in the optimized comparison, 589,824 in total. Partly's throughput was highest at 14 of 16 tested combinations of flag count, concurrency and response type. In the two remaining cases, Flipt served 67,683 versus Partly's 60,552 unchanged reads/s at 10 flags, and 66,535 versus 60,631 at 100 flags. At 100 flags and 32 readers, the load driver consumed approximately 5.9 CPU cores for Partly's unchanged reads and the server consumed 2.2. The two processes shared this machine.

![Measured idle memory, local Python evaluation, and full policy throughput at 96 readers](images/benchmarks.svg)

### What changed in Partly

The original server authorized the key, selected the application's flags, serialized the policy and computed its ETag on each read. The optimized server reuses encoded policy bytes and the ETag, checks a warm key against its environment and application, and invalidates cached state on committed changes. The connection limit increased from 64 to 128 while the active request limit stayed at 64. The candidate also reduced header copying, log formatting and idle-timer rescheduling on the request path. [Policy cache](../crates/partly-server/src/store/app_policy.rs), [connection and request limits](../crates/partly-server/src/server/limits.rs).

| 100 configured flags | Original Partly | Optimized Partly |
| --- | ---: | ---: |
| Full reads/s at 32 readers | 16,488 | 53,152 |
| Full read p95 at 32 readers (ms) | 5.252 | 1.399 |
| Server CPU ms per 1,000 full reads at 32 readers | 104.69 | 37.33 |
| Unchanged reads/s at 32 readers | 16,010 | 60,631 |
| Full reads/s at 96 readers | 13,501 | 94,916 |
| Failed full reads at 96 readers, out of 12,288 attempts | 490 | 0 |
| Failed unchanged reads at 96 readers, out of 12,288 attempts | 379 | 0 |

**Cache size matters.** A separate single-reader test cycled through application IDs and keys in order over one keep-alive connection. Each application selected the same 100 flags. Three rotated trials verified 19,008 bodyless 304s per case against the individual application ETags. The initial cache evicted the oldest policy and suffered when 33 applications competed for 32 slots. The final cache evicts a randomly selected policy when it is full. The bound covers cache-resident policies. In-flight responses can still hold references to older bytes.

| Active applications | Original, no cache (reads/s) | Initial 32-slot cache (reads/s) | Final 32-slot cache (reads/s) | Final server CPU ms per 1,000 |
| --- | ---: | ---: | ---: | ---: |
| 1 | 7,467 | 11,952 | 13,821 | 20.32 |
| 32 | 7,497 | 13,592 | 13,118 | 21.33 |
| 33 | 7,505 | 6,992 | 12,794 | 25.68 |

At 33 applications, switching replacement policy reduced server CPU from 89.49 to 25.68 ms per 1,000 attempts. The 1- and 32-application cases fit in the cache and do not exercise replacement. This test used a sequential Python HTTP driver for every binary. The main comparison used the Go load generator and a single application.

**Load generator sensitivity.** In a separate 100-flag unchanged-read check, the total stayed at 32 readers. With one 32-reader Go process versus two simultaneous 16-reader processes, successful reads/s changed from 60,387 to 96,087 for Partly, from 59,680 to 64,471 for Flipt, and from 38,676 to 47,970 for GO Feature Flag. All 294,912 requests succeeded. Each product and layout ran three times with 16,384 requests per trial. Timing included output and process exit. This shows how much host scheduling and the load driver can affect relative throughput. The main comparison above uses one process for all products. [Sensitivity inputs, individual trial summaries and artifact fingerprints](benchmark-results/2026-12-06-sensitivity.json).

The source manifests describe each checkout at measurement time. The SHA-256 digests identify the actual executable bytes, including the original candidate built before the last dashboard styling changes. The SHA-256 prefixes are `6a56acb9` for the original Partly executable and `5ae3a61b` for the optimized one. Both reports include the complete hashes, raw startup samples, package versions and aggregate results for every HTTP workload.

### Local Python evaluation

All three clients returned both flag values with their server stopped. Median batch means in the optimized comparison were **0.538 µs** for Partly native, **4.833 µs** for Flipt native and **76.565 µs** for GO Feature Flag's in-process OpenFeature provider. Each value is the median of five batch averages, with 10,000 calls per batch. The Python wheel and bindings stayed the same between the original and optimized measurements. The change in the measured Python time cannot be credited to server tuning. Binding, result-object construction and provider layers differ across the three public APIs.

![Median Python lookup time for each product with the policy server offline](images/benchmarks-sdk.svg)

These measurements apply to simple Boolean flags on one host. They cover one caller for local evaluation and a fixed number of concurrent loopback readers for policy delivery. TLS, remote Git storage, heavy rule trees, concurrent writes, synchronized fleets and long-running memory behavior need separate measurements. Throughput at the largest reader count is one observed point on this machine.

## Reproduce the comparison

Use a quiet host with Git, Go, a release build of Partly and a matching installed-package wheel. The commands below use regular CPython 3.14 on macOS ARM64. All benchmark dependencies and outputs stay under `.cache/benchmarks`. Run from the repository root.

```sh
cargo build --release --locked -p partly-server
.venv/bin/maturin build --release --locked -m sdk/python/Cargo.toml -i .venv/bin/python --out .cache/benchmarks/wheel
uv venv --python .venv/bin/python .cache/benchmarks/venv
uv pip install --python .cache/benchmarks/venv/bin/python --only-binary :all: \
  .cache/benchmarks/wheel/*.whl flipt-client==1.5.0 gofeatureflag-python-provider==1.4.0 \
  openfeature-sdk==0.10.0 psutil==7.2.2
task benchmark -- --fetch
task benchmark
```

The first task downloads the pinned upstream macOS ARM64 release archives and verifies their SHA-256 digests before extracting the executables. On another architecture, supply native binaries with `task benchmark -- --flipt /path/to/flipt --goff /path/to/go-feature-flag`. The report records each binary's actual version and digest. The final line of the run gives the path to its summary JSON. The same directory contains per-request latency samples, each generated service configuration, temporary local credentials and process logs. Keep this directory private.

Regenerate both graphics from a recorded run with standard Python; no servers or plotting packages are needed.

```sh
python3 tests/benchmarks/chart.py docs/benchmark-results/2026-12-06-optimized.json \
  docs/images/benchmarks.svg docs/images/benchmarks-sdk.svg
```

## What the harness measures

- **Flag semantics.** Each service gets 10 flags, then 100 flags, split evenly between always true and always false. Partly uses a populated SQLite database and a scoped application key. Flipt uses a local Git origin, local storage and a static token. GO Feature Flag uses the file retriever and an evaluation key. Bootstrap, flag authoring, the first storage synchronization and binary downloads finish before timing starts. The harness checks names and Boolean values, rejects an unexpected successful unauthenticated request, and verifies a real ETag returns a bodyless 304.
- **Fresh process startup.** Five independent launches per product and flag count, rotating product order. The timer starts just before spawning the process and ends after an authenticated request returns all expected flag definitions. Probes retry approximately every 2 ms. The OS filesystem cache stays warm. Setup, cold machine boot and unprimed network storage take separate measurements.
- **HTTP delivery.** A compiled Go standard-library driver uses HTTP/1.1 keep-alive over loopback and requests uncompressed bodies. The response sizes in the table reflect each product’s wire format. Each trial sends 4,096 requests with 1, 8, 32 or 96 concurrent readers, each issuing its next request after its last response. A full refresh must return HTTP 200 and the expected byte count. An unchanged refresh sends the server's ETag and must return 304 with zero body bytes. Connections start fresh for each case and have a two-second request deadline. The harness alternates workload order across three independent process trials. Latency starts before the HTTP call and ends after reading the complete body. Throughput counts successful reads per wall second, including time spent on failures. p50 and p95 use nearest rank over successful requests. This closed-loop model measures a fixed reader population and omits an independently arriving request queue.
- **CPU and memory.** The harness samples user and system CPU time and RSS for the server and its live descendants. Loaded RSS is the largest sample taken at roughly 25 ms intervals, and can miss a short peak. CPU per 1,000 attempts includes errors. Load-driver CPU is recorded separately. Its approximate average core use divides total driver-process CPU, including launch, sorting and output, by the elapsed request-loop time. Idle RSS is the median across launches, 250 ms after readiness. On idle-only rounds, Flipt and GO Feature Flag expose Go's `go_memstats_heap_alloc_bytes`; we report the median of two samples. Partly exposes no equivalent Rust allocator counter. RSS includes other resident memory, including mapped code, stacks and allocator overhead.
- **Disk.** Executable size is the installed native file's byte length. Fixture state is the sum of ordinary file lengths after shutdown, including SQLite data, GO Feature Flag configuration or the Flipt local Git origin and storage. Sparse allocation, filesystem compression, optional databases, logs, SDK packages and backup retention are outside the measurement.
- **Python lookups.** A separate process initializes one public client against each live server with the 10-flag fixture. The server then exits. The client looks up one true and one false flag using a fixed targeting ID, supplying the opposite default where an API requires one. Incorrect answers fail the run. After 200 warmup calls, five batches of 10,000 calls time local Boolean decisions, including binding and wrapper costs. Partly and Flipt use their native Python clients. GO Feature Flag uses its public OpenFeature provider in in-process WASM mode, one WASM worker for the single caller and usage export disabled. The Flipt Python OpenFeature provider available for these versions uses remote evaluation, so the comparison uses the local Flipt client. The results describe these specific public API paths.

The common HTTP endpoints follow the vendors' local-evaluation contracts. A refresh transfers configuration for many future local lookups and has a separate cost from application evaluation. [Flipt v2.14.2 snapshot integration test](https://github.com/flipt-io/flipt/blob/v2.14.2/build/testing/integration/snapshot/snapshot_test.go), [GO Feature Flag provider wire protocol](https://gofeatureflag.org/specification/implementing-a-provider), [Flipt local Python client](https://pypi.org/project/flipt-client/1.5.0/), [GO Feature Flag Python provider](https://pypi.org/project/gofeatureflag-python-provider/1.4.0/).

The server artifacts come from the official [Flipt v2.14.2 release](https://github.com/flipt-io/flipt/releases/tag/v2.14.2) and [GO Feature Flag v1.59.1 release](https://github.com/thomaspoignant/go-feature-flag/releases/tag/v1.59.1).
