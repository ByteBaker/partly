// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[tokio::test]
async fn delayed_restore_cannot_replace_an_open_draft() -> Result {
    let (server, admin) = fixture().await?;
    for key in ["checkout", "search"] {
        admin
            .flag(
                "development",
                key,
                json!({"mode":"percentage","percentage":25}),
            )
            .await?;
        admin
            .flag("development", key, json!({"mode":"disabled"}))
            .await?;
    }
    run("restore-race", async |ui| {
        let page = &ui.page;
        login(page, &server, "audits", "development").await?;
        let checkout = entry(page, "checkout", "Updated")
            .await?
            .get_by_role(Button, named("Restore previous settings"));
        let mut held = hold_route(page, "**/flags/checkout/impact").await?;
        checkout.click(None).await?;
        let request = pending(&mut held).await?;
        entry(page, "search", "Updated")
            .await?
            .get_by_role(Button, named("Restore previous settings"))
            .click(None)
            .await?;
        let modal = page.get_by_role(Dialog, named("Restore previous settings"));
        modal
            .get_by_label("Percentage for search", true)
            .fill("75", None)
            .await?;
        request.continue_(None).await?;
        expect(checkout).to_be_enabled().await?;
        expect(modal.get_by_label("Flag key", true))
            .to_have_value("search")
            .await?;
        expect(modal.get_by_label("Percentage for search", true))
            .to_have_value("75")
            .await?;
        Ok(())
    })
    .await
}

#[tokio::test]
async fn restore_previous_settings_uses_current_confirmation_and_new_audit() -> Result {
    let (server, admin) = fixture().await?;
    let previous = json!({"mode":"typed","result_type":"string","selected":"new","other":"old","rollout":{"mode":"custom","action":"enable","groups":[[{"k":"plan","op":"matches","v":"pro"}]]}});
    admin
        .flag("development", "checkout", previous.clone())
        .await?;
    admin
        .flag("development", "unrelated", json!({"mode":"enabled"}))
        .await?;
    let mut current = previous.clone();
    current["rollout"] = json!({"mode":"disabled"});
    admin.flag("development", "checkout", current).await?;
    run("restore-flag", async |ui| {
        let page = &ui.page;
        login(page, &server, "audits", "development").await?;
        let latest = page.locator(".audit-row").first();
        latest.locator("summary").click(None).await?;
        latest
            .get_by_role(Button, named("Restore previous settings"))
            .click(None)
            .await?;
        let modal = page.get_by_role(Dialog, named("Restore previous settings"));
        expect(modal.clone()).to_be_visible().await?;
        expect(modal.get_by_label("Flag key", true))
            .to_have_value("checkout")
            .await?;
        expect(modal.get_by_label("Flag key", true))
            .to_have_attribute("readonly", "")
            .await?;
        expect(modal.get_by_label("Selected value", true))
            .to_have_value("new")
            .await?;
        modal
            .get_by_role(Button, named("Review changes"))
            .click(None)
            .await?;
        expect(page.locator("#confirm-flag-label code"))
            .to_have_text("development/checkout")
            .await?;
        confirm_flag(page, "checkout").await?;
        expect(modal).to_be_hidden().await?;
        expect(page.get_by_role(Status, None))
            .to_have_text("Restored")
            .await?;
        let flags = admin.get("/api/environments/development/flags").await?;
        assert_eq!(flags["checkout"], previous);
        assert_eq!(flags["unrelated"], json!({"mode":"enabled"}));
        let audits = admin.get("/api/environments/development/audits").await?;
        assert_eq!(audits["audits"][0]["details"]["after"], previous);
        let old = page.locator(".audit-row").nth(1);
        old.locator("summary").click(None).await?;
        old.get_by_role(Button, named("Restore previous settings"))
            .click(None)
            .await?;
        expect(old.get_by_role(Alert, None))
            .to_contain_text("Only the latest change")
            .await?;
        assert_eq!(
            admin.get("/api/environments/development/flags").await?["checkout"],
            previous
        );
        Ok(())
    })
    .await
}

async fn entry(page: &Page, name: &str, action: &str) -> Result<Locator> {
    let row = page
        .locator(".audit-row")
        .filter(FilterOptions::default().has(page.locator(".audit-item").get_by_text(name, true)))
        .filter(FilterOptions::default().has(page.locator("summary").get_by_text(action, true)));
    row.locator("summary").click(None).await?;
    Ok(row)
}

