// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use crate::support::*;
use reqwest::Method;
use serde_json::json;

const DEV: &str = "/api/environments/development/config";
const PROD: &str = "/api/environments/production/config";

#[tokio::test]
async fn portable_config_round_trips_without_credentials_or_history() -> Result {
    let (server, admin) = fixture().await?;
    let definition = json!({"kind":"enum","values":["wide","compact"]});
    admin
        .post(
            "/api/environments/development/types",
            json!({"name":"Layout","definition":definition}),
            201,
        )
        .await?;
    let flag = json!({"mode":"typed","result_type":"Layout","selected":"wide","other":"compact","rollout":{"mode":"enabled"}});
    admin.flag("development", "layout", flag.clone()).await?;
    let source = admin.app("development", "Store", &["layout"]).await?;
    let document = admin.get(DEV).await?;
    assert_eq!(
        document,
        json!({"format_version":1,"types":{"Layout":definition},"flags":{"layout":flag},"applications":{"Store":["layout"]}})
    );
    let preview = admin
        .post(&format!("{PROD}/preview"), document.clone(), 200)
        .await?;
    assert_eq!(preview["changes"].as_array().unwrap().len(), 3);
    assert!(
        admin.get("/api/environments/production/audits").await?["audits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let body = json!({"config":document,"token":preview["token"],"confirmations":[]});
    admin.post(&format!("{PROD}/import"), body, 200).await?;
    assert_eq!(admin.get(PROD).await?, document);
    let audits = admin.get("/api/environments/production/audits").await?;
    assert_eq!(audits["audits"].as_array().unwrap().len(), 3);
    let apps = admin.get("/api/environments/production/apps").await?;
    let dest = &apps["applications"][0];
    assert_ne!(dest["id"], source["id"]);
    assert_eq!(dest["keys"], json!([]));
    let no_changes = admin
        .post(&format!("{PROD}/preview"), document.clone(), 200)
        .await?;
    assert_eq!(no_changes["changes"], json!([]));
    admin
        .post(
            &format!("{PROD}/import"),
            json!({"config":document,"token":no_changes["token"],"confirmations":[]}),
            200,
        )
        .await?;
    assert_eq!(
        admin.get("/api/environments/production/audits").await?,
        audits
    );
    let key = admin
        .post(
            &format!(
                "/api/environments/production/apps/{}/keys",
                text(&dest["id"])
            ),
            json!({"name":"Worker"}),
            200,
        )
        .await?;
    let scoped =
        json!({"secret":key["secret"],"environment":"production","application_id":dest["id"]});
    let policy = status(
        server
            .api(false)?
            .request(Method::GET, "/api/policy")
            .headers(policy_headers(&scoped))
            .send()
            .await?,
        200,
    )
    .await?;
    assert_eq!(policy["flags"]["layout"], flag);
    Ok(())
}

#[tokio::test]
async fn preview_rejects_invalid_references_shapes_numbers_and_type_reuse() -> Result {
    let (_server, admin) = fixture().await?;
    let empty = admin.get(DEV).await?;
    for (field, value, expected) in [
        ("format_version", json!(0), 400),
        ("keys", json!([]), 422),
        ("applications", json!({"Worker":["missing"]}), 400),
        (
            "flags",
            json!({"flag":{"mode":"enabled","secret":"hidden"}}),
            400,
        ),
    ] {
        let mut document = empty.clone();
        document[field] = value;
        admin
            .post(&format!("{DEV}/preview"), document, expected)
            .await?;
    }
    let raw = r#"{"format_version":1,"types":{},"applications":{},"flags":{"test":{"mode":"custom","action":"enable","groups":[[{"k":"id","op":"eq","v":18446744073709551616}]]}}}"#;
    status(
        admin
            .request(Method::POST, &format!("{DEV}/preview"))
            .header("Content-Type", "application/json")
            .body(raw)
            .send()
            .await?,
        422,
    )
    .await?;
    let duplicate_names = r#"{"format_version":1,"types":{},"flags":{"beta":{"mode":"enabled"},"beta":{"mode":"disabled"}},"applications":{}}"#;
    status(
        admin
            .request(Method::POST, &format!("{DEV}/preview"))
            .header("Content-Type", "application/json")
            .body(duplicate_names)
            .send()
            .await?,
        422,
    )
    .await?;
    let duplicate_mode = r#"{"format_version":1,"types":{},"flags":{"beta":{"mode":"enabled","mode":"disabled"}},"applications":{}}"#;
    status(
        admin
            .request(Method::POST, &format!("{DEV}/preview"))
            .header("Content-Type", "application/json")
            .body(duplicate_mode)
            .send()
            .await?,
        422,
    )
    .await?;
    let mut oversized = empty.clone();
    oversized["flags"]["large"] = json!({"mode":"custom","action":"enable","groups":[[{"k":"text","op":"matches","v":"x".repeat(16 * 1024)}]]});
    admin
        .post(&format!("{DEV}/preview"), oversized, 400)
        .await?;
    let mut batch = empty.clone();
    for i in 0..65 {
        batch["flags"][format!("f_{i}")] = json!({"mode":"custom","action":"enable","groups":[[{"k":"id","op":"regex","v":"^a$"}]]});
    }
    admin
        .post(&format!("{DEV}/preview"), batch.clone(), 400)
        .await?;
    for flag in batch["flags"].as_object_mut().unwrap().values_mut() {
        flag["groups"][0][0] = json!({"k":"id","op":"matches","v":"x".repeat(300)});
    }
    assert!(batch.to_string().len() > 16 * 1024);
    let preview = admin.post(&format!("{DEV}/preview"), batch, 200).await?;
    assert_eq!(preview["changes"].as_array().unwrap().len(), 65);
    let first = json!({"name":"Layout","definition":{"kind":"enum","values":["wide"]}});
    admin
        .post("/api/environments/development/types", first, 201)
        .await?;
    let mut document = empty.clone();
    document["types"]["Layout"] = json!({"kind":"enum","values":["compact"]});
    admin
        .post(&format!("{DEV}/preview"), document.clone(), 409)
        .await?;
    admin
        .delete("/api/environments/development/types/Layout", 204)
        .await?;
    admin.post(&format!("{DEV}/preview"), document, 409).await?;
    assert_eq!(admin.get(DEV).await?, empty);
    Ok(())
}

#[tokio::test]
async fn reviewed_merge_keeps_ids_keys_and_omitted_items_and_refuses_stale_changes() -> Result {
    let (server, admin) = fixture().await?;
    admin
        .flag("development", "checkout", json!({"mode":"enabled"}))
        .await?;
    admin
        .flag("development", "other", json!({"mode":"enabled"}))
        .await?;
    let store = admin
        .app("development", "Store", &["checkout", "other"])
        .await?;
    let original_key = app_key(&store, "development");
    let original_response = server
        .api(false)?
        .request(Method::GET, "/api/policy")
        .headers(policy_headers(&original_key))
        .send()
        .await?;
    let etag = original_response.headers()["etag"].clone();
    let target = json!({"format_version":1,"types":{},"flags":{"checkout":{"mode":"disabled"}},"applications":{"Store":["checkout"],"New":["checkout"]}});
    let p = format!("{DEV}/preview");
    let apply = format!("{DEV}/import");
    let old = admin.post(&p, target.clone(), 200).await?;
    let mut wrong_document = target.clone();
    wrong_document["applications"]["New"] = json!([]);
    admin.post(&apply,json!({"config":wrong_document,"token":old["token"],"confirmations":["development/checkout"]}),409).await?;
    admin.app("development", "Other app", &["checkout"]).await?;
    let before = admin.get(DEV).await?;
    admin
        .post(
            &apply,
            json!({"config":target,"token":old["token"],"confirmations":["development/checkout"]}),
            409,
        )
        .await?;
    let preview = admin.post(&p, target.clone(), 200).await?;
    let flag = &preview["changes"][0];
    assert_eq!(flag["kind"], "flag");
    assert_eq!(flag["action"], "update");
    assert_eq!(flag["applications"], json!(["New", "Other app", "Store"]));
    assert_eq!(flag["before"], json!({"mode":"enabled"}));
    assert_eq!(flag["after"], json!({"mode":"disabled"}));
    let changed_app = preview["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Store")
        .unwrap();
    assert_eq!(changed_app["before"], json!(["checkout", "other"]));
    assert_eq!(changed_app["after"], json!(["checkout"]));
    for confirmations in [
        json!([]),
        json!(["development/CHECKOUT"]),
        json!(["development/checkout", "development/checkout"]),
    ] {
        admin
            .post(
                &apply,
                json!({"config":target,"token":preview["token"],"confirmations":confirmations}),
                400,
            )
            .await?;
    }
    assert_eq!(admin.get(DEV).await?, before);
    admin.post(&apply,json!({"config":target,"token":preview["token"],"confirmations":["development/checkout"]}),200).await?;
    let exported = admin.get(DEV).await?;
    assert_eq!(exported["flags"]["other"], json!({"mode":"enabled"}));
    assert_eq!(exported["applications"]["Other app"], json!(["checkout"]));
    assert_eq!(exported["applications"]["Store"], json!(["checkout"]));
    let policy = status(
        server
            .api(false)?
            .request(Method::GET, "/api/policy")
            .headers(policy_headers(&original_key))
            .header("If-None-Match", etag)
            .send()
            .await?,
        200,
    )
    .await?;
    assert_eq!(policy["flags"], json!({"checkout":{"mode":"disabled"}}));
    let apps = admin.get("/api/environments/development/apps").await?;
    let after = apps["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "Store")
        .unwrap();
    assert_eq!(after["id"], store["id"]);
    assert_eq!(after["keys"][0]["id"], original_key["id"]);
    let audits = admin.get("/api/environments/development/audits").await?;
    let entries = audits["audits"].as_array().unwrap();
    let flag_audit = entries
        .iter()
        .find(|e| e["item_name"] == "checkout" && e["action"] == "updated")
        .unwrap();
    let assigned: Vec<_> = flag_audit["details"]["applications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|app| text(&app["name"]))
        .collect();
    assert_eq!(assigned, ["Other app", "Store"]);
    let new_app_audit = entries.iter().find(|e| e["item_name"] == "New").unwrap();
    assert_eq!(
        new_app_audit["details"]["after"]["flags"],
        json!(["checkout"])
    );
    Ok(())
}
