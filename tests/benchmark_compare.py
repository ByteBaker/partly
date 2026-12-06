# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Compare authenticated local-evaluation policy delivery on the same machine."""

import argparse
import hashlib
import importlib.metadata
import json
import math
import os
import platform
import resource
import select
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time
from collections import Counter
from datetime import UTC, datetime
from pathlib import Path
from urllib.parse import unquote, urlsplit

import httpx
from benchmark_servers import CACHE, ROOT, digest, provision

SCRIPTS = Path(__file__).resolve().parent
PRODUCTS = ("Partly", "Flipt", "GO Feature Flag")
VENDORS = {
    "Flipt": ("v2.14.2", "flipt", "https://github.com/flipt-io/flipt/releases/download/v2.14.2/flipt_darwin_arm64.tar.gz",
              "19cb8a61139398220279da9bb987693f9af282755061e5c8df2831112157b0c3"),
    "GO Feature Flag": ("v1.59.1", "go-feature-flag", "https://github.com/thomaspoignant/go-feature-flag/releases/download/v1.59.1/go-feature-flag_1.59.1_Darwin_arm64.tar.gz",
                        "eb3e2b2ed3499703a339a9babf8d77312abdae8397a2d087bcd51725f7540f66"),
}


def fetch():
    if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
        raise SystemExit("The pinned downloads target macOS ARM64. Supply native binaries using --flipt and --goff.")
    (CACHE / "bin").mkdir(parents=True, exist_ok=True)
    for _, exe, url, expected in VENDORS.values():
        archive = CACHE / f"{exe}.tar.gz"
        if not archive.exists() or digest(archive) != expected:
            subprocess.run(["curl", "--fail", "--location", "--retry", "2", "--output", str(archive), url], check=True)
        if digest(archive) != expected:
            raise ValueError("Release archive checksum mismatch")
        with tarfile.open(archive) as tar:
            item = tar.getmember(exe)
            if not item.isfile():
                raise ValueError("Release executable is missing")
            tar.extract(item, CACHE / "bin", filter="data")


def percentile(values, q):
    if not values:
        return None
    ordered = sorted(values)
    return ordered[math.ceil(len(ordered) * q) - 1]


def counters(pid):
    import psutil

    parent = psutil.Process(pid)
    rss, cpu, count = 0, 0.0, 0
    for proc in [parent, *parent.children(recursive=True)]:
        try:
            rss += proc.memory_info().rss
            times = proc.cpu_times()
            cpu += times.user + times.system
            count += 1
        except psutil.NoSuchProcess:
            continue
    return rss, cpu, count


def go_heap_bytes(server, client):
    if server.name == "Partly":
        return None
    url = urlsplit(server.url)
    response = client.get(f"{url.scheme}://{url.netloc}/metrics", headers=server.headers)
    if response.status_code == 200:
        for line in response.text.splitlines():
            if line.startswith("go_memstats_heap_alloc_bytes "):
                return int(float(line.split()[1]))
    return None


def disk_size(directory):
    files = [p.stat() for p in directory.rglob("*") if p.is_file() and not p.is_symlink()]
    return sum(f.st_size for f in files)


def invoke_load(server, pid, conditional, workers, requests, etag, body_bytes):
    headers = dict(server.headers)
    if conditional:
        headers["If-None-Match"] = etag
    config = {"URL": server.url, "Method": server.method, "Headers": headers, "Body": server.body.decode(),
              "Workers": workers, "Requests": requests, "Status": 304 if conditional else 200,
              "BodyBytes": 0 if conditional else body_bytes}
    before_rss, before_cpu, members = counters(pid)
    children = resource.getrusage(resource.RUSAGE_CHILDREN)
    high_rss = before_rss
    with tempfile.TemporaryFile(mode="w+") as output, subprocess.Popen(
        [str(CACHE / "bin/http-load")], text=True, stdin=subprocess.PIPE, stdout=output,
    ) as load:
        json.dump(config, load.stdin)
        load.stdin.close()
        while load.poll() is None:
            rss, _, count = counters(pid)
            high_rss, members = max(high_rss, rss), max(members, count)
            time.sleep(0.025)
        if load.returncode:
            raise RuntimeError(f"HTTP load generator exited with {load.returncode}")
        output.seek(0)
        row = json.load(output)
    after_rss, after_cpu, _ = counters(pid)
    driver = resource.getrusage(resource.RUSAGE_CHILDREN)
    row.update({"workers": workers, "conditional": conditional, "rss_bytes": max(high_rss, after_rss),
                "server_cpu_seconds": after_cpu - before_cpu, "sampled_processes": members,
                "driver_cpu_seconds": driver.ru_utime + driver.ru_stime - children.ru_utime - children.ru_stime})
    return row


