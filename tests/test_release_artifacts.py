# Copyright 2026 ByteBaker
# SPDX-License-Identifier: Apache-2.0

"""Publication must reject incomplete, altered, or unverified releases."""

import io
import json
import tarfile
import zipfile
from pathlib import Path

import pytest

from scripts import check_test_registry
from scripts import release_artifacts as release

VERSION = "0.0.1"
COMMIT = "a" * 40


def checksums(directory):
    (directory / "SHA256SUMS").write_text("".join(
        f"{release.checksum(path)}  {path.name}\n"
        for path in sorted(directory.iterdir()) if path.name != "SHA256SUMS"
    ))


def write_archive(path, root, contents):
    with tarfile.open(path, "w:gz") as archive:
        for name, value in contents.items():
            member = tarfile.TarInfo(f"{root}/{name}")
            data = value.encode()
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))


@pytest.fixture
def artifacts(tmp_path):
    source = tmp_path / "artifacts"
    for target, (platform, wheel_tag) in release.PLATFORMS.items():
        directory = source / f"partly-{target}"
        directory.mkdir(parents=True)
        for abi in (312, 313, 314):
            wheel = f"partly_sdk-{VERSION}-cp{abi}-cp{abi}-{wheel_tag.replace('*', '_2_17')}.whl"
            (directory / wheel).write_text("wheel")
        for name in release.platform_files(directory, VERSION, target):
            (directory / name).write_text(f"{platform}: {name}")
        go = f"partly-go-{VERSION}-{platform}"
        module = "github.com/ByteBaker/partly/sdk/go"
        sources = {"go.mod": f"module {module}\n", "openfeature/go.mod": f"module {module}/openfeature\n\nreplace {module} => ..\n",
                   f"native/{platform.replace('-', '_')}/libpartly_ffi.a": platform}
        write_archive(directory / (go + ".tar.gz"), go, sources)
        write_archive(directory / f"partly-node-{VERSION}-{platform}.tgz", "package", {
            "package.json": json.dumps({"name": "partly-sdk", "version": VERSION, "private": True, "os": [platform.split("-")[0]]}),
            f"native/{platform.replace('amd64', 'x64')}/partly.node": platform,
        })
        checksums(directory)
    return source


def test_assembles_native_platforms_with_one_source_and_crate(artifacts, tmp_path):
    output = tmp_path / "release"
    release.assemble(artifacts, output, VERSION, COMMIT, "123")
    assert len(release.verify(output)) == 23
    assert len(list(output.glob("*.crate"))) == 1
    assert len(list(output.glob("partly_sdk-*.tar.gz"))) == 1
    assert json.loads((output / "release.json").read_text()) == {
        "version": VERSION, "commit": COMMIT, "run_id": 123, "repository": release.REPOSITORY, "format": 2,
    }


def test_original_alpha_can_still_be_promoted_but_new_bundles_require_all_targets(tmp_path):
    for target in ("aarch64-apple-darwin", "x86_64-unknown-linux-musl"):
        wheel = release.PLATFORMS[target][1].replace("*", "_2_17")
        (tmp_path / f"partly_sdk-{VERSION}-cp314-cp314-{wheel}.whl").touch()
    files = release.expected_files(tmp_path, *release.ORIGINAL_ALPHA, {})
    assert len(files) == 11 and "release.json" in files
    with pytest.raises(ValueError, match="format"):
        release.expected_files(tmp_path, "v0.0.1", COMMIT, {})
    with pytest.raises(ValueError, match="cp312"):
        release.expected_files(tmp_path, "v0.0.1", COMMIT, {"format": 2})


def test_registry_artifacts_include_all_native_libraries_and_isolated_modules(artifacts, tmp_path):
    output = tmp_path / "release"
    release.assemble(artifacts, output, VERSION, COMMIT, "123")
    with tarfile.open(output / f"partly-sdk-{VERSION}.tgz") as node:
        assert {"package/native/darwin-arm64/partly.node", "package/native/linux-arm64/partly.node",
                "package/native/linux-x64/partly.node"} <= set(node.getnames())
        metadata = node.extractfile("package/package.json")
        assert metadata is not None and "private" not in json.load(metadata)
    with zipfile.ZipFile(output / f"partly-go-proxy-{VERSION}.zip") as proxy:
        base = "github.com/!byte!baker/partly/sdk/go"
        for suffix in ("", "/openfeature"):
            stem = base + suffix + f"/@v/v{VERSION}"
            with zipfile.ZipFile(io.BytesIO(proxy.read(stem + ".zip"))) as module:
                prefix = f"github.com/ByteBaker/partly/sdk/go{suffix}@v{VERSION}/"
                assert all(name.startswith(prefix) for name in module.namelist())
                assert module.read(prefix + "go.mod") == proxy.read(stem + ".mod")
                assert b"replace " not in proxy.read(stem + ".mod")
                libs = [name for name in module.namelist() if name.endswith(".a")]
                assert len(libs) == (0 if suffix else 3)
                assert prefix + "openfeature/go.mod" not in module.namelist()


