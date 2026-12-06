// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::support::{
    browser::*,
    http::{HttpStub, Reply},
    *,
};
use std::{collections::BTreeMap, fs};

async fn site() -> Result<HttpStub> {
    let dist = root().join(".cache/playground-dist");
    let mut routes = BTreeMap::new();
    for (file, mime) in [
        ("index.html", "text/html"),
        ("style.css", "text/css"),
        ("logo.svg", "image/svg+xml"),
        ("app.js", "text/javascript"),
        ("worker.js", "text/javascript"),
        ("partly_playground.js", "text/javascript"),
        ("partly_playground_bg.wasm", "application/wasm"),
    ] {
        let contents = fs::read(dist.join(file))
            .map_err(|e| format!("Build the playground first: {file}: {e}"))?;
        let mut reply = Reply::policy(200, contents, None);
        reply.headers.push(("Content-Type".into(), mime.into()));
        routes.insert(
            format!("/partly/{}", if file == "index.html" { "" } else { file }),
            reply,
        );
    }
    HttpStub::with_routes(Reply::policy(404, Vec::new(), None), routes).await
}

#[tokio::test]
async fn shipped_site_evaluates_all_presets_and_exact_numbers_offline() -> Result {
    let server = site().await?;
    let url = format!("{}/partly/", server.url);
    let exact = serde_json::json!({
        "schema_version": 1, "project": "default", "environment": "development",
        "application_id": "shop", "revision": 1,
        "flags": {"exact": {"mode": "custom", "action": "enable",
            "groups": [[{"k": "n", "op": "eq", "v": u64::MAX}]]}}
    });
    run("public-playground", async |ui| {
        let page = &ui.page;
        page.goto(&url, None).await?;
        let result = page.locator("#result");
        expect(result.clone())
            .to_contain_text("of 10000. Select below 3500.")
            .await?;
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(p, _)| p == "/partly/partly_playground_bg.wasm")
        );
        page.context()?.set_offline(true).await?;
        server.requests.lock().unwrap().clear();
        ui.requests.lock().unwrap().clear();

        page.get_by_role(Radio, named("Custom rules"))
            .check(None)
            .await?;
        expect(result.clone())
            .to_contain_text("Group 1 · Matched")
            .await?;
        let sample = page.get_by_label("Context JSON", true);
        sample
            .fill(r#"{"plan":"private-sample","seats":5}"#, None)
            .await?;
        expect(result.clone()).to_have_text("").await?;
        let evaluate = page.get_by_role(Button, named("Evaluate"));
        evaluate.click(None).await?;
        expect(result.clone())
            .to_contain_text("Group 1 · Did not match")
            .await?;
        assert!(
            !result
                .text_content()
                .await?
                .unwrap_or_default()
                .contains("private-sample")
        );

        page.get_by_role(Radio, named("Typed record"))
            .check(None)
            .await?;
        expect(result.locator("dl")).to_contain_text("wide").await?;
        expect(result.clone()).to_contain_text("Checkout").await?;
        let policy = page.get_by_label("Policy JSON", true);
        policy.fill(&exact.to_string(), None).await?;
        page.get_by_label("Flag key", true)
            .fill("exact", None)
            .await?;
        for (number, output) in [(u64::MAX, "true"), (u64::MAX - 1, "false")] {
            sample.fill(&format!(r#"{{"n":{number}}}"#), None).await?;
            evaluate.click(None).await?;
            expect(result.locator("strong"))
                .to_have_text(output)
                .await?;
        }
        sample.fill(r#"{"n":18446744073709551616}"#, None).await?;
        evaluate.click(None).await?;
        expect(page.get_by_role(Alert, None))
            .to_contain_text("Invalid context")
            .await?;
        expect(result.clone()).to_have_text("").await?;
        policy.fill("{}", None).await?;
        evaluate.click(None).await?;
        expect(page.get_by_role(Alert, None))
            .to_contain_text("Invalid policy")
            .await?;
        assert!(server.requests.lock().unwrap().is_empty());
        assert!(
            ui.requests.lock().unwrap().is_empty(),
            "evaluate attempted a network request"
        );
        page.set_viewport_size(Viewport {
            width: 390,
            height: 844,
        })
        .await?;
        assert_eq!(
            js(page, "document.documentElement.scrollWidth <= innerWidth").await?,
            true
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn cancellation_and_timeout_discard_late_worker_results() -> Result {
    let server = site().await?;
    run("public-playground-cancel", async |ui| {
        let page = &ui.page;
        // Hold a real computed result at the message boundary to exercise termination deterministically.
        page.add_init_script(
            r#"window.Worker = class extends Worker {
          set onmessage(handler) { super.onmessage = event => {
            if (window.holdResult && !event.data.ready) {
              window.deliverLate = () => handler(event);
              document.body.dataset.held = 'yes';
            } else handler(event);
          }; }
        };"#,
        )
        .await?;
        page.goto(&format!("{}/partly/", server.url), None).await?;
        let result = page.locator("#result");
        expect(result.clone()).to_contain_text("Bucket").await?;
        js(page, "window.holdResult = true").await?;
        let evaluate = page.get_by_role(Button, named("Evaluate"));
        evaluate.click(None).await?;
        expect(page.locator("body"))
            .to_have_attribute("data-held", "yes")
            .await?;
        page.get_by_role(Button, named("Cancel"))
            .click(None)
            .await?;
        expect(evaluate.clone()).to_be_enabled().await?;
        js(page, "window.deliverLate(); true").await?;
        expect(result.clone()).to_have_text("").await?;
        evaluate.click(None).await?;
        expect(page.get_by_role(Alert, None))
            .to_contain_text("timed out")
            .await?;
        js(
            page,
            "window.holdResult = false; window.deliverLate(); true",
        )
        .await?;
        expect(result.clone()).to_have_text("").await?;
        evaluate.click(None).await?;
        expect(result).to_contain_text("Bucket").await?;
        Ok(())
    })
    .await
}
