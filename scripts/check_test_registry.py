# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Download testing-registry packages only when they match the GitHub release."""

import argparse
import json
import urllib.request
from pathlib import Path
from urllib.parse import urlparse

from scripts.release_artifacts import checksum, release_version, verify


def download(url: str, destination: Path, expected: Path, allowed_host: str) -> None:
    parsed = urlparse(url)
    if parsed.scheme != "https" or parsed.netloc != allowed_host:
        raise ValueError("Unexpected testing-registry download URL")
    request = urllib.request.Request(url, headers={"User-Agent": "partly-release (https://github.com/ByteBaker/partly)"})
    with urllib.request.urlopen(request, timeout=30) as response:
        contents = response.read(expected.stat().st_size + 1)
    destination.write_bytes(contents)
    if checksum(destination) != checksum(expected):
        destination.unlink()
        raise ValueError(f"Testing registry differs from the GitHub asset: {expected.name}")


def check_python(release: Path, output: Path, version: str) -> None:
    url = f"https://test.pypi.org/pypi/partly-sdk/{version}/json"
    with urllib.request.urlopen(url, timeout=30) as response:
        document = json.load(response)
    expected = {path.name: path for path in release.iterdir()
                if path.name.startswith(f"partly_sdk-{version}")}
    records = document["urls"]
    if len(records) != len(expected) or {record["filename"] for record in records} != expected.keys():
        raise ValueError("TestPyPI must contain exactly the GitHub wheels and source archive")
    for record in records:
        source = expected[record["filename"]]
        if record.get("yanked") or record["digests"]["sha256"] != checksum(source):
            raise ValueError(f"TestPyPI file is yanked or differs: {source.name}")
        download(record["url"], output / source.name, source, "test-files.pythonhosted.org")


def check_rust(release: Path, output: Path, version: str) -> None:
    source = release / f"partly-rust-{version}.crate"
    url = f"https://staging.crates.io/api/v1/crates/partly-rust/{version}"
    request = urllib.request.Request(url, headers={"User-Agent": "partly-release (https://github.com/ByteBaker/partly)"})
    with urllib.request.urlopen(request, timeout=30) as response:
        record = json.load(response)["version"]
    if record.get("yanked") or record["checksum"] != checksum(source):
        raise ValueError("Staging crate is yanked or differs from the GitHub release")
    download(f"https://static.staging.crates.io/crates/partly-rust/{source.name}",
             output / source.name, source, "static.staging.crates.io")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("registry", choices=["python", "rust"])
    parser.add_argument("release", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    verify(args.release)
    version = release_version("v" + json.loads((args.release / "release.json").read_text())["version"])
    args.output.mkdir(parents=True, exist_ok=False)
    if args.registry == "python":
        check_python(args.release, args.output, version)
    else:
        check_rust(args.release, args.output, version)


if __name__ == "__main__":
    main()
