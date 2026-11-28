//! Self-update of the portable exe from GitHub Releases.
//!
//! The updater plugin reads `latest.json` of the latest release, compares versions and
//! downloads the exe, verifying its minisign signature against the public key in
//! tauri.conf.json (the signature must also name the announced version). The plugin's own
//! installer step is for NSIS/MSI bundles, so the exe is swapped here instead:
//! `app.exe` → `app.exe.old`, downloaded bytes → `app.exe`. Windows allows renaming a running
//! exe, so the swap happens right after download and the next start runs the new version;
//! "Restart" only makes that happen now. Leftover `.old`/`.update` files are removed on start.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

use crate::CmdError;

const STATUS_EVENT: &str = "update:status";
const FIRST_CHECK: Duration = Duration::from_secs(4);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_EVERY_BYTES: u64 = 256 * 1024;
const OLD_SUFFIX: &str = ".old";
const STAGING_SUFFIX: &str = ".update";
const CLEANUP_DELAYS_MS: [u64; 7] = [500, 1_000, 2_000, 4_000, 8_000, 16_000, 60_000];
const RENAME_ATTEMPTS: u32 = 5;
const RENAME_RETRY: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Idle,
    /// Debug builds never update themselves.
    Disabled,
    Checking,
    UpToDate,
    Downloading,
    /// The new exe is in place; it runs after a restart.
    Ready,
    Error,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub phase: Phase,
    pub current_version: String,
    pub version: Option<String>,
    pub notes: Option<String>,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub error: Option<String>,
}

static APP: LazyLock<Mutex<Option<AppHandle>>> = LazyLock::new(|| Mutex::new(None));
static STATUS: LazyLock<Mutex<UpdateStatus>> = LazyLock::new(|| Mutex::new(UpdateStatus::default()));
static BUSY: AtomicBool = AtomicBool::new(false);
/// Taken at start: once the running exe is renamed to `.old`, the OS may report that name.
static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn app() -> Option<AppHandle> {
    lock(&APP).clone()
}

fn status() -> UpdateStatus {
    lock(&STATUS).clone()
}

fn publish(change: impl FnOnce(&mut UpdateStatus)) {
    let snapshot = {
        let mut status = lock(&STATUS);
        change(&mut status);
        status.clone()
    };
    if let Some(app) = app() {
        let _ = app.emit(STATUS_EVENT, snapshot);
    }
}

pub fn attach(app: AppHandle) {
    let version = app.package_info().version.to_string();
    let _ = exe_path();
    *lock(&APP) = Some(app);
    lock(&STATUS).current_version = version;
    if cfg!(debug_assertions) {
        lock(&STATUS).phase = Phase::Disabled;
        return;
    }
    cleanup_leftovers();
    tauri::async_runtime::spawn(async {
        tokio::time::sleep(FIRST_CHECK).await;
        loop {
            if status().phase != Phase::Ready {
                let _ = check_and_stage().await;
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(OsStr::to_os_string).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn exe_path() -> Result<PathBuf, String> {
    EXE.get_or_init(|| std::env::current_exe().map_err(|error| format!("current_exe: {error}"))).clone()
}

fn cleanup_leftovers() {
    let Ok(exe) = exe_path() else {
        return;
    };
    let mut targets: Vec<PathBuf> = [sibling(&exe, OLD_SUFFIX), sibling(&exe, STAGING_SUFFIX)]
        .into_iter()
        .filter(|path| path.exists())
        .collect();
    if targets.is_empty() {
        return;
    }
    // Right after a restart the previous process may still hold its exe for a moment.
    std::thread::spawn(move || {
        for delay in CLEANUP_DELAYS_MS {
            std::thread::sleep(Duration::from_millis(delay));
            targets.retain(|path| std::fs::remove_file(path).is_err() && path.exists());
            if targets.is_empty() {
                return;
            }
        }
    });
}

async fn check_and_stage() -> Result<bool, String> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("an update check is already running".into());
    }
    let result = run_check().await;
    BUSY.store(false, Ordering::SeqCst);
    if let Err(error) = &result {
        let error = error.clone();
        publish(|status| {
            status.phase = Phase::Error;
            status.error = Some(error);
        });
    }
    result
}

async fn run_check() -> Result<bool, String> {
    let app = app().ok_or("updater is not attached")?;
    publish(|status| {
        status.phase = Phase::Checking;
        status.error = None;
    });
    let updater = app
        .updater_builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let Some(update) = updater.check().await.map_err(|error| error.to_string())? else {
        publish(|status| status.phase = Phase::UpToDate);
        return Ok(false);
    };
    let version = update.version.clone();
    let notes = update.body.clone();
    publish(|status| {
        status.phase = Phase::Downloading;
        status.version = Some(version.clone());
        status.notes = notes.clone();
        status.downloaded = 0;
        status.total = None;
    });
    let mut downloaded = 0u64;
    let mut reported = 0u64;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                if downloaded - reported >= PROGRESS_EVERY_BYTES || Some(downloaded) == total {
                    reported = downloaded;
                    publish(|status| {
                        status.downloaded = downloaded;
                        status.total = total;
                    });
                }
            },
            || {},
        )
        .await
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || swap_executable(&bytes))
        .await
        .map_err(|error| error.to_string())??;
    publish(|status| status.phase = Phase::Ready);
    Ok(true)
}

fn rename_with_retry(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = String::new();
    for attempt in 0..RENAME_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(RENAME_RETRY);
        }
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => last = error.to_string(),
        }
    }
    Err(format!("rename {} -> {}: {last}", from.display(), to.display()))
}

/// Puts the downloaded exe in place of the running one, keeping the old one aside.
fn swap_executable(bytes: &[u8]) -> Result<(), String> {
    let exe = exe_path()?;
    let staging = sibling(&exe, STAGING_SUFFIX);
    let old = sibling(&exe, OLD_SUFFIX);
    let _ = std::fs::remove_file(&staging);
    std::fs::write(&staging, bytes).map_err(|error| {
        let _ = std::fs::remove_file(&staging);
        format!("write {}: {error}", staging.display())
    })?;
    let _ = std::fs::remove_file(&old);
    if let Err(error) = rename_with_retry(&exe, &old) {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    if let Err(error) = rename_with_retry(&staging, &exe) {
        let _ = std::fs::rename(&old, &exe);
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
pub fn update_status() -> UpdateStatus {
    status()
}

#[tauri::command]
pub async fn update_check() -> Result<UpdateStatus, CmdError> {
    if status().phase == Phase::Disabled {
        return Ok(status());
    }
    if status().phase != Phase::Ready {
        let _ = check_and_stage().await;
    }
    Ok(status())
}

/// Starts the updated exe and quits this one.
#[tauri::command]
pub fn update_restart(app: AppHandle) -> Result<(), CmdError> {
    if status().phase != Phase::Ready {
        return Err(CmdError::new("update_not_ready", "no update is installed yet"));
    }
    if crate::job::busy() {
        return Err(CmdError::new("busy", "a decryption is running"));
    }
    let exe = exe_path().map_err(|error| CmdError::new("internal", error))?;
    std::process::Command::new(&exe)
        .spawn()
        .map_err(|error| CmdError::new("internal", format!("start {}: {error}", exe.display())))?;
    app.exit(0);
    Ok(())
}
