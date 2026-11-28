//! Reading and decrypting Home Assistant backups.
//!
//! A backup is a plain outer tar with `backup.json` and one inner archive per part
//! (`homeassistant.tar.gz`, add-ons, folders). Inner archives may be encrypted with
//! SecureTar (see [`securetar`]). Everything is streamed: memory use does not depend on
//! the backup size.

pub mod backup;
pub mod extract;
pub mod keys;
pub mod pipe;
pub mod securetar;

use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde::Serialize;

pub use backup::{
    DecryptOptions, Inspection, KeyCheck, KeyStatus, Layout, Meta, Outcome, check_key, decrypt, default_output_dir,
    output_dir_in,
    inspect,
};
pub use securetar::Encryption;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("file not found")]
    NotFound,
    #[error("this file is not a Home Assistant backup")]
    NotBackup,
    #[error("the backup is encrypted, an encryption key is required")]
    KeyRequired,
    #[error("the encryption key does not match this backup")]
    WrongKey,
    #[error("unsupported SecureTar version {0}")]
    Unsupported(u8),
    #[error("the backup is damaged: {0}")]
    Corrupted(String),
    #[error("cancelled")]
    Cancelled,
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
    #[error("{0}")]
    Internal(String),
    /// The job failed and its output folder could not be removed (e.g. a share that allows
    /// creating files but not deleting them).
    #[error("{error} (partially written files remain in {})", path.display())]
    LeftOver { error: Box<Error>, path: PathBuf },
}

impl Error {
    /// Stable identifier for the UI.
    pub fn code(&self) -> &'static str {
        match self {
            Error::NotFound => "not_found",
            Error::NotBackup => "not_backup",
            Error::KeyRequired => "key_required",
            Error::WrongKey => "wrong_key",
            Error::Unsupported(_) => "unsupported",
            Error::Corrupted(_) => "corrupted",
            Error::Cancelled => "cancelled",
            Error::Read { .. } => "read",
            Error::Write { .. } => "write",
            Error::Internal(_) => "internal",
            Error::LeftOver { error, .. } => error.code(),
        }
    }

    /// The variable part of the message, shown next to the translated text.
    pub fn detail(&self) -> Option<String> {
        match self {
            Error::Unsupported(version) => Some(version.to_string()),
            Error::Corrupted(detail) | Error::Internal(detail) => Some(detail.clone()),
            Error::Read { path, source } | Error::Write { path, source } => {
                Some(format!("{}: {source}", path.display()))
            }
            Error::LeftOver { error, path } => {
                let note = format!(
                    "Partially written files remain in {}: the folder could not be deleted. Delete it by hand.",
                    path.display()
                );
                Some(match error.detail() {
                    Some(detail) => format!("{detail}\n{note}"),
                    None => note,
                })
            }
            _ => None,
        }
    }

    /// A failure while reading the backup stream (decryption, gzip, tar parsing).
    pub(crate) fn from_read(error: io::Error) -> Error {
        if let Some(inner) = error.get_ref().and_then(|inner| inner.downcast_ref::<securetar::CorruptedData>()) {
            return Error::Corrupted(inner.0.clone());
        }
        Error::Corrupted(error.to_string())
    }
}

/// Live state of a running job, shared with the UI thread.
#[derive(Debug, Default)]
pub struct Progress {
    total: AtomicU64,
    read: AtomicU64,
    written: AtomicU64,
    files: AtomicU64,
    cancel: AtomicBool,
    member: Mutex<String>,
    file: Mutex<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressSnapshot {
    pub total: u64,
    pub read: u64,
    pub written: u64,
    pub files: u64,
    pub member: String,
    pub file: String,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            total: self.total.load(Ordering::Relaxed),
            read: self.read.load(Ordering::Relaxed),
            written: self.written.load(Ordering::Relaxed),
            files: self.files.load(Ordering::Relaxed),
            member: self.member.lock().map(|m| m.clone()).unwrap_or_default(),
            file: self.file.lock().map(|f| f.clone()).unwrap_or_default(),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub(crate) fn check_cancel(&self) -> Result<(), Error> {
        if self.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }

    /// Classifies a read failure: a cancel request surfaces as an io::Error from deep inside
    /// the decoder stack, so the flag decides.
    pub(crate) fn read_failure(&self, error: io::Error) -> Error {
        if self.is_cancelled() { Error::Cancelled } else { Error::from_read(error) }
    }

    pub(crate) fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
    }

    /// The tar reader stops at the end-of-archive marker; the padding after it is never read.
    pub(crate) fn finish(&self) {
        self.read.store(self.total.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    pub(crate) fn add_read(&self, bytes: u64) {
        self.read.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn add_written(&self, bytes: u64) {
        self.written.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn add_file(&self) {
        self.files.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_member(&self, name: &str) {
        if let Ok(mut member) = self.member.lock() {
            name.clone_into(&mut member);
        }
        self.set_file("");
    }

    pub(crate) fn set_file(&self, name: &str) {
        if let Ok(mut file) = self.file.lock() {
            name.clone_into(&mut file);
        }
    }
}