#[tokio::test]
async fn audit_readable_states_creation_and_responsive_layout() -> Result {
    let (server, admin) = fixture().await?;
    let base = "/api/environments/development";
    admin
        .post(
            &format!("{base}/flags"),
            json!({"key":"checkout","mode":"percentage","percentage":0}),
            201,
        )
        .await?;
    let rules = json!({"mode":"custom","action":"enable","groups":[[{"k":"age","op":"ge","v":18},{"k":"email","op":"suffix","v":"<img src=x onerror=\"alert(1)\">"},{"k":"staff","op":"is","v":false}],[{"k":"plan","op":"matches","v":""}]]});
    admin
        .put(&format!("{base}/flags/checkout"), rules.clone(), 200)
        .await?;
    let mut blocked = rules;
    blocked["key"] = "blocked".into();
    blocked["action"] = "disable".into();
    admin.post(&format!("{base}/flags"), blocked, 201).await?;
    let app = admin.app("development", "Storefront", &[]).await?;
    admin
        .put(
            &format!("{base}/apps/{}", text(&app["id"])),
            json!({"name":"Shop","flags":["checkout"]}),
            200,
        )
        .await?;
    let key = &app["keys"][0];
    admin
        .put(
            &format!("/api/keys/{}", text(&key["id"])),
            json!({"name":"Checkout server"}),
            204,
        )
        .await?;
    admin
        .delete(&format!("/api/keys/{}", text(&key["id"])), 204)
        .await?;
    admin.delete(&format!("{base}/flags/blocked"), 204).await?;
    run("audit-states", async |ui| {
        let page = &ui.page;
        page.set_viewport_size(Viewport {
            width: 1440,
            height: 1000,
        })
        .await?;
        login(page, &server, "audits", "development").await?;
        expect(page.locator(".audit-row")).to_have_count(9).await?;
        let created = entry(page, "checkout", "Created").await?;
        texts(created.locator(".audit-label"), &["Created"]).await?;
        expect(created.locator(".audit-value"))
            .to_have_text("0% of users")
            .await?;
        expect(created.locator(".audit-arrow"))
            .to_have_count(0)
            .await?;
        let updated = entry(page, "checkout", "Updated").await?;
        texts(updated.locator(".audit-label"), &["Before", "After"]).await?;
        texts(
            updated.locator(".audit-value"),
            &["0% of users", "Custom rules"],
        )
        .await?;
        texts(
            updated.locator(".audit-condition"),
            &[
                "age ≥ 18",
                "email ends with “<img src=x onerror=\"alert(1)\">”",
                "staff is false",
                "plan matches “”",
            ],
        )
        .await?;
        texts(updated.locator(".audit-join"), &["AND", "AND", "OR"]).await?;
        expect(updated.locator(".audit-state").last())
            .to_contain_text("Enable when a group matches")
            .await?;
        expect(updated.locator(".audit-state").last())
            .to_contain_text("Otherwise disabled.")
            .await?;
        let deleted = entry(page, "blocked", "Deleted").await?;
        texts(deleted.locator(".audit-label"), &["Deleted"]).await?;
        expect(deleted.locator(".audit-state"))
            .to_contain_text("Disable when a group matches")
            .await?;
        expect(deleted.locator(".audit-state"))
            .to_contain_text("Otherwise enabled.")
            .await?;
        expect(deleted.locator(".audit-arrow"))
            .to_have_count(0)
            .await?;
        let created = entry(page, "Storefront", "Created").await?;
        expect(created.locator(".audit-value"))
            .to_have_text("Storefront")
            .await?;
        expect(created.locator(".audit-state"))
            .to_contain_text("No flags selected")
            .await?;
        expect(created.locator(".audit-detail"))
            .not()
            .to_contain_text("Shop")
            .await?;
        let app_updated = entry(page, "Shop", "Updated").await?;
        texts(app_updated.locator(".audit-value"), &["Storefront", "Shop"]).await?;
        expect(app_updated.locator(".audit-flags"))
            .to_have_text("checkout")
            .await?;
        let created = entry(page, "Default", "Created").await?;
        expect(created.locator(".audit-value"))
            .to_have_text("Active")
            .await?;
        expect(created.locator(".audit-state code"))
            .to_have_text(text(&key["masked_secret"]))
            .await?;
        texts(
            entry(page, "Checkout server", "Renamed")
                .await?
                .locator(".audit-value"),
            &["Default", "Checkout server"],
        )
        .await?;
        texts(
            entry(page, "Checkout server", "Revoked")
                .await?
                .locator(".audit-value"),
            &["Active", "Revoked"],
        )
        .await?;
        assert_eq!(
            page.locator(".audit-detail pre, .audit-detail img")
                .count()
                .await?,
            0
        );
        let audits = page.locator("#audits").inner_text().await?;
        assert!(!audits.contains("null") && !audits.contains(text(&key["secret"])));
        let states = updated.locator(".audit-state");
        let left = states.nth(0).bounding_box().await?.unwrap();
        let right = states.nth(1).bounding_box().await?.unwrap();
        assert!((left.width - right.width).abs() < 2.0 && right.x > left.x + left.width);
        let summary = updated.locator("summary").bounding_box().await?.unwrap();
        let timestamp = updated.locator("time").bounding_box().await?.unwrap();
        assert!((summary.x + summary.width - timestamp.x - timestamp.width).abs() <= 9.0);
        for width in [768, 390] {
            page.set_viewport_size(Viewport { width, height: 844 })
                .await?;
            assert_eq!(
                js(page, "document.documentElement.scrollWidth <= innerWidth").await?,
                true
            );
        }
        let left = states.nth(0).bounding_box().await?.unwrap();
        let right = states.nth(1).bounding_box().await?.unwrap();
        assert!((left.x - right.x).abs() < 2.0 && right.y > left.y + left.height);
        Ok(())
    })
    .await
}
