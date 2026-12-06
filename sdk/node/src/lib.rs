// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use partly_ffi::Snapshot;
use std::{path::Path, sync::Arc};

#[napi]
pub struct NativeSnapshot(Snapshot);

#[napi]
impl NativeSnapshot {
    #[napi]
    pub fn contains_flag(&self, key: String) -> bool {
        self.0.contains_flag(&key)
    }

    #[napi(getter)]
    pub fn scope(&self) -> String {
        self.0.scope()
    }

    #[napi]
    pub fn evaluate(&self, request: String) -> String {
        self.0.evaluate(request.as_bytes())
    }
}

pub struct Parse(Vec<u8>);

impl Task for Parse {
    type Output = Snapshot;
    type JsValue = NativeSnapshot;

    fn compute(&mut self) -> Result<Self::Output> {
        Snapshot::new(&self.0).map_err(Error::from_reason)
    }
    fn resolve(&mut self, _: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(NativeSnapshot(output))
    }
}

// Policy parsing and regex compilation run on libuv's worker pool.
#[napi]
pub fn parse_policy(body: Buffer) -> AsyncTask<Parse> {
    AsyncTask::new(Parse(body.to_vec()))
}

#[napi]
pub struct PolicyCache(Arc<partly_ffi::PolicyCache>);

#[napi]
impl PolicyCache {
    #[napi(constructor)]
    pub fn new(
        directory: String,
        origin: String,
        environment: String,
        application: String,
        key: String,
    ) -> Result<Self> {
        partly_ffi::PolicyCache::new(
            Path::new(&directory),
            &origin,
            &environment,
            &application,
            &key,
        )
        .map(Arc::new)
        .map(Self)
        .map_err(Error::from_reason)
    }

    #[napi]
    pub fn run(&self, op: String, etag: String, body: Buffer) -> AsyncTask<CacheOperation> {
        AsyncTask::new(CacheOperation {
            cache: self.0.clone(),
            op,
            etag,
            body: body.to_vec(),
        })
    }
}

pub struct CacheOperation {
    cache: Arc<partly_ffi::PolicyCache>,
    op: String,
    etag: String,
    body: Vec<u8>,
}

impl Task for CacheOperation {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        Ok(self.cache.run_json(&self.op, &self.etag, &self.body))
    }

    fn resolve(&mut self, _: Env, output: String) -> Result<String> {
        Ok(output)
    }
}
