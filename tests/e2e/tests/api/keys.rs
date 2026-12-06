// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::support::*;
use reqwest::Method;
use serde_json::json;
use sha2::{Digest, Sha256};

#[tokio::test]
async fn authentication_scopes_and_conditional_policy() -> Result {
    let (server, admin) = fixture().await?;
    let dev = admin.key("development").await?;
    let prod = admin.key("production").await?;
    admin
        .flag(
            "development",
            "new_checkout",
            json!({"mode":"percentage","percentage":30}),
        )
        .await?;
    admin
        .flag("production", "new_checkout", json!({"mode":"disabled"}))
        .await?;
    let sdk = server.api(false)?;
    for path in [
        "/api/environments",
        "/api/environments/development/apps",
        "/api/policy",
    ] {
        assert_eq!(sdk.request(Method::GET, path).send().await?.status(), 401);
    }
    assert_eq!(
        sdk.request(Method::PUT, &format!("/api/keys/{}", text(&dev["id"])))
            .header("X-Partly-Request", "dashboard")
            .json(&json!({"name":"Unauthorized"}))
            .send()
            .await?
            .status(),
        401
    );
    assert_eq!(
        sdk.request(Method::POST, "/api/setup")
            .json(&json!({}))
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        sdk.request(Method::GET, "/api/status")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        sdk.request(Method::GET, "/api/status")
            .header("Host", "rebind.example")
            .send()
            .await?
            .status(),
        421
    );
    assert_eq!(
        admin
            .request(Method::POST, "/api/environments/development/apps")
            .header("Origin", "http://evil.example")
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        admin
            .request(Method::GET, "/api/policy")
            .send()
            .await?
            .status(),
        401
    );
    assert_eq!(
        sdk.request(Method::GET, "/api/environments")
            .headers(policy_headers(&dev))
            .send()
            .await?
            .status(),
        401
    );
    let first = sdk
        .request(Method::GET, "/api/policy")
        .headers(policy_headers(&dev))
        .send()
        .await?;
    let etag = first.headers()["etag"].clone();
    assert_eq!(first.status(), 200);
    let body = first.bytes().await?;
    assert_eq!(etag.to_str()?, format!("\"{:x}\"", Sha256::digest(&body)));
    let body: serde_json::Value = serde_json::from_slice(&body)?;
    assert_eq!(body["environment"], "development");
    assert_eq!(body["flags"]["new_checkout"]["percentage"], 30);
    for step in 0..3 {
        if step == 1 {
            admin
                .flag(
                    "development",
                    "new_checkout",
                    json!({"mode":"percentage","percentage":30}),
                )
                .await?;
        }
        if step == 2 {
            admin
                .flag(
                    "production",
                    "new_checkout",
                    json!({"mode":"percentage","percentage":60}),
                )
                .await?;
        }
        let response = sdk
            .request(Method::GET, "/api/policy")
            .headers(policy_headers(&dev))
            .header(
                "If-None-Match",
                match step {
                    0 => format!("\"older\", W/{}", etag.to_str()?),
                    1 => "*".to_owned(),
                    _ => etag.to_str()?.to_owned(),
                },
            )
            .send()
            .await?;
        assert_eq!(response.status(), 304);
        assert!(response.bytes().await?.is_empty());
    }
    admin
        .flag(
            "development",
            "new_checkout",
            json!({"mode":"percentage","percentage":60}),
        )
        .await?;
    let updated = sdk
        .request(Method::GET, "/api/policy")
        .headers(policy_headers(&dev))
        .header("If-None-Match", &etag)
        .send()
        .await?;
    assert_eq!(updated.status(), 200);
    assert_ne!(updated.headers()["etag"], etag);
    assert_eq!(
        status(
            sdk.request(Method::GET, "/api/policy")
                .headers(policy_headers(&prod))
                .send()
                .await?,
            200
        )
        .await?["environment"],
        "production"
    );
    let current_etag = updated.headers()["etag"].clone();
    let rotating = admin.key("development").await?;
    let mut wrong_scope = policy_headers(&dev);
    wrong_scope.insert(
        "X-Partly-Application",
        text(&prod["application_id"]).parse()?,
    );
    status(
        sdk.request(Method::GET, "/api/policy")
            .headers(wrong_scope)
            .header("If-None-Match", "*")
            .send()
            .await?,
        401,
    )
    .await?;
    admin
        .delete(&format!("/api/keys/{}", text(&dev["id"])), 204)
        .await?;
    let revoked = sdk
        .request(Method::GET, "/api/policy")
        .headers(policy_headers(&dev))
        .header("If-None-Match", &current_etag)
        .send()
        .await?;
    assert_eq!(revoked.headers()["x-partly-error"], "key_revoked");
    status(revoked, 401).await?;
    let live = sdk
        .request(Method::GET, "/api/policy")
        .headers(policy_headers(&rotating))
        .header("If-None-Match", &current_etag)
        .send()
        .await?;
    assert_eq!(live.status(), 304);
    assert!(live.bytes().await?.is_empty());
    admin
        .put(
            "/api/environments/development/flags/INVALID",
            json!({"mode":"percentage","percentage":10}),
            400,
        )
        .await?;
    admin
        .put(
            "/api/environments/development/flags/valid",
            json!({"mode":"percentage","percentage":101}),
            400,
        )
        .await?;
    admin
        .put(
            "/api/environments/development/flags/valid",
            json!({"mode":"percentage","percentage":"10"}),
            422,
        )
        .await?;
    assert_eq!(
        admin
            .request(Method::GET, "/api/environments/unknown/flags")
            .send()
            .await?
            .status(),
        404
    );
    admin
        .delete("/api/environments/development/flags/new_checkout", 204)
        .await?;
    assert_eq!(
        admin.get("/api/environments/development/flags").await?,
        json!({})
    );
    Ok(())
}

