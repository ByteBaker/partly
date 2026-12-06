# Public simulator

Try percentage rollouts, custom rules, and typed values without running a Partly
server. The page runs the shared Rust evaluator as WebAssembly in a browser
worker. Policy and context stay in that browser; nothing is stored or sent to an
evaluation API. This is a demo, not a browser SDK.

![Partly's standalone simulator](../../docs/images/playground.png)

## Run locally

From the repository root, with the usual Rust and Task development tools:

```sh
task playground:setup
task playground:build
python3 -m http.server 8081 --bind 127.0.0.1 --directory .cache/playground-dist
```

Open <http://127.0.0.1:8081>. Choose an example, edit the policy or context, and
evaluate. Inputs keep exact JSON integers. Policy input is limited to 64 KiB and
context to 16 KiB; the normal rule and type checks still apply.

The build output contains only the page, evaluator, logo and license notices.
Generated files stay under `.cache`; they are not committed.

## Publish on GitHub Pages

1. Merge this work to `main` and push it.
2. In repository **Settings → Pages**, select **GitHub Actions** as the source.
3. Protect the **github-pages** environment with a required reviewer and restrict
   deployment to `main`.
4. Run **Actions → Public simulator → Run workflow** on `main`, with deployment
   unchecked for a rehearsal. Quality, compilation and all three browser tests
   must pass before it uploads the site artifact.
5. Run it again with **Publish the tested simulator** checked and approve the
   environment deployment. The default address is
   `https://bytebaker.github.io/partly/`.
6. After opening the deployed page successfully, link the README preview image
   to that address. README files cannot execute JavaScript themselves.

The deploy job consumes the tested artifact. It does not check out or execute
repository code, and PRs cannot trigger deployment.

## Verify

```sh
cargo test --locked -p partly-playground
task browsers -- chromium firefox webkit
PARTLY_BROWSER=chromium cargo test --locked -p partly-e2e --features playground --test e2e playground::
```

Repeat the final command with `firefox` and `webkit`. Tests load the actual
WebAssembly build under `/partly/`, check example outcomes and invalid inputs,
and verify that evaluation makes no network request. Missing build output fails.

After dependency changes, regenerate the tracked notices with cargo-about 0.9.2:

```sh
cargo about generate --locked --offline --fail --config licenses/about.toml \
  --manifest-path crates/partly-playground/Cargo.toml --target wasm32-unknown-unknown \
  crates/partly-playground/notices.hbs --output-file crates/partly-playground/THIRD_PARTY_NOTICES.txt
```

[Apache-2.0](../../LICENSE). The staged site includes dependency and Rust standard
library notices.
