# Publishing Partly

The original [v0.0.1 release](https://github.com/ByteBaker/partly/releases/tag/v0.0.1) already contains the binary and SDK archives. When rehearsing registry promotion of that release, skip steps 4 and 5 and select its existing tag. For a later release, use its new version and tag in every step. Select **main** for each workflow, and wait for each required check to pass. Public uploads require owner approval.

1. **Create the GitHub environments.** Open [repository environments](https://github.com/ByteBaker/partly/settings/environments) and create `release`, `testpypi`, `pypi`, `crates-staging`, and `crates-io`. For each, allow deployments from `main` only, require `ByteBaker` as reviewer, allow self-review, and disable administrator bypass. Keep `main` and `v*` tags protected against unreviewed changes, deletion, and force updates; see [repository protections](releasing.md#ci-security-and-approvals).

2. **Connect Python publishing.** On both [TestPyPI](https://test.pypi.org/manage/account/publishing/) and [PyPI](https://pypi.org/manage/account/publishing/), add a **pending publisher** with these values:

   Project: `partly-sdk` · Owner: `ByteBaker` · Repository: `partly` · Workflow: `publish-python.yml`.

   Set Environment to `testpypi` on TestPyPI and `pypi` on PyPI. This lets GitHub publish without a stored PyPI token.

3. **Prepare the first Rust uploads.** Create a separate, short-lived publishing token on [staging.crates.io](https://staging.crates.io) and [crates.io](https://crates.io). Restrict each to `partly-rust` where permitted. In GitHub, add an **environment secret** named `CARGO_PUBLISH_TOKEN`: the staging token goes in `crates-staging`, and the production token goes in `crates-io`. Keep tokens out of chat and source files. Rust needs these only for the first publication to each service.

4. **Build the GitHub release.** Open [Release artifacts](https://github.com/ByteBaker/partly/actions/workflows/release-checks.yml) → **Run workflow**. Enable **create_draft**. It runs all checks and builds the release matrix before asking you to approve the `release` environment. Review the commit, approve it, and wait for the run to finish. This creates a draft; it is not public yet.

5. **Publish the GitHub release.** Open [Releases](https://github.com/ByteBaker/partly/releases), edit the draft for the new version, and review its notes and attached files. Include the known alpha limits and keep **Set as a pre-release** enabled. Click **Publish release**. The attached packages are the source for all following uploads; do not replace them or move the tag.

6. **Test Python publishing.** Open [Promote Python package](https://github.com/ByteBaker/partly/actions/workflows/publish-python.yml). Run with **registry = testpypi**, **publish = off**. After it passes, run again with **publish = on** and approve `testpypi`. Wait for the upload and Linux/macOS installation tests to pass.

7. **Test Rust publishing.** Open [Promote Rust crate](https://github.com/ByteBaker/partly/actions/workflows/publish-rust.yml). Run with **registry = staging**, **publish = off**, **bootstrap = off**. After it passes, run again with **publish = on**, **bootstrap = on** and approve `crates-staging`. Wait for the upload and downloaded-crate tests to pass.

8. **Dry-run the production Python path.** Run **Promote Python package** with **registry = pypi**, **publish = off**. It checks that the TestPyPI packages match the GitHub release and tests them again. It uploads nothing to PyPI.

9. **Dry-run the production Rust path.** Run **Promote Rust crate** with **registry = crates-io**, **publish = off**, **bootstrap = off**. It packages the released source, checks it against GitHub and staging, and tests the staging crate. It uploads nothing to crates.io.

10. **Publish Python.** Run **Promote Python package** with **registry = pypi**, **publish = on**. Review and approve the `pypi` environment. Confirm [partly-sdk 0.0.1](https://pypi.org/project/partly-sdk/0.0.1/) appears after the run succeeds.

11. **Publish Rust.** Run **Promote Rust crate** with **registry = crates-io**, **publish = on**, **bootstrap = on**. Review and approve `crates-io`. Confirm [partly-rust 0.0.1](https://crates.io/crates/partly-rust/0.0.1) appears after the run succeeds.

12. **Replace the temporary Rust tokens.** On both Rust registries, open `partly-rust` → **Settings → Trusted Publishing**. Set owner `ByteBaker`, repository `partly`, workflow `publish-rust.yml`, and environment `crates-staging` or `crates-io` for the matching service. Revoke both bootstrap tokens and delete their GitHub environment secrets. For later releases, leave **bootstrap off**; GitHub obtains a short-lived token. After that path succeeds, enable the registry's Trusted Publishing-only setting.

## Node and Go installation rehearsal

The v0.0.1 release uses platform-specific archives. The next release workflow keeps those archives and assembles one npm tarball with all three native addons and a local Go module proxy with the native libraries. Both remain candidates until their native consumer jobs pass. The workflow uploads neither package to a registry.

From the directory with the verified assets, install the Node tarball in a fresh npm project with `npm install /absolute/path/to/partly-sdk-VERSION.tgz`. npm loads the matching addon on a supported OS and architecture. npm checks the OS and CPU independently, so it can install this tarball on Intel macOS even though importing the SDK there fails. Consumer projects can install `@openfeature/server-sdk` to use the provider.

For Go, unzip `partly-go-proxy-VERSION.zip` into an empty directory. From a separate Go module, set the following variables for this rehearsal, replacing the directory and version with the values from your release:

```sh
export GOPROXY="file:///absolute/path/to/unpacked-proxy,https://proxy.golang.org"
export GONOSUMDB='github.com/ByteBaker/partly/sdk/go*'
go get github.com/ByteBaker/partly/sdk/go@vVERSION
go get github.com/ByteBaker/partly/sdk/go/openfeature@vVERSION
```

Verify the archive against the release checksums before extracting it. Go records module hashes in the consumer's `go.sum`. The second module requires Go 1.26+ and the native module requires cgo and a C compiler. The application needs no local module replacement or Rust compiler. A direct source-repository tag cannot supply these generated native libraries. Public Go distribution still requires deciding how to serve the exact qualified module bytes. npm publication still requires owner approval and a registry promotion workflow.

Use a new version for fixes. An uploaded package version is immutable.
