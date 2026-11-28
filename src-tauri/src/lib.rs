mod job;
mod update;

use std::path::Path;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

/// Error as the UI sees it: `code` picks the translated text, `detail` is shown under it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CmdError {
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
}

impl CmdError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        CmdError { code: code.into(), message: message.into(), detail: None }
    }
}

impl From<habackup::Error> for CmdError {
    fn from(error: habackup::Error) -> Self {
        CmdError { code: error.code().into(), message: error.to_string(), detail: error.detail() }
    }
}

const KEY_FILE_MAX: u64 = 64 * 1024;
const PLAIN_KEY_MAX: usize = 256;
const SHOW_FALLBACK: Duration = Duration::from_secs(3);

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, habackup::Error> + Send + 'static,
) -> Result<T, CmdError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| CmdError::new("internal", error.to_string()))?
        .map_err(CmdError::from)
}

#[tauri::command]
async fn inspect_backup(path: String) -> Result<habackup::Inspection, CmdError> {
    blocking(move || habackup::inspect(Path::new(&path))).await
}

/// The folder a decryption would create, for a chosen parent folder (None = the backup's folder).
#[tauri::command]
async fn output_dir(path: String, parent: Option<String>) -> Result<String, CmdError> {
    blocking(move || {
        let parent = parent.filter(|p| !p.trim().is_empty()).map(std::path::PathBuf::from);
        Ok(habackup::output_dir_in(Path::new(&path), parent.as_deref()).to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
async fn check_key(path: String, key: String) -> Result<habackup::KeyCheck, CmdError> {
    blocking(move || habackup::check_key(Path::new(&path), &key)).await
}

/// Takes the key out of an emergency kit (or any small text file with just the key).
#[tauri::command]
async fn read_key_file(path: String) -> Result<String, CmdError> {
    use std::io::Read;
    blocking(move || {
        let file = std::fs::File::open(&path)
            .map_err(|source| habackup::Error::Read { path: path.clone().into(), source })?;
        let mut bytes = Vec::new();
        file.take(KEY_FILE_MAX)
            .read_to_end(&mut bytes)
            .map_err(|source| habackup::Error::Read { path: path.clone().into(), source })?;
        let text = String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string();
        if let Some(key) = habackup::keys::find_ha_key(&text) {
            return Ok(key);
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() && trimmed.len() <= PLAIN_KEY_MAX && !trimmed.contains('\n') {
            return Ok(trimmed.to_string());
        }
        Err(habackup::Error::Internal("no_key_in_file".into()))
    })
    .await
}

/// Opens a folder in the system file manager.
#[tauri::command]
fn open_folder(path: String) -> Result<(), CmdError> {
    if !Path::new(&path).is_dir() {
        return Err(CmdError::new("not_found", format!("{path} is not a folder")));
    }
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(&path)
        .spawn()
        .map(|_| ())
        .map_err(|error| CmdError::new("internal", error.to_string()))
}

#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            update::attach(handle.clone());
            // The page shows the window once it has rendered; this covers a page that failed to load.
            std::thread::spawn(move || {
                std::thread::sleep(SHOW_FALLBACK);
                if let Some(window) = handle.get_webview_window("main") {
                    let _ = window.show();
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            inspect_backup,
            output_dir,
            check_key,
            read_key_file,
            open_folder,
            app_version,
            job::decrypt_start,
            job::decrypt_cancel,
            update::update_status,
            update::update_check,
            update::update_restart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
