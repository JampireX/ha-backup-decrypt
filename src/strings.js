const LOCALE = 'en-US';

export const t = {
  backupLabel: 'Backup file',
  pathPlaceholder: 'Path to the .tar file, or drop it onto the window',
  browse: 'Browse…',
  dropTitle: 'Drop the file',
  dropText: 'A backup (.tar), or the emergency kit with the key (.txt)',
  inspecting: 'Reading the backup…',
  keyLabel: 'Encryption key',
  keyPlaceholder: 'XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX',
  keyFromFile: 'From file…',
  keyHint: 'From the Home Assistant emergency kit; for older backups, the password set when they were made.',
  keyChecking: 'Checking the key…',
  keyValid: 'The key matches',
  keyValidNormalized: 'The key matches (formatting fixed)',
  keyInvalid: 'This key does not match the backup',
  showKey: 'Show key',
  hideKey: 'Hide key',
  unpackLabel: 'Unpack inner archives',
  unpackHint: 'Folders with files instead of decrypted homeassistant.tar.gz and other archives',
  outputLabel: 'Output',
  changeOutput: 'Change…',
  resetOutput: 'Reset',
  resetOutputHint: "Back to the backup's folder",
  changeOutputHint: 'Choose the folder in which the result folder is created',
  decrypt: 'Decrypt',
  extract: 'Extract',
  cancel: 'Cancel',
  cancelling: 'Cancelling…',
  preparing: 'Preparing…',
  doneTitle: 'Done',
  openFolder: 'Open folder',
  again: 'Another backup',
  statsRenamed: (n) => `${n} ${n === 1 ? 'name' : 'names'} changed to be valid on Windows`,
  statsSymlinks: (n) => `${n} ${n === 1 ? 'symlink' : 'symlinks'} skipped`,
  statsSkipped: (n) => `${n} ${n === 1 ? 'entry' : 'entries'} skipped (devices, unsafe paths)`,
  files: (n) => `${n.toLocaleString(LOCALE)} ${n === 1 ? 'file' : 'files'}`,
  warnNotArchive: (member) => `${member}: not an archive after decryption, saved as is`,
  keyNormalizedNote: 'The key matched after fixing its formatting (spaces, case, dashes or surrounding text).',
  metaCreated: 'Created',
  metaVersion: 'Home Assistant',
  metaType: 'Type',
  metaSize: 'Size',
  metaEncryption: 'Encryption',
  typeFull: 'Full',
  typePartial: 'Partial',
  contents: (n) => `Contents · ${n} parts`,
  noMeta: 'No backup.json found. This may not be a Home Assistant backup, but its files can still be extracted.',
  singleNote: 'A single archive taken out of a backup',
  encNone: 'None',
  encV1: 'SecureTar v1 · AES-128',
  encV2: 'SecureTar v2 · AES-128',
  encV3: 'SecureTar v3 · XChaCha20-Poly1305',
  encrypted: 'Encrypted',
  notEncrypted: 'Not encrypted',
  updateChecking: 'Checking for updates…',
  updateDownloading: (version, percent) => `Downloading version ${version}${percent == null ? '…' : ` — ${percent}%`}`,
  updateReady: (version) => `Version ${version} is installed. Restart the app to switch to it.`,
  restart: 'Restart',
  checkUpdates: 'Check for updates',
  upToDate: 'Up to date',
  updateError: 'Update failed',
  devBuild: 'Development build',
  retry: 'Retry',
  allFiles: 'All files',
  haBackup: 'Home Assistant backup',
  textFiles: 'Text files',
  errors: {
    not_found: 'File not found',
    not_backup: 'This does not look like a Home Assistant backup',
    key_required: 'The backup is encrypted, enter the key',
    wrong_key: 'This key does not match the backup',
    unsupported: 'This SecureTar version is not supported, update the app',
    corrupted: 'The backup is damaged or was not downloaded completely',
    cancelled: 'Cancelled',
    read: 'Could not read the file',
    write: 'Could not write the result',
    busy: 'A decryption is already running',
    update_not_ready: 'The update is not installed yet',
    no_key_in_file: 'No key found in the file',
    internal: 'Internal error',
  },
};

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB'];

export function errorText(error) {
  if (!error) return '';
  const code = typeof error === 'object' ? error.code : null;
  if (code === 'internal' && error.message === 'no_key_in_file') return t.errors.no_key_in_file;
  if (code && t.errors[code]) return t.errors[code];
  return typeof error === 'string' ? error : error.message || String(error);
}

export function formatBytes(bytes) {
  if (!Number.isFinite(bytes)) return '';
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = unit === 0 || value >= 100 ? 0 : 1;
  return `${value.toLocaleString(LOCALE, { maximumFractionDigits: digits, minimumFractionDigits: digits })} ${UNITS[unit]}`;
}

export function formatDate(text) {
  if (!text) return '';
  const date = new Date(text);
  if (Number.isNaN(date.getTime())) return text;
  return date.toLocaleString(LOCALE, { dateStyle: 'medium', timeStyle: 'short' });
}

export function encryptionShort(encryption) {
  return { none: t.notEncrypted, v1: 'SecureTar v1', v2: 'SecureTar v2', v3: 'SecureTar v3' }[encryption] || encryption;
}

export function encryptionName(encryption) {
  return { none: t.encNone, v1: t.encV1, v2: t.encV2, v3: t.encV3 }[encryption] || encryption;
}
