// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use partly::evaluator::{Context, Explanation, Policy, valid_key, validate_json_number_limits};
use serde_json::json;
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
pub fn simulate(policy_json: &str, key: &str, context_json: &str) -> String {
    match explain(policy_json, key, context_json) {
        Ok(explanation) => json!(explanation).to_string(),
        Err(error) => json!({ "error": error }).to_string(),
    }
}

fn explain(policy_json: &str, key: &str, context_json: &str) -> Result<Explanation, String> {
    if policy_json.len() > 64 * 1024 || context_json.len() > 16 * 1024 {
        return Err("Policy exceeds 64 KiB or context exceeds 16 KiB.".into());
    }
    if !valid_key(key) {
        return Err("Use a valid flag key of 1–64 ASCII characters.".into());
    }
    let policy = Policy::from_json(policy_json.as_bytes()).map_err(
        |_| "Invalid policy. Check the policy format, flag definitions and rule limits.",
    )?;
    let invalid_context = "Invalid context. Enter a JSON object with supported numbers.";
    validate_json_number_limits(context_json.as_bytes()).map_err(|_| invalid_context)?;
    let context: Context = serde_json::from_str(context_json).map_err(|_| invalid_context)?;
    policy
        .explain(key, &context)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
