// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

pub use partly::cache::PolicyCache;
use std::{
    ffi::{CStr, c_char},
    panic::catch_unwind,
    path::Path,
    ptr, slice,
};

/// # Safety
/// All strings must be valid NUL-terminated UTF-8. Free the returned handle once.
#[no_mangle]
pub unsafe extern "C" fn partly_cache_new(
    dir: *const c_char,
    origin: *const c_char,
    env: *const c_char,
    app: *const c_char,
    key: *const c_char,
) -> *mut PolicyCache {
    catch_unwind(|| {
        let [dir, origin, env, app, key] =
            [dir, origin, env, app, key].map(|s| CStr::from_ptr(s).to_str());
        Some(Box::into_raw(Box::new(
            PolicyCache::new(
                Path::new(dir.ok()?),
                origin.ok()?,
                env.ok()?,
                app.ok()?,
                key.ok()?,
            )
            .ok()?,
        )))
    })
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

/// # Safety
/// The handle must be live; strings must be NUL-terminated; body holds len readable bytes.
/// Free the returned JSON string with partly_string_free.
#[no_mangle]
pub unsafe extern "C" fn partly_cache_run(
    cache: *const PolicyCache,
    op: *const c_char,
    tag: *const c_char,
    body: *const u8,
    len: usize,
) -> *mut c_char {
    let result = catch_unwind(|| {
        let op = CStr::from_ptr(op).to_str().ok()?;
        let tag = CStr::from_ptr(tag).to_str().ok()?;
        let bytes = if len == 0 {
            &[]
        } else {
            slice::from_raw_parts(body, len)
        };
        Some(cache.as_ref()?.run_json(op, tag, bytes))
    });
    super::c_string(
        result
            .ok()
            .flatten()
            .unwrap_or_else(|| r#"{"error":"cache unavailable"}"#.into()),
    )
}

/// # Safety
/// Pass a handle returned by partly_cache_new once, after all operations have finished.
#[no_mangle]
pub unsafe extern "C" fn partly_cache_free(cache: *mut PolicyCache) {
    if !cache.is_null() {
        drop(Box::from_raw(cache));
    }
}
