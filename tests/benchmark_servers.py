# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Provision independent loopback servers for the comparative benchmark."""

import hashlib
import json
import os
import signal
import socket
import subprocess
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / ".cache/benchmarks"
TOKEN = "temporary-benchmark-token"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def flags(count):
    return {f"flag_{i:04}": i % 2 == 0 for i in range(count)}


def snapshot_values(name, payload):
    rows = payload["flags"]
    if name == "Partly":
        return {k: {"enabled": True, "disabled": False}[v["mode"]] for k, v in rows.items()}
    if name == "Flipt":
        return {item["key"]: item.get("enabled", False) for item in rows}
    return {k: v["variations"][v["defaultRule"]["variation"]] for k, v in rows.items()}


@dataclass
class Server:
    name: str
    directory: Path
    command: list
    url: str
    headers: dict
    values: dict
    method: str = "GET"
    body: bytes = b""

    @contextmanager
    def running(self):
        with (self.directory.parent / f"{self.name}.log").open("ab") as log:
            started = time.perf_counter()
            process = subprocess.Popen(self.command, cwd=self.directory, stdout=log, stderr=log, start_new_session=True)
            try:
                yield process, started
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait()

    def ready(self, process, started, client, *, setup=False):
        endpoint = self.url.replace("/api/policy", "/api/status") if setup else self.url
        while time.perf_counter() - started < 20:
            if process.poll() is not None:
                raise RuntimeError(f"{self.name} exited with {process.returncode}; see {self.directory.parent}")
            try:
                response = client.request(self.method, endpoint, headers=self.headers, content=self.body)
            except httpx.NetworkError:
                time.sleep(0.002)
                continue
            if response.status_code in (503, 404):
                time.sleep(0.002)
                continue
            response.raise_for_status()
            if not setup and snapshot_values(self.name, response.json()) != self.values:
                if self.name == "Flipt" and not response.json().get("flags"):
                    time.sleep(0.002)
                    continue
                raise ValueError(f"{self.name} returned different flags")
            return response
        raise TimeoutError(f"{self.name} snapshot unavailable for 20 seconds; see {self.directory.parent}")


def provision(name, directory, binary, count):
    directory.mkdir(parents=True)
    values = flags(count)
    http_port = port()
    origin = f"http://127.0.0.1:{http_port}"
    config = directory / "config.yml"
    headers = {"Accept-Encoding": "identity"}
    if name == "Partly":
        command = [str(binary), "serve", "--port", str(http_port), "--db", str(directory / "partly.db"),
                   "--log-level", "warn"]
        server = Server(name, directory, command, origin + "/api/policy", headers, values)
        with httpx.Client(base_url=origin, headers={"X-Partly-Request": "dashboard"}, trust_env=False) as admin:
            with server.running() as (process, start):
                server.ready(process, start, admin, setup=True)
                admin.post("/api/setup", json={"username": "benchmark", "password": "local-benchmark-password"}).raise_for_status()
                prefix = "/api/environments/development"
                for key, value in values.items():
                    admin.post(prefix + "/flags", json={"key": key, "mode": "enabled" if value else "disabled"}).raise_for_status()
                app = admin.post(prefix + "/apps", json={"name": "Benchmark", "flags": list(values)}).raise_for_status().json()
                headers.update({"Authorization": "Bearer " + app["keys"][0]["secret"],
                                "X-Partly-Environment": "development", "X-Partly-Application": app["id"]})
        return server
    if name == "Flipt":
        repo = directory / "origin"
        (repo / "default").mkdir(parents=True)
        (repo / "default/features.yaml").write_text(json.dumps({
            "version": "1.4", "namespace": {"key": "default", "name": "Default"},
            "flags": [{"key": k, "name": k, "type": "BOOLEAN_FLAG_TYPE", "enabled": v} for k, v in values.items()],
        }))
        for args in [["init", "--quiet", "--template=", "-b", "main"], ["add", "default/features.yaml"],
                     ["-c", "user.name=Benchmark", "-c", "user.email=bench@example.invalid",
                      "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "fixture"]]:
            subprocess.run(["git", "-c", "core.hooksPath=/dev/null", *args], cwd=repo, check=True)
        config.write_text(json.dumps({
            "server": {"host": "127.0.0.1", "http_port": http_port, "grpc_port": port()},
            "storage": {"default": {"remote": str(repo), "backend": {"type": "local", "path": str(directory / "storage")}}},
            "meta": {"telemetry_enabled": False, "check_for_updates": False, "state_directory": str(directory / "state")},
            "log": {"level": "WARN"},
            "authentication": {"required": True, "methods": {"token": {"enabled": True, "storage": {
                "type": "static", "tokens": {"bench": {"credential": TOKEN}}}}}},
        }))
        headers["Authorization"] = f"Bearer {TOKEN}"
        return Server(name, directory, [str(binary), "server", "--config", str(config)],
                      origin + "/client/v2/environments/default/namespaces/default/snapshot", headers, values)
    path = directory / "flags.json"
    path.write_text(json.dumps({k: {"variations": {"on": True, "off": False},
                                  "defaultRule": {"variation": "on" if v else "off"}} for k, v in values.items()}))
    config.write_text(json.dumps({"server": {"host": "127.0.0.1", "port": http_port}, "logLevel": "error",
                                 "authorizedKeys": {"evaluation": [TOKEN]}, "fileFormat": "json",
                                 "retrievers": [{"kind": "file", "path": str(path)}]}))
    headers.update({"X-API-Key": TOKEN, "Content-Type": "application/json"})
    return Server(name, directory, [str(binary), "--config", str(config)], origin + "/v1/flag/configuration",
                  headers, values, "POST", b'{"flags":[]}')
