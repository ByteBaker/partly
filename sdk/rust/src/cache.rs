// Copyright 2026 ByteBaker
// SPDX-License-Identifier: Apache-2.0

//! Optional, private on-disk policy storage shared by the backend SDKs.
//! Call file operations on a worker thread. The local cache directory is trusted.

use crate::evaluator::MAX_POLICY_BYTES;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const UNAVAILABLE: &str = "cache unavailable";
const INVALID: &str = "invalid cache";
pub const REVOKED: &str = "key_revoked";

#[derive(Serialize)]
pub struct Cached {
    pub etag: String,
    pub body: String,
    pub confirmed_at: u64,
}

struct State {
    lock: Option<File>,
    etag: Option<String>,
    closed: bool,
}

pub struct PolicyCache {
    path: PathBuf,
    state: Mutex<State>,
}

impl PolicyCache {
    pub fn new(
        dir: &Path,
        origin: &str,
        environment: &str,
        app: &str,
        key: &str,
    ) -> Result<Self, &'static str> {
        let url = url::Url::parse(origin).map_err(|_| "invalid cache origin")?;
        if !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("invalid cache origin");
        }
        let origin = url.origin().ascii_serialization();
        let mut digest = Sha256::new();
        for part in ["partly-cache-v1", origin.as_str(), environment, app, key] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
        Ok(Self {
            path: dir.join(format!("{:x}", digest.finalize())),
            state: Mutex::new(State {
                lock: None,
                etag: None,
                closed: false,
            }),
        })
    }

    /// The language bindings use this internal JSON result to report safe diagnostics.
    pub fn run_json(&self, op: &str, etag: &str, bytes: &[u8]) -> String {
        match self.run(op, etag, bytes) {
            Ok(Some(cached)) => serde_json::json!(cached),
            Ok(None) => serde_json::json!({}),
            Err(error) => serde_json::json!({"error": error}),
        }
        .to_string()
    }

    pub fn run(&self, op: &str, etag: &str, bytes: &[u8]) -> Result<Option<Cached>, &'static str> {
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if op == "close" {
            state.closed = true;
            state.lock.take();
            return Ok(None);
        }
        let dir = self.path.parent().ok_or(UNAVAILABLE)?;
        if state.closed && op != "revoke" {
            return Err(UNAVAILABLE);
        }
        private_directory(dir)?;
        let marker = self.path.with_extension("revoked");
        if op == "revoke" {
            // A process that could not acquire the writer lock must still record revocation.
            match new_file(&marker) {
                Ok(file) => file.sync_all().map_err(|_| UNAVAILABLE)?,
                Err(err) if err.kind() == ErrorKind::AlreadyExists => (),
                Err(_) => return Err(UNAVAILABLE),
            }
            File::open(dir)
                .and_then(|file| file.sync_all())
                .map_err(|_| UNAVAILABLE)?;
            match fs::remove_file(&self.path) {
                Ok(()) => (),
                Err(err) if err.kind() == ErrorKind::NotFound => (),
                Err(_) => return Err(UNAVAILABLE),
            }
            return Ok(None);
        }
        check_marker(&marker)?;
        if state.lock.is_none() {
            let path = self.path.with_extension("lock");
            let lock = match new_file(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => open_private(&path)?,
                Err(_) => return Err(UNAVAILABLE),
            };
            lock.try_lock().map_err(|_| UNAVAILABLE)?;
            state.lock = Some(lock);
        }
        match op {
            "check" => (),
            "load" => {
                let cached = self.load()?;
                check_marker(&marker)?;
                state.etag = cached.as_ref().map(|cached| cached.etag.clone());
                return Ok(cached);
            }
            "save" => {
                self.save(etag, bytes)?;
                // Revocation from another process can race the atomic rename.
                if let Err(error) = check_marker(&marker) {
                    if error == REVOKED {
                        let _ = fs::remove_file(&self.path);
                    }
                    return Err(error);
                }
                state.etag = Some(etag.to_owned());
            }
            "confirm" if state.etag.as_deref() == Some(etag) => {
                let file = open_private(&self.path)?;
                file.set_modified(SystemTime::now())
                    .and_then(|()| file.sync_all())
                    .map_err(|_| UNAVAILABLE)?;
            }
            _ => return Err(UNAVAILABLE),
        }
        Ok(None)
    }

    fn checksum(&self, etag: &str, body: &[u8]) -> String {
        let mut digest = Sha256::new();
        digest.update(self.path.file_name().unwrap().as_encoded_bytes());
        digest.update(etag.as_bytes());
        digest.update(b"\n");
        digest.update(body);
        format!("{:x}", digest.finalize())
    }

    fn load(&self) -> Result<Option<Cached>, &'static str> {
        match fs::symlink_metadata(&self.path) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(UNAVAILABLE),
            Ok(_) => (),
        }
        let file = open_private(&self.path)?;
        let time = file
            .metadata()
            .and_then(|metadata| metadata.modified())
            .map_err(|_| UNAVAILABLE)?;
        if time > SystemTime::now() {
            return Err(INVALID);
        }
        let mut bytes = Vec::new();
        let limit = MAX_POLICY_BYTES + 8192 + 66;
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| UNAVAILABLE)?;
        let mut parts = bytes.splitn(3, |&byte| byte == b'\n');
        let sum = parts.next().unwrap();
        let tag = std::str::from_utf8(parts.next().ok_or(INVALID)?).map_err(|_| INVALID)?;
        let body = parts.next().ok_or(INVALID)?;
        if bytes.len() > limit
            || body.len() > MAX_POLICY_BYTES
            || !valid_tag(tag)
            || self.checksum(tag, body).as_bytes() != sum
        {
            return Err(INVALID);
        }
        Ok(Some(Cached {
            etag: tag.to_owned(),
            body: std::str::from_utf8(body).map_err(|_| INVALID)?.to_owned(),
            confirmed_at: time
                .duration_since(UNIX_EPOCH)
                .map_err(|_| INVALID)?
                .as_secs(),
        }))
    }

    fn save(&self, tag: &str, body: &[u8]) -> Result<(), &'static str> {
        if !valid_tag(tag) || body.len() > MAX_POLICY_BYTES {
            return Err(INVALID);
        }
        let temp = self.path.with_extension("tmp");
        // Only the writer uses this name. Recover a temp file left by a crashed process.
        match fs::remove_file(&temp) {
            Ok(()) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err(UNAVAILABLE),
        }
        let mut file = new_file(&temp).map_err(|_| UNAVAILABLE)?;
        writeln!(file, "{}\n{}", self.checksum(tag, body), tag)
            .and_then(|()| file.write_all(body))
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, &self.path))
            .and_then(|()| File::open(self.path.parent().unwrap())?.sync_all())
            .map_err(|_| UNAVAILABLE)
    }
}

