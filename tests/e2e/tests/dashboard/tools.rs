// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;

const CONFIG: &str = "/api/environments/development/config";

#[tokio::test]
async fn simulator_explains_drafts_without_saving_or_showing_stale_results() -> Result {
    let (server, admin) = fixture().await?;
    let saved = json!({"mode":"typed","result_type":"string","selected":"standard","other":"basic",
        "rollout":{"mode":"custom","action":"enable","groups":[[{"k":"plan","op":"matches","v":"pro"}]]}});
    admin.flag("development", "offer", saved.clone()).await?;
    admin.flag("development", "exact", json!({"mode":"custom","action":"enable","groups":[[{"k":"id","op":"eq","v":u64::MAX}]]})).await?;
    let audits = "/api/environments/development/audits";
    let before = admin.get(audits).await?;
    run("simulate-flag", async |ui| {
        let page = &ui.page;
        login(page, &server, "flags", "development").await?;
        let value = page.get_by_label("Selected value", true);
        value.fill("premium draft", None).await?;
        let opener = page
            .locator(".flag-row[data-key=offer]")
            .get_by_role(Button, named("Try context"));
        opener.click(None).await?;
        let dialog = page.get_by_role(Dialog, named("Try context"));
        focused(dialog.get_by_role(Button, named("Close")), true).await?;
        let field = dialog.get_by_label("Context JSON", true);
        let evaluate = dialog.get_by_role(Button, named("Evaluate"));
        for (context, error) in [
            (r#"{"plan":{}}"#, "flat object"),
            ("{invalid", "valid JSON"),
            (r#"{"plan":false}"#, "plan"),
        ] {
            field.fill(context, None).await?;
            evaluate.click(None).await?;
            expect(dialog.get_by_role(Alert, None))
                .to_contain_text(error)
                .await?;
        }
        field.fill(r#"{"plan":"pro"}"#, None).await?;
        evaluate.click(None).await?;
        let output = dialog.locator(".simulation-result");
        expect(output.clone())
            .to_contain_text("premium draft")
            .await?;
        expect(output.clone())
            .to_contain_text("Group 1 · Matched")
            .await?;
        expect(output.clone())
            .to_contain_text("plan Matches \"pro\" · Matched")
            .await?;
        let mut held = hold_route(page, "**/simulate").await?;
        evaluate.click(None).await?;
        let first = pending(&mut held).await?;
        field.fill(r#"{"plan":"private-value"}"#, None).await?;
        evaluate.click(None).await?;
        pending(&mut held).await?.continue_(None).await?;
        expect(output.clone()).to_contain_text("basic").await?;
        first.continue_(None).await?;
        page.wait_for_load_state(Some(playwright_rs::WaitUntil::NetworkIdle))
            .await?;
        expect(output.clone())
            .to_contain_text("Group 1 · Did not match")
            .await?;
        assert!(
            !output
                .text_content()
                .await?
                .unwrap_or_default()
                .contains("private-value")
        );

        dialog
            .get_by_role(Button, named("Close"))
            .click(None)
            .await?;
        page.get_by_role(Button, named("Keep editing"))
            .click(None)
            .await?;
        expect(field)
            .to_have_value(r#"{"plan":"private-value"}"#)
            .await?;
        page.keyboard().press("Escape", None).await?;
        page.get_by_role(Button, named("Discard changes"))
            .click(None)
            .await?;
        focused(opener, true).await?;
        expect(value).to_have_value("premium draft").await?;
        expect(page.get_by_role(Button, named("Save offer")))
            .to_be_enabled()
            .await?;
        page.locator(".flag-row[data-key=exact]")
            .get_by_role(Button, named("Try context"))
            .click(None)
            .await?;
        for (sample, expected) in [(u64::MAX, "true"), (u64::MAX - 1, "false")] {
            dialog
                .get_by_label("Context JSON", true)
                .fill(&format!(r#"{{"id":{sample}}}"#), None)
                .await?;
            evaluate.click(None).await?;
            pending(&mut held).await?.continue_(None).await?;
            expect(dialog.locator(".result-value"))
                .to_have_text(expected)
                .await?;
        }
        assert_eq!(admin.get(CONFIG).await?["flags"]["offer"], saved);
        assert_eq!(admin.get(audits).await?, before);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn configuration_transfers_exact_rules_and_requires_each_changed_flag_confirmation() -> Result
{
    let (server, admin) = fixture().await?;
    let rule = json!({"mode":"custom","action":"enable","groups":[[{"k":"count","op":"lt","v":u64::MAX}]]});
    admin.flag("development", "orders", rule.clone()).await?;
    admin
        .flag("development", "search", json!({"mode":"disabled"}))
        .await?;
    admin.app("development", "Store", &["orders"]).await?;
    run("transfer-configuration", async |ui| {
        let page = &ui.page;
        login(page, &server, "apps", "development").await?;
        page.locator(".app-settings summary").click(None).await?;
        let app_name = page.get_by_label("Application name for Store", true);
        app_name.fill("Unsaved name", None).await?;
        let opener = page.get_by_role(Button, named("Configuration"));
        opener.click(None).await?;
        let dialog = page.get_by_role(Dialog, named("Configuration"));
        focused(dialog.get_by_role(Button, named("Close")), true).await?;
        let waiter = page.expect_download(Some(10000.0)).await?;
        dialog
            .get_by_role(Button, named("Export JSON"))
            .click(None)
            .await?;
        let export = waiter.wait().await?;
        assert_eq!(export.suggested_filename(), "partly-development.json");
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("partly-development.json");
        export.save_as(&path).await?;
        let mut config: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(config, admin.get(CONFIG).await?);
        assert_eq!(config["flags"]["orders"], rule);
        let file = dialog.get_by_label("Import configuration file", true);
        let preview = dialog.get_by_role(Button, named("Preview changes"));
        let apply = dialog.get_by_role(Button, named("Apply changes"));
        file.set_input_files(&path, None).await?;
        preview.click(None).await?;
        expect(dialog.clone())
            .to_contain_text("No changes to apply.")
            .await?;
        expect(apply.clone()).to_be_hidden().await?;
        std::fs::write(&path, "{}")?;
        file.set_input_files(&path, None).await?;
        preview.click(None).await?;
        expect(dialog.get_by_role(Alert, None))
            .to_be_visible()
            .await?;
        expect(apply.clone()).to_be_hidden().await?;

        config["flags"]["orders"]["groups"][0][0]["v"] = json!(u64::MAX - 2);
        config["flags"]["search"] = json!({"mode":"enabled"});
        config["applications"]["Mobile"] = json!(["search"]);
        std::fs::write(&path, serde_json::to_vec(&config)?)?;
        file.set_input_files(&path, None).await?;
        preview.click(None).await?;
        let orders = dialog
            .locator(".config-change")
            .filter(FilterOptions::default().has_text("Update flag · orders"));
        expect(orders.clone())
            .to_contain_text(&u64::MAX.to_string())
            .await?;
        expect(orders.clone())
            .to_contain_text(&(u64::MAX - 2).to_string())
            .await?;
        expect(orders.clone())
            .to_contain_text("Affected applications: Store")
            .await?;
        page.set_viewport_size(Viewport {
            width: 390,
            height: 844,
        })
        .await?;
        let footer = apply.bounding_box().await?.unwrap();
        assert!(footer.y >= 0.0 && footer.y + footer.height <= 844.0);
        let confirms = dialog.locator("input[name=confirmation]");
        expect(confirms.clone()).to_have_count(2).await?;
        confirms.first().fill("development/orders", None).await?;
        confirms.nth(1).fill("development/Search", None).await?;
        expect(apply.clone()).to_be_disabled().await?;
        confirms.nth(1).fill("development/search", None).await?;
        apply.click(None).await?;
        page.get_by_role(Button, named("Keep editing"))
            .click(None)
            .await?;
        expect(app_name).to_have_value("Unsaved name").await?;
        apply.click(None).await?;
        page.get_by_role(Button, named("Discard changes"))
            .click(None)
            .await?;
        expect(dialog).to_be_hidden().await?;
        expect(page.get_by_role(Heading, named("Mobile")))
            .to_be_visible()
            .await?;
        expect(page.get_by_role(Status, None))
            .to_have_text("Imported")
            .await?;
        assert_eq!(admin.get(CONFIG).await?, config);
        Ok(())
    })
    .await
}
