// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

mod app_policy;
mod applications;
mod audits;
pub(crate) mod config;
mod database;
mod flags;
mod keys;
mod models;
#[cfg(test)]
mod tests;
mod types;
mod usage;
mod users;

pub(crate) use app_policy::{PolicyReads, key_digest};
pub(crate) use models::{
    AppReference, Application, AuditEntry, FlagUsage, Role, SdkKey, UsageInput, User, UserInput,
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::Connection;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fs::File,
    path::PathBuf,
    time::Instant,
};

pub(crate) const MAX_FLAG_WRITE_BYTES: usize = 16 * 1024;

pub struct Store {
    path: PathBuf,
    connection: Option<Connection>,
    sessions: HashMap<String, (i64, Instant)>,
    lock: Option<File>,
    pub(crate) policy_reads: PolicyReads,
    policies: RefCell<BTreeMap<String, partly::evaluator::Policy>>,
}

pub fn secret() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
