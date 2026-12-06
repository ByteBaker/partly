// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use super::*;
use serde_json::Value;

fn policy(flag: Value) -> String {
    json!({"schema_version":2,"project":"default","environment":"development","application_id":"demo",
        "revision":1,"flags":{"checkout": flag}}).to_string()
}

fn run(policy: &str, key: &str, context: &str) -> Value {
    serde_json::from_str(&simulate(policy, key, context)).unwrap()
}

#[test]
fn percentage_and_typed_result_use_the_shared_evaluator() {
    let flag = json!({"mode":"typed","result_type":"string","selected":"new","other":"old",
        "rollout":{"mode":"percentage","percentage":50}});
    let trace = run(&policy(flag), "checkout", r#"{"id":"user-42"}"#);
    assert_eq!(trace["result"]["value"], "old");
    assert_eq!(
        trace["rollout"],
        json!({"mode":"percentage","bucket":9426,"threshold":5000})
    );
}

#[test]
fn integer_conditions_remain_exact_across_the_json_boundary() {
    let config = policy(json!({"mode":"custom","action":"enable","groups":[[{
        "k":"account","op":"eq","v":9007199254740993_u64}]]}));
    let trace = run(&config, "checkout", r#"{"account":9007199254740993}"#);
    assert_eq!(trace["result"]["value"], true);
    assert_eq!(
        trace["rollout"]["groups"][0]["conditions"][0]["expected"],
        "9007199254740993"
    );
    assert_eq!(
        run(&config, "checkout", r#"{"account":9007199254740992}"#)["result"]["value"],
        false
    );
    let error = run(&config, "checkout", r#"{"account":"private-text"}"#);
    assert!(error["error"].as_str().unwrap().contains("number"));
    assert!(!error.to_string().contains("private-text"));
}

#[test]
fn malformed_and_oversized_inputs_return_safe_errors() {
    let config = policy(json!({"mode":"enabled"}));
    for (policy, key, context) in [
        ("private-text", "checkout", "{}"),
        (&config, "checkout", r#""private-text""#),
        (
            &config,
            "checkout",
            r#"{"private-text":18446744073709551616}"#,
        ),
        (&config, &"x".repeat(65), "{}"),
        (&"x".repeat(65537), "checkout", "{}"),
        (&config, "checkout", &"x".repeat(16385)),
    ] {
        let response = run(policy, key, context);
        assert!(response["error"].is_string());
        assert!(!response.to_string().contains("private-text"));
    }
}
