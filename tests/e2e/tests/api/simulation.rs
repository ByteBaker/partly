// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::support::*;
use reqwest::Method;
use serde_json::json;

const SIMULATE: &str = "/api/environments/development/simulate";

#[tokio::test]
async fn simulation_explains_saved_and_draft_values_without_writes_or_context_leaks() -> Result {
    let (server, admin) = fixture().await?;
    admin
        .flag(
            "development",
            "saved",
            json!({"mode":"custom","action":"enable",
        "groups":[[{"k":"number","op":"eq","v":u64::MAX}]]}),
        )
        .await?;
    admin
        .post(
            "/api/environments/development/types",
            json!({"name":"Layout",
        "definition":{"kind":"enum","values":["compact","wide"]}}),
            201,
        )
        .await?;
    admin
        .user("viewer", json!({"development":"viewer"}), false)
        .await?;
    let viewer = server.login("viewer", PASSWORD).await?;
    let before = admin.get("/api/environments/development/audits").await?;
    let flags = admin.get("/api/environments/development/flags").await?;
    let revision: i64 = server.database()?.query_row(
        "SELECT revision FROM environments WHERE name='development'",
        [],
        |row| row.get(0),
    )?;
    let logs = server.log();
    let result = viewer
        .post(
            SIMULATE,
            json!({"key":"saved",
        "context":{"number":u64::MAX,"email":"private-context-sentinel"}}),
            200,
        )
        .await?;
    assert_eq!(result["result"]["value"], true);
    assert_eq!(
        result["rollout"]["groups"][0]["conditions"][0]["expected"],
        u64::MAX.to_string()
    );
    assert!(!result.to_string().contains("private-context-sentinel"));
    let draft = json!({"key":"saved", "flag":{"mode":"typed","result_type":"Layout",
        "selected":"wide","other":"compact","rollout":{"mode":"percentage","percentage":100}},
        "context":{"id":"private-context-sentinel"}});
    let result = viewer.post(SIMULATE, draft, 200).await?;
    assert_eq!(result["result"]["value"], "wide");
    assert_eq!(result["result"]["named_type"], "Layout");
    assert_eq!(result["rollout"]["threshold"], 10000);
    assert!(!result.to_string().contains("private-context-sentinel"));
    for (context, expected) in [
        (json!({}), 400),
        (json!({"number":"private-context-sentinel"}), 400),
        (json!("private-context-sentinel"), 422),
        (
            json!({"number":u64::MAX,"other":{"secret":"private-context-sentinel"}}),
            400,
        ),
    ] {
        let error = viewer
            .post(SIMULATE, json!({"key":"saved","context":context}), expected)
            .await?;
        assert!(
            !error.to_string().contains("private-context-sentinel"),
            "{error}"
        );
    }
    assert_eq!(
        server.log(),
        logs,
        "Read-only simulation stays quiet at info"
    );
    assert_eq!(
        admin.get("/api/environments/development/audits").await?,
        before
    );
    assert_eq!(
        admin.get("/api/environments/development/flags").await?,
        flags
    );
    assert_eq!(
        server.database()?.query_row(
            "SELECT revision FROM environments WHERE name='development'",
            [],
            |row| row.get::<_, i64>(0)
        )?,
        revision
    );
    assert_eq!(
        server
            .database()?
            .query_row("SELECT count(*) FROM flag_usage", [], |row| row
                .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn simulation_enforces_scope_validation_and_body_limits() -> Result {
    let (server, admin) = fixture().await?;
    let draft = json!({"key":"draft","flag":{"mode":"enabled"},"context":{}});
    let anonymous = server.api(true)?;
    anonymous.post(SIMULATE, draft.clone(), 401).await?;
    admin
        .user("viewer", json!({"development":"viewer"}), false)
        .await?;
    let viewer = server.login("viewer", PASSWORD).await?;
    viewer
        .post("/api/environments/production/simulate", draft.clone(), 403)
        .await?;
    for invalid in [
        json!({"key":"missing","context":{}}),
        json!({"key":"INVALID","flag":{"mode":"enabled"},"context":{}}),
        json!({"key":"draft","flag":{"mode":"typed","result_type":"Missing",
            "selected":"a","other":"b","rollout":{"mode":"enabled"}},"context":{}}),
    ] {
        viewer.post(SIMULATE, invalid, 400).await?;
    }
    let body = format!("{draft}{}", " ".repeat(20 * 1024));
    status(
        viewer
            .request(Method::POST, SIMULATE)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await?,
        200,
    )
    .await?;
    status(
        viewer
            .request(Method::POST, SIMULATE)
            .header("Content-Type", "application/json")
            .body(" ".repeat(32 * 1024 + 1))
            .send()
            .await?,
        413,
    )
    .await?;
    status(
        viewer
            .request(Method::POST, SIMULATE)
            .header("Content-Type", "text/plain")
            .body(draft.to_string())
            .send()
            .await?,
        415,
    )
    .await?;
    Ok(())
}