fn check_marker(path: &Path) -> Result<(), &'static str> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(REVOKED),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(UNAVAILABLE),
    }
}

fn valid_tag(tag: &str) -> bool {
    (3..=8192).contains(&tag.len())
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag.as_bytes()[1..tag.len() - 1]
            .iter()
            .all(|b| (33..=126).contains(b) && *b != b'"')
}

#[cfg(unix)]
fn private_directory(path: &Path) -> Result<(), &'static str> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(|_| UNAVAILABLE)?;
    let info = fs::symlink_metadata(path).map_err(|_| UNAVAILABLE)?;
    if !info.is_dir() || !is_private(&info) {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

#[cfg(unix)]
fn is_private(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // geteuid has no arguments, memory requirements or failure case.
    metadata.uid() == unsafe { libc::geteuid() } && metadata.permissions().mode() & 0o077 == 0
}

#[cfg(not(unix))]
fn private_directory(_: &Path) -> Result<(), &'static str> {
    Err(UNAVAILABLE)
}

fn new_file(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.read(true).write(true).create_new(true).open(path)
}

fn open_private(path: &Path) -> Result<File, &'static str> {
    let metadata = fs::symlink_metadata(path).map_err(|_| UNAVAILABLE)?;
    if !metadata.is_file() {
        return Err(INVALID);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 || !is_private(&metadata) {
            return Err(INVALID);
        }
    }
    File::open(path).map_err(|_| UNAVAILABLE)
}

#[cfg(all(test, unix))]
mod tests;
