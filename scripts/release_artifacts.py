# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Assemble checked release assets and verify downloads before registry promotion."""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import tomllib
from pathlib import Path
from typing import Any

REPOSITORY = "ByteBaker/partly"
PLATFORMS = {
    "x86_64-unknown-linux-musl": ("linux-amd64", "manylinux*_x86_64"),
    "aarch64-apple-darwin": ("darwin-arm64", "macosx_*_arm64"),
}


def release_version(tag: str) -> str:
    if not re.fullmatch(r"v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", tag):
        raise ValueError("Expected a release tag such as v0.0.1")
    return tag[1:]


def checksum(path: Path) -> str:
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def verify(directory: Path) -> dict[str, str]:
    expected: dict[str, str] = {}
    for line in (directory / "SHA256SUMS").read_text().splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9_.-]*)", line)
        if not match or match[2] in expected or match[2] == "SHA256SUMS":
            raise ValueError("Invalid or duplicate checksum entry")
        expected[match[2]] = match[1]
    actual = {path.name for path in directory.iterdir()} - {"SHA256SUMS"}
    if not expected or actual != expected.keys():
        raise ValueError("Release files do not match the checksum list")
    for name, digest in expected.items():
        path = directory / name
        if path.is_symlink() or not path.is_file() or checksum(path) != digest:
            raise ValueError(f"Release checksum mismatch: {name}")
    return expected


def platform_files(directory: Path, version: str, target: str) -> set[str]:
    platform, wheel_tag = PLATFORMS[target]
    wheels = list(directory.glob(f"partly_sdk-{version}-cp314-cp314-{wheel_tag}.whl"))
    if len(wheels) != 1:
        raise ValueError(f"Expected one CPython 3.14 wheel for {target}")
    names = {
        wheels[0].name, f"partly-{target}.tar.gz",
        f"partly-go-{version}-{platform}.tar.gz",
        f"partly-node-{version}-{platform}.tgz",
    }
    if target == "x86_64-unknown-linux-musl":
        names |= {f"partly_sdk-{version}.tar.gz", f"partly-rust-{version}.crate"}
    return names


def assemble(source: Path, output: Path, version: str, commit: str, run_id: str) -> None:
    release_version(f"v{version}")
    if not re.fullmatch(r"[0-9a-f]{40}", commit) or not re.fullmatch(r"[1-9][0-9]*", run_id):
        raise ValueError("Expected the release commit and GitHub workflow run ID")
    if {path.name for path in source.iterdir()} != {f"partly-{target}" for target in PLATFORMS}:
        raise ValueError("Both supported platform artifacts are required")
    files: list[Path] = []
    for target in PLATFORMS:
        directory = source / f"partly-{target}"
        if verify(directory).keys() != platform_files(directory, version, target):
            raise ValueError(f"Unexpected release assets for {target}")
        files.extend(path for path in directory.iterdir() if path.name != "SHA256SUMS")
    output.mkdir(parents=True, exist_ok=False)
    for path in files:
        shutil.copy2(path, output / path.name)
    (output / "release.json").write_text(json.dumps({
        "version": version, "commit": commit, "run_id": int(run_id), "repository": REPOSITORY,
    }, indent=2) + "\n")
    (output / "SHA256SUMS").write_text("".join(
        f"{checksum(path)}  {path.name}\n" for path in sorted(output.iterdir())
    ))
    verify(output)


def github(endpoint: str) -> Any:
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{REPOSITORY}/{endpoint}"], text=True))


def validate_provenance(metadata: dict[str, Any], run: dict[str, Any], version: str, commit: str) -> None:
    if metadata.get("repository") != REPOSITORY or metadata.get("version") != version or metadata.get("commit") != commit:
        raise ValueError("Release metadata does not match the tag and repository")
    if (run.get("conclusion") != "success" or run.get("event") != "workflow_dispatch"
            or run.get("head_sha") != commit or run.get("head_branch") != "main"
            or run.get("path") != ".github/workflows/release-checks.yml"
            or run.get("repository", {}).get("full_name") != REPOSITORY):
        raise ValueError("Release requires a successful manual release run on main")


def fetch(tag: str, output: Path) -> dict[str, Any]:
    version = release_version(tag)
    release = github(f"releases/tags/{tag}")
    if release.get("draft") or release.get("tag_name") != tag:
        raise ValueError("Publish the reviewed GitHub release before promoting packages")
    # The caller checks out main with full history; tags must belong to that history.
    commit = subprocess.check_output(["git", "rev-parse", f"refs/tags/{tag}^{{commit}}"], text=True).strip()
    subprocess.run(["git", "merge-base", "--is-ancestor", commit, "origin/main"], check=True)
    manifest = subprocess.check_output(["git", "show", f"{commit}:Cargo.toml"], text=True)
    if tomllib.loads(manifest)["workspace"]["package"]["version"] != version:
        raise ValueError("The release tag and source version differ")
    output.mkdir(parents=True, exist_ok=False)
    subprocess.run(["gh", "release", "download", tag, "--repo", REPOSITORY, "--dir", str(output)], check=True)
    files = verify(output)
    expected = {"release.json"}
    for target in PLATFORMS:
        expected |= platform_files(output, version, target)
    if files.keys() != expected:
        raise ValueError("Incomplete or unexpected GitHub release assets")
    metadata: dict[str, Any] = json.loads((output / "release.json").read_text())
    run_id = metadata.get("run_id")
    if type(run_id) is not int or run_id <= 0:
        raise ValueError("Invalid release workflow run ID")
    validate_provenance(metadata, github(f"actions/runs/{run_id}"), version, commit)
    return metadata


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    collect = commands.add_parser("assemble")
    collect.add_argument("source", type=Path)
    collect.add_argument("output", type=Path)
    collect.add_argument("--version", required=True)
    collect.add_argument("--commit", required=True)
    collect.add_argument("--run-id", required=True)
    download = commands.add_parser("fetch")
    download.add_argument("tag")
    download.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.command == "assemble":
        assemble(args.source, args.output, args.version, args.commit, args.run_id)
    else:
        metadata = fetch(args.tag, args.output)
        print(json.dumps(metadata))


if __name__ == "__main__":
    main()
