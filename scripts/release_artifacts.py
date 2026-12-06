# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Assemble checked release assets and verify downloads before registry promotion."""

import argparse
import hashlib
import io
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path, PurePosixPath
from typing import Any

REPOSITORY = "ByteBaker/partly"
ORIGINAL_ALPHA = ("v0.0.1", "e3a111b37b8636c5ea7c6eb30610e47666a999eb")
PLATFORMS = {
    "x86_64-unknown-linux-musl": ("linux-amd64", "manylinux*_x86_64"),
    "aarch64-unknown-linux-musl": ("linux-arm64", "manylinux*_aarch64"),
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


def platform_files(directory: Path, version: str, target: str, *, legacy: bool = False) -> set[str]:
    platform, wheel_tag = PLATFORMS[target]
    names = {f"partly-{target}.tar.gz", f"partly-go-{version}-{platform}.tar.gz",
             f"partly-node-{version}-{platform}.tgz"}
    for abi in (("314",) if legacy else ("312", "313", "314")):
        wheels = list(directory.glob(f"partly_sdk-{version}-cp{abi}-cp{abi}-{wheel_tag}.whl"))
        if len(wheels) != 1:
            raise ValueError(f"Expected one cp{abi} wheel for {target}")
        names.add(wheels[0].name)
    if target == "x86_64-unknown-linux-musl":
        names |= {f"partly_sdk-{version}.tar.gz", f"partly-rust-{version}.crate"}
    return names


def merge_sdk_archives(directory: Path, version: str, language: str) -> dict[str, bytes]:
    """Require identical sources across runners and exactly one host library per archive."""
    merged: dict[str, bytes] = {}
    common: set[str] | None = None
    for platform, _ in PLATFORMS.values():
        node = language == "node"
        name = f"partly-{language}-{version}-{platform}"
        root = "package" if node else name
        native = (f"native/{platform.replace('amd64', 'x64')}/partly.node" if node
                  else f"native/{platform.replace('-', '_')}/libpartly_ffi.a")
        files: set[str] = set()
        with tarfile.open(directory / (name + (".tgz" if node else ".tar.gz"))) as archive:
            for member in archive:
                if member.isdir():
                    continue
                path = PurePosixPath(member.name)
                if not member.isfile() or len(path.parts) < 2 or path.parts[0] != root or ".." in path.parts:
                    raise ValueError(f"Unexpected entry in {name}: {path}")
                relative = str(path.relative_to(root))
                if relative in files or (relative.startswith("native/") and relative != native):
                    raise ValueError(f"Unexpected package file: {relative}")
                files.add(relative)
                entry = archive.extractfile(member)
                assert entry is not None
                data = entry.read()
                if node and relative == "package.json":
                    package = json.loads(data)
                    if package["name"] != "partly-sdk" or package["version"] != version:
                        raise ValueError("Wrong Node package identity")
                    package.pop("private", None)
                    package["os"] = ["darwin", "linux"]
                    package["cpu"] = ["arm64", "x64"]
                    data = (json.dumps(package, indent=2) + "\n").encode()
                if relative in merged and data != merged[relative]:
                    raise ValueError(f"Conflicting SDK files: {relative}")
                merged[relative] = data
        if native not in files or not merged[native]:
            raise ValueError(f"Missing native library: {native}")
        files.remove(native)
        if common is not None and files != common:
            raise ValueError(f"Inconsistent {language} package contents")
        common = files
    return merged


def registry_packages(directory: Path, version: str) -> None:
    """Build one npm tarball and one local Go module proxy from the qualified host archives."""
    node = merge_sdk_archives(directory, version, "node")
    with tarfile.open(directory / f"partly-sdk-{version}.tgz", "w:gz") as archive:
        for name, data in sorted(node.items()):
            member = tarfile.TarInfo("package/" + name)
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))

    go = merge_sdk_archives(directory, version, "go")
    module = "github.com/ByteBaker/partly/sdk/go"
    tag = "v" + version
    with zipfile.ZipFile(directory / f"partly-go-proxy-{version}.zip", "w") as proxy:
        for prefix in ("", "openfeature/"):
            path = module + ("/openfeature" if prefix else "")
            files = {key.removeprefix(prefix): data for key, data in go.items()
                     if key.startswith("openfeature/") == bool(prefix)}
            if prefix:
                files["go.mod"] = files["go.mod"].replace(f"\nreplace {module} => ..\n".encode(), b"\n")
            if f"module {path}" not in files["go.mod"].decode().splitlines():
                raise ValueError("Wrong Go module identity")
            buffer = io.BytesIO()
            with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
                for name, data in sorted(files.items()):
                    archive.writestr(f"{path}@{tag}/{name}", data)
            base = path.replace("ByteBaker", "!byte!baker") + "/@v/"
            proxy.writestr(base + "list", tag + "\n")
            proxy.writestr(base + tag + ".info", json.dumps({"Version": tag}))
            proxy.writestr(base + tag + ".mod", files["go.mod"])
            proxy.writestr(base + tag + ".zip", buffer.getvalue())


def assemble(source: Path, output: Path, version: str, commit: str, run_id: str) -> None:
    release_version(f"v{version}")
    if not re.fullmatch(r"[0-9a-f]{40}", commit) or not re.fullmatch(r"[1-9][0-9]*", run_id):
        raise ValueError("Expected the release commit and GitHub workflow run ID")
    if {path.name for path in source.iterdir()} != {f"partly-{target}" for target in PLATFORMS}:
        raise ValueError("All release platform artifacts are required")
    files: list[Path] = []
    for target in PLATFORMS:
        directory = source / f"partly-{target}"
        if verify(directory).keys() != platform_files(directory, version, target):
            raise ValueError(f"Unexpected release assets for {target}")
        files.extend(path for path in directory.iterdir() if path.name != "SHA256SUMS")
    if output.exists():
        raise FileExistsError(output)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent, prefix=".partly-bundle-") as temporary:
        stage = Path(temporary) / "assets"
        stage.mkdir()
        for path in files:
            shutil.copy2(path, stage / path.name)
        registry_packages(stage, version)
        (stage / "release.json").write_text(json.dumps({
            "version": version, "commit": commit, "run_id": int(run_id), "repository": REPOSITORY, "format": 2,
        }, indent=2) + "\n")
        (stage / "SHA256SUMS").write_text("".join(
            f"{checksum(path)}  {path.name}\n" for path in sorted(stage.iterdir())
        ))
        verify(stage)
        stage.rename(output)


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


def expected_files(directory: Path, tag: str, commit: str, metadata: dict[str, Any]) -> set[str]:
    version = release_version(tag)
    legacy = (tag, commit) == ORIGINAL_ALPHA and "format" not in metadata
    if not legacy and metadata.get("format") != 2:
        raise ValueError("Unknown release bundle format")
    expected: set[str] = {"release.json"}
    if not legacy:
        expected |= {f"partly-sdk-{version}.tgz", f"partly-go-proxy-{version}.zip"}
    for target in PLATFORMS:
        if not legacy or target != "aarch64-unknown-linux-musl":
            expected |= platform_files(directory, version, target, legacy=legacy)
    return expected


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
    metadata: dict[str, Any] = json.loads((output / "release.json").read_text())
    expected = expected_files(output, tag, commit, metadata)
    if files.keys() != expected:
        raise ValueError("Incomplete or unexpected GitHub release assets")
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