def local_sdk(server, client):
    worker = None
    try:
        with server.running() as (process, start):
            server.ready(process, start, client)
            url = urlsplit(server.url)
            settings = {"name": server.name, "origin": f"{url.scheme}://{url.netloc}",
                        "application": server.headers.get("X-Partly-Application"),
                        "token": server.headers.get("Authorization", server.headers.get("X-API-Key", "")).removeprefix("Bearer ")}
            worker = subprocess.Popen([sys.executable, str(SCRIPTS / "benchmarks/sdk.py")], stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, text=True)
            worker.stdin.write(json.dumps(settings) + "\n")
            worker.stdin.flush()
            if not select.select([worker.stdout], [], [], 60)[0] or worker.stdout.readline().strip() != "ready":
                raise RuntimeError(f"{server.name} SDK failed to initialize")
        stdout, _ = worker.communicate("offline\n", timeout=90)
        if worker.returncode:
            raise RuntimeError(f"{server.name} local SDK failed after server exit")
        return json.loads(stdout)
    finally:
        if worker is not None and worker.poll() is None:
            worker.kill()
            worker.wait()


def summarize(cases):
    result = []
    for conditional, workers in dict.fromkeys((c["conditional"], c["workers"]) for c in cases):
        trials = [c for c in cases if c["conditional"] == conditional and c["workers"] == workers]
        timings = [v for c in trials for v in c["success_us"]]
        attempted = sum(c["errors"] for c in trials) + len(timings)
        errors = Counter()
        for trial in trials:
            errors.update(trial["error_kinds"])
        seconds = sum(c["seconds"] for c in trials)
        result.append({"response": 304 if conditional else 200, "concurrency": workers, "requests": attempted,
                       "errors": dict(errors), "throughput_rps": round(len(timings) / seconds, 1),
                       "p50_ms": round(percentile(timings, 0.50) / 1000, 3) if timings else None,
                       "p95_ms": round(percentile(timings, 0.95) / 1000, 3) if timings else None,
                       "server_cpu_ms_per_1000_attempts": round(1e6 * sum(c["server_cpu_seconds"] for c in trials) / attempted, 2),
                       "driver_cpu_cores": round(sum(c["driver_cpu_seconds"] for c in trials) / seconds, 2),
                       "server_cpu_cores": round(sum(c["server_cpu_seconds"] for c in trials) / seconds, 2),
                       "sampled_peak_rss_mib": round(max(c["rss_bytes"] for c in trials) / 2**20, 2),
                       "peak_sampled_processes": max(c["sampled_processes"] for c in trials)})
    return result


def source_manifest(out):
    paths = ["Cargo.toml", "Cargo.lock", ".cargo", "crates", "sdk", "examples", "docs/images/logo.svg"]
    files = subprocess.check_output(["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z",
                                     "--", *paths], cwd=ROOT).decode().split("\0")
    rows = [(name, digest(ROOT / name)) for name in sorted(files) if name and (ROOT / name).is_file()]
    data = json.dumps(rows, separators=(",", ":")).encode()
    (out / "source-manifest.json").write_bytes(data)
    return {"git_head": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True, cwd=ROOT).strip(),
            "worktree_inputs_sha256": hashlib.sha256(data).hexdigest(), "paths": paths,
            "dirty": bool(subprocess.check_output(["git", "status", "--porcelain", "--", *paths], cwd=ROOT))}