#[tokio::test]
async fn issued_key_survives_restart_without_disclosing_its_secret() -> Result {
    let (mut server, admin) = fixture().await?;
    let key = admin.key("development").await?;
    let token = text(&key["secret"]);
    assert!(
        token.starts_with("pk_")
            && token.len() == 67
            && token[3..].bytes().all(|b| b.is_ascii_hexdigit())
    );
    let hash: String = server.database()?.query_row(
        "SELECT key_hash FROM sdk_keys WHERE id = ?1",
        [text(&key["id"])],
        |row| row.get(0),
    )?;
    assert_eq!(hash, format!("{:x}", Sha256::digest(token.as_bytes())));
    server.stop().await?;
    assert!(
        !std::fs::read(&server.db)?
            .windows(token.len())
            .any(|s| s == token.as_bytes())
    );
    server.start().await?;
    let admin = server.login("admin", PASSWORD).await?;
    let apps = admin.get("/api/environments/development/apps").await?;
    assert!(apps["applications"][0]["keys"][0]["secret"].is_null());
    let sdk = server.api(false)?;
    for (bearer, expected) in [(token, 200), (hash.as_str(), 401)] {
        let mut check = key.clone();
        check["secret"] = bearer.into();
        status(
            sdk.request(Method::GET, "/api/policy")
                .headers(policy_headers(&check))
                .send()
                .await?,
            expected,
        )
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn key_names_validation_and_environment_isolation() -> Result {
    let (_server, admin) = fixture().await?;
    let key = admin.key("development").await?;
    let path = format!("/api/keys/{}", text(&key["id"]));
    let create = format!(
        "/api/environments/development/apps/{}/keys",
        text(&key["application_id"])
    );
    admin
        .put(&path, json!({"name":"  Checkout service  "}), 204)
        .await?;
    for name in [
        "".to_string(),
        "   ".into(),
        "x".repeat(65),
        "two\nlines".into(),
        "null\0character".into(),
    ] {
        admin.post(&create, json!({"name":name}), 400).await?;
        admin.put(&path, json!({"name":name}), 400).await?;
    }
    admin.post(&create, json!({}), 422).await?;
    admin
        .post(
            &create,
            json!({"name":"Wrong scope","environment":"production"}),
            422,
        )
        .await?;
    admin
        .put(
            &path,
            json!({"name":"Wrong scope","environment":"production"}),
            422,
        )
        .await?;
    admin
        .put("/api/keys/missing", json!({"name":"Checkout"}), 404)
        .await?;
    assert_eq!(
        admin.get("/api/environments/production/apps").await?["applications"],
        json!([])
    );
    let saved = admin.get("/api/environments/development/apps").await?["applications"][0]["keys"]
        [0]
    .clone();
    assert_eq!(saved["name"], "Checkout service");
    assert!(saved["secret"].is_null());
    admin
        .put(&path, json!({"name":"Checkout worker"}), 204)
        .await?;
    let saved = admin.get("/api/environments/development/apps").await?["applications"][0]["keys"]
        [0]
    .clone();
    assert_eq!(saved["name"], "Checkout worker");
    assert!(saved["secret"].is_null());
    Ok(())
}
