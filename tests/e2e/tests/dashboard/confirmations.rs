// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;

#[tokio::test]
async fn stale_editor_cannot_overwrite_or_delete_a_newer_flag() -> Result {
    let (server, admin) = fixture().await?;
    admin
        .flag(
            "development",
            "checkout",
            json!({"mode":"percentage","percentage":50}),
        )
        .await?;
    run("stale-editor", async |ui| {
        let page = &ui.page;
        login(page, &server, "flags", "development").await?;
        let field = page.get_by_label("Percentage for checkout", true);
        field.fill("75", None).await?;
        admin
            .flag(
                "development",
                "checkout",
                json!({"mode":"percentage","percentage":25}),
            )
            .await?;
        for action in ["Save checkout", "Delete checkout"] {
            page.get_by_role(Button, named(action)).click(None).await?;
            expect(page.get_by_role(Alert, None))
                .to_contain_text("changed since you loaded it")
                .await?;
            expect(field.clone()).to_have_value("75").await?;
            expect(page.locator("#confirm-flag-dialog"))
                .to_be_hidden()
                .await?;
            assert_eq!(
                admin.get("/api/environments/development/flags").await?["checkout"]["percentage"],
                25
            );
        }
        page.get_by_role(Tab, named("Audits")).click(None).await?;
        page.get_by_role(Button, named("Discard changes"))
            .click(None)
            .await?;
        expect_page(page)
            .to_have_url(&format!("{}/environments/development/audits", server.url))
            .await?;
        page.get_by_role(Tab, named("Feature flags"))
            .click(None)
            .await?;
        expect(field.clone()).to_have_value("25").await?;
        field.fill("75", None).await?;
        page.get_by_role(Button, named("Save checkout"))
            .click(None)
            .await?;
        confirm_flag(page, "checkout").await?;
        expect(page.get_by_role(Status, None))
            .to_have_text("Saved")
            .await?;
        assert_eq!(
            admin.get("/api/environments/development/flags").await?["checkout"]["percentage"],
            75
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn concurrent_flag_confirmations_preserve_drafts_and_release_after_cancel() -> Result {
    let (server, admin) = fixture().await?;
    for key in ["checkout", "search"] {
        admin
            .flag(
                "development",
                key,
                json!({"mode":"percentage","percentage":50}),
            )
            .await?;
    }
    run("concurrent-flag-confirmations", async |ui| {
        let page = &ui.page;
        login(page, &server, "flags", "development").await?;
        let checkout = page.get_by_label("Percentage for checkout", true);
        let search = page.get_by_label("Percentage for search", true);
        checkout.fill("75", None).await?;
        search.fill("25", None).await?;
        let mut held = hold_route(page, "**/flags/*/impact").await?;
        page.get_by_role(Button, named("Save checkout"))
            .click(None)
            .await?;
        let impact = pending(&mut held).await?;
        page.get_by_role(Button, named("Save search"))
            .click(None)
            .await?;
        let message = page.locator(".flag-row[data-key=search] .item-error");
        expect(message.clone())
            .to_have_text("Finish the current flag confirmation before starting another.")
            .await?;
        expect(checkout.clone()).to_be_disabled().await?;
        expect(search.clone()).to_be_enabled().await?;
        search.fill("40", None).await?;
        assert!(held.try_recv().is_err());

        impact.continue_(None).await?;
        let dialog = page.get_by_role(Dialog, named("Update checkout?"));
        expect(dialog.clone()).to_be_visible().await?;
        // A programmatic activation checks that the reservation lasts through
        // the dialog, not only while its impact request is pending.
        page.locator(".flag-row[data-key=search] button[type=submit]")
            .evaluate::<(), ()>("button => button.click()", None)
            .await?;
        expect(search.clone()).to_be_enabled().await?;
        expect(dialog.clone()).to_be_visible().await?;
        assert!(held.try_recv().is_err());
        dialog
            .get_by_role(Button, named("Keep editing"))
            .click(None)
            .await?;
        expect(checkout.clone()).to_be_enabled().await?;
        expect(checkout.clone()).to_have_value("75").await?;
        expect(search.clone()).to_have_value("40").await?;
        assert!(
            !ui.requests
                .lock()
                .unwrap()
                .iter()
                .any(|(method, _)| method == "PUT")
        );

        page.unroute("**/flags/*/impact").await?;
        page.get_by_role(Button, named("Save search"))
            .click(None)
            .await?;
        confirm_flag(page, "search").await?;
        expect(
            page.locator(".flag-row[data-key=search]")
                .get_by_role(Status, None),
        )
        .to_have_text("Saved")
        .await?;
        expect(page.get_by_role(Button, named("Save search")))
            .to_be_disabled()
            .await?;
        expect(page.get_by_role(Button, named("Save checkout")))
            .to_be_enabled()
            .await?;
        expect(checkout).to_have_value("75").await?;
        let flags = admin.get("/api/environments/development/flags").await?;
        assert_eq!(flags["checkout"]["percentage"], 50);
        assert_eq!(flags["search"]["percentage"], 40);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn failed_impact_releases_confirmation_and_keeps_the_draft() -> Result {
    let (server, _) = fixture().await?;
    run("failed-flag-impact", async |ui| {
        let page = &ui.page;
        login(page, &server, "flags", "development").await?;
        create_flag(page, "checkout", "percentage", Some(50)).await?;
        let percentage = page.get_by_label("Percentage for checkout", true);
        percentage.fill("75", None).await?;
        fail_route(page, "**/flags/checkout/impact", 503, "Impact unavailable").await?;
        page.get_by_role(Button, named("Save checkout"))
            .click(None)
            .await?;
        expect(page.get_by_role(Alert, None))
            .to_have_text("Impact unavailable")
            .await?;
        expect(percentage.clone()).to_be_enabled().await?;
        expect(percentage.clone()).to_have_value("75").await?;
        expect(page.locator("#confirm-flag-dialog"))
            .to_be_hidden()
            .await?;

        page.unroute("**/flags/checkout/impact").await?;
        page.get_by_role(Button, named("Save checkout"))
            .click(None)
            .await?;
        confirm_flag(page, "checkout").await?;
        expect(page.get_by_role(Status, None))
            .to_have_text("Saved")
            .await?;
        expect(percentage).to_have_value("75").await?;
        expect(page.get_by_role(Button, named("Save checkout")))
            .to_be_disabled()
            .await?;
        Ok(())
    })
    .await
}
