// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

//! JSON boundary shared by the Go and Node.js bindings. Policies remain parsed in Rust.

use partly::evaluator::{Context, Decision, EvaluationError, Policy, validate_json_number_limits};
use serde::Deserialize;
use serde_json::json;
use std::{
    ffi::{CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

pub struct Snapshot(Policy);

impl Snapshot {
    pub fn new(bytes: &[u8]) -> Result<Self, String> {
        Policy::from_json(bytes).map(Self)
    }
    pub fn contains_flag(&self, key: &str) -> bool {
        self.0.flags.contains_key(key)
    }
    pub fn scope(&self) -> String {
        json!([self.0.project, self.0.environment, self.0.application_id]).to_string()
    }
    pub fn evaluate(&self, bytes: &[u8]) -> String {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            flag: String,
            context: Context,
            kind: Option<String>,
            expected_type: Option<String>,
            #[serde(default)]
            explain: bool,
        }
        let invalid = || {
            json!({"error": "invalid_context", "message": "Supply a flat context with supported numbers"}).to_string()
        };
        if validate_json_number_limits(bytes).is_err() {
            return invalid();
        }
        let Ok(request) = serde_json::from_slice::<Request>(bytes) else {
            return invalid();
        };
        let result = if request.explain {
            self.0
                .explain(&request.flag, &request.context)
                .map(|result| serde_json::to_value(result).unwrap())
        } else if let Some(kind) = request.kind {
            self.0
                .resolve(
                    &request.flag,
                    &request.context,
                    &kind,
                    request.expected_type.as_deref(),
                )
                .map(|result| serde_json::to_value(result).unwrap())
        } else {
            self.0
                .evaluate(&request.flag, &request.context)
                .map(|decision| {
                    json!({"decision": match decision {
                        Decision::Enabled => "enabled", Decision::Disabled => "disabled",
                    }})
                })
        };
        match result {
            Ok(value) => value,
            Err(error) => {
                let message = error.to_string();
                match error {
                    EvaluationError::ResultType { flag_key, expected_type, actual_type } => json!({
                        "error": "result_type", "message": message, "flag_key": flag_key,
                        "expected_type": expected_type, "actual_type": actual_type,
                    }),
                    EvaluationError::NamedType { flag_key, expected_type, actual_type } => json!({
                        "error": "named_type", "message": message, "flag_key": flag_key,
                        "expected_type": expected_type, "actual_type": actual_type,
                    }),
                    EvaluationError::FlagNotFound(flag) => json!({
                        "error": "flag_not_found", "message": message, "flag_key": flag,
                    }),
                    EvaluationError::InvalidContext { flag_key, k, .. } => json!({
                        "error": "invalid_context", "message": message, "flag_key": flag_key, "k": k,
                    }),
                    EvaluationError::ContextType { flag_key, k, op, expected_type, actual_type } => json!({
                        "error": "context_type", "message": message, "flag_key": flag_key, "k": k,
                        "op": op, "expected_type": expected_type, "actual_type": actual_type,
                    }),
                }
            }
        }.to_string()
    }
}

/// # Safety
/// `snapshot` must be live, and `data` must point to `len` readable bytes.
/// Returns 1 for a known UTF-8 flag key and 0 otherwise; allocates no returned memory.
#[no_mangle]
pub unsafe extern "C" fn partly_snapshot_has_flag(
    snapshot: *const Snapshot,
    data: *const u8,
    len: usize,
) -> std::ffi::c_int {
    std::str::from_utf8(slice::from_raw_parts(data, len))
        .is_ok_and(|key| (*snapshot).contains_flag(key))
        .into()
}

fn c_string(value: String) -> *mut c_char {
    // Serialized JSON never contains literal NULs.
    CString::new(value).unwrap().into_raw()
}

/// # Safety
/// `data` must point to `len` readable bytes, and `result` to a writable pointer.
/// The caller owns both returned allocations and must use the corresponding free functions.
#[no_mangle]
pub unsafe extern "C" fn partly_snapshot_new(
    data: *const u8,
    len: usize,
    result: *mut *mut c_char,
) -> *mut Snapshot {
    let parsed = catch_unwind(|| Snapshot::new(slice::from_raw_parts(data, len)));
    match parsed {
        Ok(Ok(snapshot)) => {
            *result = c_string(snapshot.scope());
            Box::into_raw(Box::new(snapshot))
        }
        other => {
            let message = match other {
                Ok(Err(message)) => message,
                _ => "Native validation failed".into(),
            };
            *result = c_string(json!({"error": "invalid_policy", "message": message}).to_string());
            ptr::null_mut()
        }
    }
}

/// # Safety
/// `snapshot` must be live, and `data` must point to `len` readable bytes.
/// The caller must free the returned string with `partly_string_free`.
#[no_mangle]
pub unsafe extern "C" fn partly_snapshot_evaluate(
    snapshot: *const Snapshot,
    data: *const u8,
    len: usize,
) -> *mut c_char {
    c_string(
        catch_unwind(AssertUnwindSafe(|| {
            (*snapshot).evaluate(slice::from_raw_parts(data, len))
        }))
        .unwrap_or_else(|_| {
            json!({"error":"invalid_context", "message":"Native evaluation failed"}).to_string()
        }),
    )
}

/// # Safety
/// Pass a pointer returned by `partly_snapshot_new`, exactly once, after all readers finish.
#[no_mangle]
pub unsafe extern "C" fn partly_snapshot_free(snapshot: *mut Snapshot) {
    drop(Box::from_raw(snapshot));
}

/// # Safety
/// Pass a string returned by this library, exactly once.
#[no_mangle]
pub unsafe extern "C" fn partly_string_free(value: *mut c_char) {
    drop(CString::from_raw(value));
}

#[cfg(test)]
mod tests;

mod cache;
pub use cache::PolicyCache;