@pytest.mark.parametrize("failure", ["missing", "extra", "changed", "wrong-version", "symlink", "missing-platform", "missing-abi", "missing-native"])
def test_bad_artifacts_never_create_a_release(artifacts, tmp_path, failure):
    directory = artifacts / "partly-x86_64-unknown-linux-musl"
    source = directory / f"partly-rust-{VERSION}.crate"
    if failure == "missing":
        source.unlink()
    elif failure == "extra":
        (directory / "unreviewed.txt").write_text("extra")
        checksums(directory)
    elif failure == "changed":
        source.write_text("modified")
    elif failure == "wrong-version":
        source.rename(directory / "partly-rust-9.9.9.crate")
        checksums(directory)
    elif failure == "symlink":
        target = tmp_path / "outside"
        source.rename(target)
        source.symlink_to(target)
    elif failure == "missing-native":
        name = f"partly-node-{VERSION}-linux-amd64.tgz"
        write_archive(directory / name, "package", {"package.json": json.dumps({"name": "partly-sdk", "version": VERSION})})
        checksums(directory)
    elif failure == "missing-abi":
        next(directory.glob("*cp312*.whl")).unlink()
        checksums(directory)
    else:
        directory.rename(tmp_path / "removed-platform")
    with pytest.raises(ValueError):
        release.assemble(artifacts, tmp_path / "release", VERSION, COMMIT, "123")
    assert not (tmp_path / "release").exists()


@pytest.mark.parametrize("name", ["../secret", "/absolute", "file\nsecond", "SHA256SUMS"])
def test_rejects_unsafe_checksum_names(tmp_path, name):
    (tmp_path / "SHA256SUMS").write_text(f"{'a' * 64}  {name}\n")
    with pytest.raises(ValueError):
        release.verify(tmp_path)


def test_rejects_duplicate_checksums(tmp_path):
    (tmp_path / "file").write_text("data")
    checksums(tmp_path)
    listing = tmp_path / "SHA256SUMS"
    listing.write_text(listing.read_text() * 2)
    with pytest.raises(ValueError):
        release.verify(tmp_path)


@pytest.mark.parametrize("tag", ["main", "--help", "v0.0.1/path", "v0.0.1\ninjected", "v01.0.0", "v0.0.1-alpha.1"])
def test_invalid_tags_cannot_reach_git_or_github(tag):
    with pytest.raises(ValueError):
        release.release_version(tag)


@pytest.mark.parametrize(("field", "value"), [
    ("conclusion", "failure"), ("event", "pull_request"), ("head_sha", "b" * 40),
    ("head_branch", "untrusted"), ("path", ".github/workflows/verify.yml"),
    ("repository", {"full_name": "someone/partly"}),
])
def test_only_successful_manual_release_builds_can_be_promoted(field, value):
    metadata = {"version": VERSION, "commit": COMMIT, "repository": release.REPOSITORY}
    run = {"conclusion": "success", "event": "workflow_dispatch", "head_sha": COMMIT,
           "head_branch": "main", "path": ".github/workflows/release-checks.yml",
           "repository": {"full_name": release.REPOSITORY}}
    release.validate_provenance(metadata, run, VERSION, COMMIT)
    with pytest.raises(ValueError):
        release.validate_provenance(metadata, {**run, field: value}, VERSION, COMMIT)


def test_package_download_must_match_release_bytes(tmp_path, monkeypatch):
    expected = tmp_path / "expected"
    expected.write_bytes(b"verified")
    downloaded = tmp_path / "downloaded"
    monkeypatch.setattr(check_test_registry.urllib.request, "urlopen", lambda *a, **kw: io.BytesIO(b"modified"))
    with pytest.raises(ValueError, match="differs"):
        check_test_registry.download("https://test-files.pythonhosted.org/package", downloaded,
                                     expected, "test-files.pythonhosted.org")
    assert not downloaded.exists()
    with pytest.raises(ValueError, match="URL"):
        check_test_registry.download("https://example.com/package", downloaded,
                                     expected, "test-files.pythonhosted.org")


def test_python_registry_requires_all_files_and_matching_hashes(artifacts, tmp_path, monkeypatch):
    output = tmp_path / "release"
    release.assemble(artifacts, output, VERSION, COMMIT, "123")
    files = [path for path in output.iterdir() if path.name.startswith(f"partly_sdk-{VERSION}")]
    records = [{"filename": path.name, "digests": {"sha256": release.checksum(path)},
                "url": f"https://test-files.pythonhosted.org/{path.name}", "yanked": False}
               for path in files]

    def respond(request, **kwargs):
        if isinstance(request, str):
            return io.BytesIO(json.dumps({"urls": records}).encode())
        return io.BytesIO((output / Path(request.full_url).name).read_bytes())

    monkeypatch.setattr(check_test_registry.urllib.request, "urlopen", respond)
    downloaded = tmp_path / "registry"
    downloaded.mkdir()
    check_test_registry.check_python(output, downloaded, VERSION)
    assert {p.name for p in downloaded.iterdir()} == {p.name for p in files}
    records[0]["digests"] = {"sha256": "0" * 64}
    with pytest.raises(ValueError, match="differs"):
        check_test_registry.check_python(output, downloaded, VERSION)
    records.pop()
    with pytest.raises(ValueError, match="exactly"):
        check_test_registry.check_python(output, downloaded, VERSION)


@pytest.mark.parametrize("yanked", [False, True])
def test_staging_crate_is_verified_before_it_can_be_tested(artifacts, tmp_path, monkeypatch, yanked):
    output = tmp_path / "release"
    release.assemble(artifacts, output, VERSION, COMMIT, "123")
    source = output / f"partly-rust-{VERSION}.crate"

    def respond(request, **kwargs):
        if request.full_url.startswith("https://staging.crates.io/api/"):
            return io.BytesIO(json.dumps({"version": {"checksum": release.checksum(source), "yanked": yanked}}).encode())
        return io.BytesIO(source.read_bytes())

    monkeypatch.setattr(check_test_registry.urllib.request, "urlopen", respond)
    downloaded = tmp_path / "registry"
    downloaded.mkdir()
    if yanked:
        with pytest.raises(ValueError, match="yanked"):
            check_test_registry.check_rust(output, downloaded, VERSION)
    else:
        check_test_registry.check_rust(output, downloaded, VERSION)
        assert (downloaded / source.name).read_bytes() == source.read_bytes()