def benchmark(args):
    import psutil

    binaries = {k: Path(v).resolve(strict=True) for k, v in zip(PRODUCTS, [args.partly, args.flipt, args.goff], strict=True)}
    (CACHE / "bin").mkdir(parents=True, exist_ok=True)
    subprocess.run(["go", "build", "-o", str(CACHE / "bin/http-load"), str(SCRIPTS / "benchmarks/load.go")], check=True)
    out = Path(tempfile.mkdtemp(prefix="run-", dir=CACHE))
    print(f"Raw measurements in {out}", file=sys.stderr, flush=True)
    package_versions = {d.metadata["Name"]: d.version for d in importlib.metadata.distributions()}
    result = {
        "utc": datetime.now(UTC).isoformat(timespec="seconds"), "os": platform.platform(),
        "cpu": subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip()
        if platform.system() == "Darwin" else platform.processor(),
        "logical_cpus": os.cpu_count(), "memory_bytes": psutil.virtual_memory().total, "python": platform.python_version(),
        "go_driver": subprocess.check_output(["go", "version"], text=True).strip(), "packages": package_versions,
        "binary": {}, "fixtures": [], "local_sdk": {}, "source": source_manifest(out),
        "load_trials": args.trials, "startup_trials": max(5, args.trials + 2), "requests_per_trial": args.requests,
        "harness_sha256": {p.name: digest(p) for p in [Path(__file__), SCRIPTS / "benchmark_servers.py",
                                                      SCRIPTS / "benchmarks/load.go", SCRIPTS / "benchmarks/sdk.py"]},
    }
    direct = json.loads(importlib.metadata.distribution("partly-sdk").read_text("direct_url.json") or "{}")
    wheel_url = urlsplit(direct.get("url", ""))
    wheel = Path(unquote(wheel_url.path))
    result["sdk_wheel_sha256"] = digest(wheel) if wheel_url.scheme == "file" and wheel.is_file() else None
    for name, binary in binaries.items():
        if name == "GO Feature Flag":
            build = subprocess.check_output(["go", "version", "-m", str(binary)], text=True)
            version = next((line.split()[2] for line in build.splitlines() if line.split()[:2] ==
                            ["mod", "github.com/thomaspoignant/go-feature-flag"]), "unknown")
        else:
            info = subprocess.check_output([str(binary), "--version"], text=True)
            version = info.strip() if name == "Partly" else next(line.split()[1] for line in info.splitlines() if line.startswith("Version:"))
        result["binary"][name] = {"bytes": binary.stat().st_size, "sha256": digest(binary), "version": version}
    with httpx.Client(trust_env=False, timeout=3) as client:
        for n in args.flags:
            fixtures = [provision(name, out / str(n) / name, binaries[name], n) for name in PRODUCTS]
            records = {name: {"startup": [], "idle": [], "load": [], "heap": []} for name in PRODUCTS}
            # Materialize any one-time local storage before timing starts on every product.
            for server in fixtures:
                with server.running() as (process, start):
                    server.ready(process, start, client)
            for trial in range(max(5, args.trials + 2)):
                for server in fixtures[trial % 3:] + fixtures[:trial % 3]:
                    rec = records[server.name]
                    with server.running() as (proc, start):
                        response = server.ready(proc, start, client)
                        rec["startup"].append((time.perf_counter() - start) * 1000)
                        if trial == 0:
                            rec["bytes"] = len(response.content)
                            denied = client.request(server.method, server.url, headers={"Accept-Encoding": "identity"}, content=server.body)
                            if denied.status_code not in (401, 403):
                                raise ValueError(f"{server.name} accepted an unauthenticated policy read")
                            unchanged = client.request(server.method, server.url, headers={**server.headers, "If-None-Match": response.headers["etag"]}, content=server.body)
                            if unchanged.status_code != 304 or unchanged.content:
                                raise ValueError(f"{server.name} failed conditional refresh")
                        time.sleep(0.25)
                        rec["idle"].append(counters(proc.pid)[0] / 2**20)
                        if trial >= args.trials:
                            allocation = go_heap_bytes(server, client)
                            if allocation is not None:
                                rec["heap"].append(allocation)
                        if trial < args.trials:
                            modes = [False, True] if trial % 2 == 0 else [True, False]
                            levels = args.concurrency if trial % 2 == 0 else args.concurrency[::-1]
                            for conditional in modes:
                                for workers in levels:
                                    rec["load"].append(invoke_load(server, proc.pid, conditional, workers, args.requests,
                                                                   response.headers["etag"], rec["bytes"]))
                    rec["disk_bytes"] = disk_size(server.directory)
                print(f"{n} flags, completed rotated process round {trial + 1}", file=sys.stderr, flush=True)
            for server in fixtures:
                rec = records[server.name]
                with (out / str(n) / f"{server.name}-samples.json").open("w") as raw:
                    json.dump(rec, raw)
                result["fixtures"].append({"product": server.name, "flags": n, "snapshot_bytes": rec["bytes"],
                                           "state_bytes": rec["disk_bytes"], "startup_ms": [round(x, 3) for x in rec["startup"]],
                                           "idle_rss_mib": round(statistics.median(rec["idle"]), 2),
                                           "go_heap_alloc_mib": round(statistics.median(rec["heap"]) / 2**20, 3) if rec["heap"] else None,
                                           "load": summarize(rec["load"])})
                if n == args.flags[0]:
                    result["local_sdk"][server.name] = local_sdk(server, client)
    report = out / "results.json"
    report.write_text(json.dumps(result, indent=2) + "\n")
    print(report)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fetch", action="store_true", help="Download and verify the pinned native macOS ARM64 releases, then exit.")
    parser.add_argument("--partly", default=os.environ.get("PARTLY_BINARY", ROOT / "target/release/partly"))
    parser.add_argument("--flipt", default=CACHE / "bin/flipt")
    parser.add_argument("--goff", default=CACHE / "bin/go-feature-flag")
    parser.add_argument("--flags", nargs="+", type=int, default=[10, 100])
    parser.add_argument("--concurrency", nargs="+", type=int, default=[1, 8, 32, 96])
    parser.add_argument("--requests", type=int, default=4096)
    parser.add_argument("--trials", type=int, default=3)
    args = parser.parse_args()
    if args.fetch:
        fetch()
    else:
        if min(args.flags) < 2 or min(args.concurrency) < 1 or args.trials < 1 or args.requests < max(args.concurrency):
            parser.error("Use at least two flags, one trial and one request per concurrent reader.")
        if any(len(set(levels)) != len(levels) for levels in (args.flags, args.concurrency)):
            parser.error("List each flag count and concurrency level once.")
        benchmark(args)
