//! The decryption job: one at a time, on its own thread, progress pushed to the page.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use habackup::{DecryptOptions, Outcome, Progress};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::CmdError;

const PROGRESS_EVENT: &str = "decrypt:progress";
const FINISHED_EVENT: &str = "decrypt:finished";
const PROGRESS_EVERY: Duration = Duration::from_millis(120);

static CURRENT: LazyLock<Mutex<Option<Arc<Progress>>>> = LazyLock::new(|| Mutex::new(None));

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Finished {
    outcome: Option<Outcome>,
    error: Option<CmdError>,
}

fn current() -> std::sync::MutexGuard<'static, Option<Arc<Progress>>> {
    CURRENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn busy() -> bool {
    current().is_some()
}

#[tauri::command]
pub fn decrypt_start(
    app: AppHandle,
    path: String,
    key: String,
    unpack: bool,
    output_parent: Option<String>,
) -> Result<(), CmdError> {
    let progress = Arc::new(Progress::new());
    {
        let mut slot = current();
        if slot.is_some() {
            return Err(CmdError::new("busy", "a decryption is already running"));
        }
        *slot = Some(progress.clone());
    }
    std::thread::spawn(move || {
        let done = Arc::new(AtomicBool::new(false));
        let ticker = {
            let app = app.clone();
            let progress = progress.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    let _ = app.emit(PROGRESS_EVENT, progress.snapshot());
                    std::thread::sleep(PROGRESS_EVERY);
                }
            })
        };
        let output_parent = output_parent.filter(|p| !p.trim().is_empty()).map(PathBuf::from);
        let options = DecryptOptions { unpack, output_parent };
        let key = Some(key.as_str()).filter(|k| !k.trim().is_empty());
        let result = catch_unwind(AssertUnwindSafe(|| habackup::decrypt(&PathBuf::from(&path), key, &options, &progress)));
        done.store(true, Ordering::SeqCst);
        let _ = ticker.join();
        let _ = app.emit(PROGRESS_EVENT, progress.snapshot());
        let finished = match result {
            Ok(Ok(outcome)) => Finished { outcome: Some(outcome), error: None },
            Ok(Err(error)) => Finished { outcome: None, error: Some(error.into()) },
            Err(_) => Finished { outcome: None, error: Some(CmdError::new("internal", "the decryption crashed")) },
        };
        *current() = None;
        let _ = app.emit(FINISHED_EVENT, finished);
    });
    Ok(())
}

#[tauri::command]
pub fn decrypt_cancel() {
    if let Some(progress) = current().as_ref() {
        progress.cancel();
    }
}
