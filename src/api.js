import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { open } from '@tauri-apps/plugin-dialog';

export const inspectBackup = (path) => invoke('inspect_backup', { path });
export const outputDir = (path, parent) => invoke('output_dir', { path, parent });
export const checkKey = (path, key) => invoke('check_key', { path, key });
export const readKeyFile = (path) => invoke('read_key_file', { path });
export const openFolder = (path) => invoke('open_folder', { path });
export const appVersion = () => invoke('app_version');
export const startDecrypt = (path, key, unpack, outputParent) => invoke('decrypt_start', { path, key, unpack, outputParent });
export const cancelDecrypt = () => invoke('decrypt_cancel');
export const updateStatus = () => invoke('update_status');
export const updateCheck = () => invoke('update_check');
export const updateRestart = () => invoke('update_restart');

export const onProgress = (handler) => listen('decrypt:progress', (event) => handler(event.payload));
export const onFinished = (handler) => listen('decrypt:finished', (event) => handler(event.payload));
export const onUpdate = (handler) => listen('update:status', (event) => handler(event.payload));
export const onDragDrop = (handler) => getCurrentWebview().onDragDropEvent((event) => handler(event.payload));

export function showWindow() {
  const window = getCurrentWindow();
  return window.show().then(() => window.setFocus());
}

export async function pickFile(filters) {
  const picked = await open({ multiple: false, directory: false, filters });
  return typeof picked === 'string' ? picked : null;
}

export async function pickFolder(defaultPath) {
  const picked = await open({ multiple: false, directory: true, defaultPath: defaultPath || undefined });
  return typeof picked === 'string' ? picked : null;
}
