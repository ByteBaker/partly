# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Small local baseline, not a load test. Run with the release binary and wheel."""
import argparse
import asyncio
import json
import math
import os
import platform
import re
import signal
import statistics
import subprocess
import tempfile
import time
import timeit
from collections import Counter
from contextlib import contextmanager
from pathlib import Path

import httpx

from partly import Client, Decision

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("PARTLY_BINARY", ROOT / "target/release/partly")).resolve()


@contextmanager
def running_server(log=None):
    with tempfile.TemporaryDirectory(prefix="partly-bench-") as directory:
        process = subprocess.Popen(
            [str(BINARY), "serve", "--port", "0", "--db", str(Path(directory) / "partly.db"),
             "--log-level", "debug" if log else "info"],
            cwd=directory, stdout=subprocess.PIPE, stderr=log, text=True,
        )
        try:
            line = process.stdout.readline().strip()
            if "listening at " not in line:
                raise RuntimeError("Benchmark server failed to start")
            yield process, line.split("listening at ", 1)[1]
        finally:
            if process.poll() is None:
                process.send_signal(signal.SIGINT)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            process.stdout.close()


def benchmark_app(admin, url, flag):
    admin.post(f"{url}/api/setup", json={"username": "benchmark", "password": "temporary-benchmark-password"}).raise_for_status()
    admin.post(f"{url}/api/environments/development/flags", json={"key": "checkout", **flag}).raise_for_status()
    app = admin.post(f"{url}/api/environments/development/apps", json={"name": "Benchmark", "flags": ["checkout"]}).raise_for_status().json()
    return Client.builder().url(url).environment("development").application_id(app["id"]).secret_key(app["keys"][0]["secret"])


def server_rss_mib(process):
    return round(int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(process.pid)], text=True)) / 1024, 2)


async def main():
    startups = []
    with httpx.Client(trust_env=False, timeout=5, headers={"X-Partly-Request": "dashboard"}) as admin:
        for _ in range(5):
            start = time.perf_counter()
            with running_server() as (_, url):
                response = admin.get(f"{url}/api/status")
                response.raise_for_status()
                startups.append((time.perf_counter() - start) * 1000)
        with running_server() as (process, url):
            client = benchmark_app(admin, url, {"mode": "percentage", "percentage": 50}).build()
            try:
                await client.init()
                samples = timeit.repeat(lambda: client.evaluate("checkout", context={"id": "user-123"}), number=100_000, repeat=5)
                rss = server_rss_mib(process)
            finally:
                await client.aclose()
    print(json.dumps({
        "platform": platform.platform(),
        "python": platform.python_version(),
        "binary_bytes": BINARY.stat().st_size,
        "startup_median_ms": round(statistics.median(startups), 2),
        "server_rss_after_setup_mib": rss,
        "python_evaluate_median_us": round(statistics.median(samples) / 100_000 * 1_000_000, 3),
        "method": "5 startup samples to first status response; 5 batches of 100,000 Python evaluate calls; one 50% flag, fixed user ID; macOS/Linux ps RSS; no application load",
    }, indent=2))


async def observe(client, expected, start, interval):
    async with asyncio.timeout(2 * interval + 5):
        while client.evaluate("checkout") is not expected:
            await asyncio.sleep(0.01)
        return 1000 * (time.perf_counter() - start)


def p95(sorted_samples):
    return sorted_samples[math.ceil(0.95 * len(sorted_samples)) - 1]


async def polling_case(interval):
    with tempfile.TemporaryFile(mode="w+") as log, running_server(log) as (process, url), httpx.Client(
        trust_env=False, timeout=5, headers={"X-Partly-Request": "dashboard"},
    ) as admin:
        path = f"{url}/api/environments/development/flags/checkout"
        builder = benchmark_app(admin, url, {"mode": "disabled"}).poll_interval(interval)
        clients = [builder.build() for _ in range(8)]
        samples = []
        failed = 0
        try:
            await asyncio.gather(*(client.init() for client in clients))
            assert all(client.evaluate("checkout") is Decision.DISABLED for client in clients)
            await asyncio.sleep(interval * 1.25)
            for mode, expected in [("enabled", Decision.ENABLED), ("disabled", Decision.DISABLED)]:
                impact = admin.get(f"{path}/impact").raise_for_status().json()
                admin.put(path, json={"mode": mode}, headers={
                    "X-Partly-Confirm": "development/checkout", "X-Partly-Impact": impact["token"],
                    "X-Partly-Version": str(impact["version"]),
                }).raise_for_status()
                start = time.perf_counter()
                seen = await asyncio.gather(*(observe(client, expected, start, interval) for client in clients),
                                            return_exceptions=True)
                samples.extend(value for value in seen if isinstance(value, float))
                failed += sum(isinstance(value, BaseException) for value in seen)
                if failed:
                    break
            rss = server_rss_mib(process)
        finally:
            await asyncio.gather(*(client.aclose() for client in clients))
        log.seek(0)
        statuses = Counter(re.findall(r'route="/api/policy"[^\n]*?status=(\d+)', log.read()))
        assert statuses["200"] >= len(clients) + len(samples), "Missing successful policy requests in server log"
        samples.sort()
        return {
            "poll_seconds": interval, "clients": len(clients), "observed": len(samples), "failed_observations": failed,
            "p50_ms": round(statistics.median(samples), 1) if samples else None,
            "p95_ms": round(p95(samples), 1) if samples else None,
            "max_ms": round(max(samples), 1) if samples else None, "policy_http_responses": dict(statuses),
            "server_rss_mib": rss,
        }


async def polling():
    assert p95(range(1, 21)) == 19 and p95([1]) == 1
    results = [await polling_case(interval) for interval in (1, 30)]
    print(json.dumps({"platform": platform.platform(), "python": platform.python_version(), "polling": results,
        "method": "Eight clients in one process start together; warm up for 1.25 intervals, then enable and disable. "
                  "Measure from each HTTP write acknowledgement to first matching local decision at 10ms sampling. "
                  "p95 uses nearest rank. Policy counts include init and warmup; server debug access logging enabled.",
    }, indent=2))
    return any(r["failed_observations"] or set(r["policy_http_responses"]) - {"200", "304"} for r in results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--polling", action="store_true", help="Measure background flag propagation on loopback.")
    if parser.parse_args().polling:
        raise SystemExit(int(asyncio.run(polling())))
    asyncio.run(main())
