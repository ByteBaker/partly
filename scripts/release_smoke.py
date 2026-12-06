# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Check installed release artifacts; needs the wheel, trustme, and packaging."""

import argparse
import asyncio
import importlib.metadata
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import httpx
import trustme
from packaging.specifiers import SpecifierSet
from packaging.version import Version

import partly
from partly import Client, Decision


async def exercise(url: str, bundle: Path, verify: ssl.SSLContext) -> None:
    async with httpx.AsyncClient(
        base_url=url, verify=verify, trust_env=False, timeout=10,
        headers={"X-Partly-Request": "dashboard", "Origin": url},
    ) as admin:
        response = await admin.get("/")
        assert response.status_code == 200 and "Partly" in response.text
        response = await admin.post("/api/setup", json={
            "username": "release-smoke", "password": "release-smoke-password",
        })
        assert response.status_code == 200
        assert "; Secure" in response.headers["set-cookie"]
        response = await admin.post("/api/environments/development/flags", json={
            "key": "release_smoke", "mode": "enabled",
        })
        assert response.status_code == 201
        response = await admin.post("/api/environments/development/apps", json={"name": "Release smoke", "flags": ["release_smoke"]})
        assert response.status_code == 201
        client = Client.builder().url(url).environment("development").application_id(response.json()["id"]).secret_key(response.json()["keys"][0]["secret"]).ca_bundle(bundle).build()
        try:
            await client.init()
            assert client.evaluate("release_smoke", context={}) is Decision.ENABLED
            assert await client.refresh() is False
            impact = await admin.get("/api/environments/development/flags/release_smoke/impact")
            response = await admin.put("/api/environments/development/flags/release_smoke", json={"mode": "disabled"}, headers={"X-Partly-Confirm": "development/release_smoke", "X-Partly-Impact": impact.json()["token"], "X-Partly-Version": str(impact.json()["version"])})
            assert response.status_code == 200
            assert await client.refresh() is True
            assert client.evaluate("release_smoke", context={}) is Decision.DISABLED
        finally:
            await client.aclose()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, help="Built Partly executable")
    args = parser.parse_args()
    assert sys.implementation.name == "cpython" and (3, 12) <= sys.version_info[:2] <= (3, 14)
    assert Path(partly.__file__).resolve().is_relative_to(Path(sys.prefix).resolve()), "SDK must be installed in this environment"
    distribution = importlib.metadata.distribution("partly-sdk")
    assert Version(".".join(map(str, sys.version_info[:3]))) in SpecifierSet(distribution.metadata["Requires-Python"])
    sdk_version = Version(distribution.version)
    expression = distribution.metadata["License-Expression"] or ""
    assert expression == "Apache-2.0 AND MIT"
    for name in ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.txt", "RUST_STDLIB_NOTICES.html"):
        assert name in distribution.metadata.get_all("License-File", [])
        files = [path for path in distribution.files or [] if str(path).endswith(f".dist-info/licenses/{name}")]
        assert len(files) == 1 and Path(files[0].locate()).stat().st_size > 0, f"Missing packaged notice: {name}"
    license_text = distribution.read_text("licenses/LICENSE")
    assert license_text is not None and "Apache License" in license_text
    assert "Version 2.0, January 2004" in license_text
    with tempfile.TemporaryDirectory(prefix="partly-release-") as directory:
        work = Path(directory)
        binary = work / "partly"
        shutil.copy2(args.binary.resolve(), binary)
        output = subprocess.check_output([str(binary), "--version"], text=True, cwd=work).strip()
        assert output.startswith("partly ") and Version(output.split()[1]) == sdk_version
        ca = trustme.CA()
        certificate = ca.issue_cert("127.0.0.1")
        bundle, cert, key = (work / name for name in ("ca.pem", "server.pem", "server-key.pem"))
        ca.cert_pem.write_to_path(bundle)
        cert.write_bytes(b"".join(pem.bytes() for pem in certificate.cert_chain_pems))
        certificate.private_key_pem.write_to_path(key)
        verify = ssl.create_default_context(cafile=str(bundle))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        url = f"https://127.0.0.1:{port}"
        with (work / "server.log").open("w+") as log:
            process = subprocess.Popen([
                str(binary), "serve", "--port", str(port), "--db", str(work / "partly.db"),
                "--tls-cert", str(cert), "--tls-key", str(key),
            ], cwd=work, stdout=log, stderr=log)
            try:
                deadline = time.monotonic() + 15
                with httpx.Client(verify=verify, trust_env=False, timeout=0.5) as probe:
                    while time.monotonic() < deadline:
                        if process.poll() is not None:
                            log.seek(0)
                            raise AssertionError(f"Server exited during startup: {log.read()}")
                        try:
                            response = probe.get(f"{url}/api/status")
                            if response.status_code == 200:
                                assert response.json()["setup_required"]
                                break
                        except httpx.HTTPError:
                            pass
                        time.sleep(0.05)
                    else:
                        raise AssertionError("Packaged server did not become ready")
                assert not (work / "partly.db").exists()
                asyncio.run(exercise(url, bundle, verify))
            finally:
                if process.poll() is None:
                    process.send_signal(signal.SIGTERM)
                    try:
                        process.wait(timeout=8)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                        raise AssertionError("Server did not stop after SIGTERM") from None
            assert process.returncode == 0, "Server did not shut down cleanly"
    print(f"Release smoke passed: Partly {sdk_version} on {sys.platform}")


if __name__ == "__main__":
    main()
