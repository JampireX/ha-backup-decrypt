# HA Backup Decrypt

[![Latest release](https://img.shields.io/github/v/release/JampireX/ha-backup-decrypt?label=release)](https://github.com/JampireX/ha-backup-decrypt/releases/latest)
[![Build](https://github.com/JampireX/ha-backup-decrypt/actions/workflows/release.yml/badge.svg)](https://github.com/JampireX/ha-backup-decrypt/actions/workflows/release.yml)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-blue)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

A small, portable Windows app that decrypts and extracts **Home Assistant backups**. Pick the backup `.tar`, paste your encryption key, and a folder with the contents of the backup appears right next to it. There is nothing to install, it works without Home Assistant or Python, and the backup itself is never modified.

It is useful when you need a single file out of a backup (an automation, `secrets.yaml`, a database, an add-on's config), want to check what a backup actually contains, or need to recover data when the Home Assistant instance that made the backup is gone.

---

## Contents

- [Features](#features)
- [Download](#download)
- [Quick start](#quick-start)
- [Where to find the encryption key](#where-to-find-the-encryption-key)
- [What you get](#what-you-get)
- [Options](#options)
- [How file names are adjusted for Windows](#how-file-names-are-adjusted-for-windows)
- [Supported backups](#supported-backups)
- [Performance](#performance)
- [Errors and troubleshooting](#errors-and-troubleshooting)
- [Privacy and security](#privacy-and-security)
- [Automatic updates](#automatic-updates)
- [FAQ](#faq)
- [How it works](#how-it-works)
- [Building from source](#building-from-source)
- [Project structure](#project-structure)
- [Testing](#testing)
- [Releasing](#releasing)
- [License](#license)
- [Disclaimer](#disclaimer)

---

## Features

- **Every Home Assistant backup encryption format**: SecureTar v3 (Argon2id + XChaCha20-Poly1305, used since Home Assistant 2025), SecureTar v2 and the original v1 (AES-128-CBC). Unencrypted backups are extracted too.
- **Key checked as you type.** The app tells you right away whether the key fits, before anything is written.
- **Forgiving key input.** Extra spaces, lower case, missing or misplaced dashes are fixed automatically. You can paste the whole emergency kit text, drop the emergency kit `.txt` onto the window, or load it with **From file…**.
- **Folders or archives, your choice.** Inner archives (`homeassistant.tar.gz`, every add-on, every folder) are unpacked into folders, or saved as decrypted `.tar.gz` files if you prefer.
- **Fast with many small files.** Decryption, decompression, archive parsing and file writing run in parallel on separate threads. A typical Home Assistant config with thousands of icons, `custom_components` and `.storage` files is written by a pool of up to 16 writer threads.
- **Result next to the backup or anywhere you like.** By default the output folder is created in the backup's folder; **Change…** picks another one, for example a local disk for a backup on a NAS.
- **Backups of any size.** Everything is streamed. Memory use stays flat whether the backup is 50 MB or 50 GB.
- **Nothing half-done is kept.** The key is checked before anything is written, and if decryption fails or is cancelled, the output folder is deleted again.
- **Works on network shares and NAS folders**, including shares that only allow creating files: nothing is ever renamed, overwritten or modified in place.
- **Damage detection.** Tampered or truncated backups are reported instead of silently producing broken files: v3 data is authenticated chunk by chunk, and gzip checksums are verified for every archive.
- **Windows-safe output.** Linux file names that Windows rejects are adjusted, files differing only in letter case are both kept, and nothing can be written outside the output folder.
- **Backup overview** before decrypting: name, creation date, Home Assistant version, type, size, encryption, and the list of parts with add-on names.
- **Portable single exe** (about 14 MB) that updates itself from GitHub Releases, with signature verification.
- **Light and dark theme**, following Windows.

## Download

Download **`HA-Backup-Decrypt.exe`** from the [latest release](https://github.com/JampireX/ha-backup-decrypt/releases/latest) and run it. Put it anywhere you like (a folder you can write to, so it can update itself).

Requirements:

- Windows 10 or 11, 64-bit.
- Microsoft Edge WebView2 Runtime. It is part of Windows 11 and current Windows 10; if it is missing, install it from [Microsoft](https://developer.microsoft.com/microsoft-edge/webview2/).

Windows SmartScreen may warn about an unrecognized app on first start, because the exe is not code-signed with a paid certificate. Choose **More info → Run anyway**.

## Quick start

1. **Choose the backup.** Drop the `.tar` file onto the window, click **Browse…**, or paste its path into the field (a path copied with Explorer's *Copy as path* works, quotes and all).
2. The app reads the backup and shows what is inside and whether it is encrypted.
3. **Enter the key** if the backup is encrypted: paste it, drop the emergency kit `.txt` onto the window, or click **From file…**. A green check means the key fits.
4. Leave **Unpack inner archives** on to get plain folders, or turn it off to get decrypted `.tar.gz` files.
5. Click **Decrypt** (or **Extract** for an unencrypted backup) and wait for the progress bar.
6. Click **Open folder**. The result is in `<backup name>_decrypted` next to the backup, or in the folder you picked with **Change…** next to *Output*.

## Where to find the encryption key

**Backups made by Home Assistant 2025.1 and later** use a generated key that looks like this:

```
ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ12
```

In Home Assistant, open **Settings → System → Backups** and go to the backup settings: the **Encryption key** section lets you show the key or download the **emergency kit**. The emergency kit is a small text file named like `home_assistant_backup_emergency_kit_….txt`; drop it onto the app window and the key is picked out of it.

**Older backups** (made by the Supervisor before 2025.1, sometimes called *snapshots*) are protected with the password you typed when creating the backup. Enter that password as is.

If the key is lost, the backup cannot be decrypted. There is no way around the encryption, by design.

## What you get

For a backup named `Automatic_backup_2026.11.3_2026-11-27_04.45_00000000.tar`, with **Unpack inner archives** on:

```
Automatic_backup_2026.11.3_2026-11-27_04.45_00000000_decrypted\
├── backup.json                  backup metadata, as stored in the backup
├── homeassistant\               your Home Assistant configuration
│   ├── homeassistant.json
│   └── data\
│       ├── configuration.yaml
│       ├── automations.yaml
│       ├── secrets.yaml
│       ├── home-assistant_v2.db
│       ├── .storage\
│       └── custom_components\
├── core_mosquitto\              one folder per add-on
│   ├── addon.json
│   └── data\
├── share\                       one folder per backed-up folder
├── ssl\
└── media\
```

With **Unpack inner archives** off, the same folder contains the decrypted archives instead: `homeassistant.tar.gz`, `core_mosquitto.tar.gz`, `share.tar.gz`, and so on. These are regular archives that 7-Zip, `tar` or any archiver can open.

If the output folder already exists, a new one is created as `… (2)`, `… (3)` and so on. Nothing is ever overwritten.

You can also open a **single inner archive** that was taken out of a backup earlier, for example an encrypted `homeassistant.tar.gz`. Its contents are extracted straight into the output folder.

## Options

| Option | Default | Effect |
|---|---|---|
| Unpack inner archives | On | On: each inner archive becomes a folder with its files. Off: inner archives are saved decrypted as `.tar.gz` / `.tar`, without extracting them. Remembered between runs. |
| Output folder | The backup's folder | **Change…** next to *Output* picks the folder in which `<backup name>_decrypted` is created; **Reset** goes back to the backup's folder. Every newly opened backup starts with its own folder again. |

The exact output path is shown before you start.

## How file names are adjusted for Windows

Home Assistant runs on Linux, where file names may contain characters Windows does not allow. The app keeps every file and adjusts only what has to change; the number of adjusted names is shown at the end.

| In the backup | On disk | Why |
|---|---|---|
| `a:b?.txt` | `a_b_.txt` | `< > : " \| ? *` and control characters are not allowed in Windows names |
| `name.` or `name ` | `name_` | Windows drops trailing dots and spaces |
| `con.yaml`, `aux`, `nul.txt`, `com1.log`, `lpt2` | `_con.yaml`, `_aux`, … | reserved device names on Windows |
| `Case.txt` and `case.txt` | `Case.txt` and `case (2).txt` | Windows names are case-insensitive |
| file `Notes` and folder `notes/` | `Notes` and `notes (2)\` with everything inside | a file and a folder cannot share a name on Windows |
| symbolic link | skipped, counted | creating symlinks on Windows needs administrator rights |
| hard link | regular copy of the target file | |
| device files, FIFOs | skipped, counted | |
| paths with `..` or absolute paths | skipped, counted | nothing may be written outside the output folder |

Long paths (over 260 characters, common in `custom_components` and `node_modules`) are supported. File modification times are restored from the archive.

## Supported backups

| Backup | Supported |
|---|---|
| Home Assistant 2025.1+ backups, SecureTar v3 (Argon2id, XChaCha20-Poly1305) | Yes |
| Supervisor backups with a password, SecureTar v2 (AES-128-CBC with header) | Yes |
| Old Supervisor snapshots, SecureTar v1 (AES-128-CBC without header) | Yes |
| Unencrypted backups | Yes |
| Backups with uncompressed inner archives (`.tar` instead of `.tar.gz`) | Yes |
| A single inner archive (`homeassistant.tar.gz`, an add-on archive) taken out of a backup | Yes |
| Backups from Home Assistant Core / Container installs (no Supervisor) | Yes, same format |
| Backup files downloaded from Home Assistant Cloud or other backup locations | Yes, they are the same `.tar` files |

A future SecureTar version unknown to the app is reported as *not supported* rather than misread.

## Performance

A Home Assistant configuration usually consists of thousands of small files: icon sets, frontend resources, `custom_components`, `.storage`. On Windows, creating a file costs far more than writing its few bytes: NTFS bookkeeping plus a real-time antivirus scan when the file is closed. A straightforward one-file-after-another extractor spends most of its time waiting on that.

HA Backup Decrypt splits the work into stages that run at the same time:

```
backup.tar ──▶ read + decrypt ──▶ gunzip ──▶ parse tar ──▶ writer pool ──▶ disk
               (thread)            (thread)    (thread)      (4–16 threads)
```

- Reading and decryption, gzip decompression and tar parsing each run on their own thread, connected by small bounded buffers (a few MB).
- Files up to 4 MB are read into memory and written by a pool of writer threads (twice the number of CPU cores, between 4 and 16; 32 when the output is on a network share), so many files are created at once. At most 128 MB is queued at any time.
- The archive-reading thread never waits for the disk: the output folder is new, so names are reserved in memory instead of asking the file system whether they exist, and folders are created by the writer threads when first needed. On a network share each such question would be a network round trip.
- Larger files are streamed straight to disk.
- Each file is opened exactly once; its modification time is set on the same handle.
- The key is derived once per backup (Argon2id is deliberately slow) and reused for every inner archive.

On a 4-core machine, unpacking 6,000 small files takes about half as long as writing them one by one. On Windows the gain is larger, because the per-file cost there is mostly waiting, which the writer pool overlaps.

## Errors and troubleshooting

| Message | What it means | What to do |
|---|---|---|
| This key does not match the backup | The key or password is wrong for this backup | Check that the key belongs to the Home Assistant instance that made the backup. Keys from other installations, or a key changed after the backup was made, do not work. For old backups use the password you typed then. |
| The backup is encrypted, enter the key | No key was given | Enter the key |
| This does not look like a Home Assistant backup | The file is neither a tar archive nor an encrypted archive | Make sure you picked the `.tar` file itself, not a shortcut, a partial download or a file renamed from something else |
| The backup is damaged or was not downloaded completely | Authentication failed, data ends too early, or a gzip checksum is wrong | Download the backup again and compare its size with the original. A damaged backup cannot be decrypted reliably. |
| This SecureTar version is not supported, update the app | The backup uses an encryption format newer than this version of the app | Check for updates (bottom right corner) |
| Could not write the result | Writing to the backup's folder failed: disk full, no permission, antivirus lock | Copy the backup to a folder you can write to (for example Documents) and try again. The error details show the exact file. |
| Could not read the file | The backup could not be read: file locked, network drive disconnected | Copy the backup to a local disk |

When something fails or you cancel, the partially written output folder is deleted, so you can simply fix the cause and run it again. On a share that does not allow deleting (create-only or write-only folders), the app cannot clean up after itself; the error then says *Partially written files remain in …* with the folder to delete by hand.

## Privacy and security

- **Everything happens locally.** The backup and the key never leave your computer. The app makes no network connections except the update check against GitHub (see below), which sends nothing about you or your backups.
- **The key is not stored.** It lives only in memory while the app is open and is never written to disk, the registry or any log.
- **The backup is opened read-only** and never modified.
- **The output is not encrypted.** The decrypted folder contains everything the backup protected: `secrets.yaml`, access tokens in `.storage`, add-on credentials, your history database. Treat it accordingly and delete it when you no longer need it.
- **Archive contents are untrusted.** Paths that try to escape the output folder are skipped, symlinks are not created, and existing files are never overwritten.

## Automatic updates

The app checks [GitHub Releases](https://github.com/JampireX/ha-backup-decrypt/releases) a few seconds after start and then every 6 hours. When a newer version is published:

1. It downloads the new exe in the background (progress is shown in a bar at the top).
2. It verifies the download against the public key built into the app (minisign/Ed25519). The signature also has to name the announced version, so an older release cannot be passed off as a new one.
3. It puts the new exe in place of the current one and keeps the old one as `HA-Backup-Decrypt.exe.old` until the next start.
4. A **Restart** button appears. The new version also starts automatically the next time you open the app.

You can check manually with **Check for updates** in the bottom right corner. A download that fails verification is discarded and the current version keeps running.

## FAQ

**Does it work with backups on a network share or NAS?**
Yes. By default the output folder is created next to the backup, on the share; with **Change…** you can put it on a local disk instead, which is usually faster and works even when the share is read-only. The app only ever creates new files and folders; it never renames, overwrites or deletes anything it did not just create, so shares that only allow creating files work too. If a run fails or is cancelled on such a share, the partial output cannot be deleted by the app and the error message names the folder.

**Does the app modify my backup?**
No. The backup is only read. All output goes to a new folder.

**Can Home Assistant restore from the decrypted folder?**
Not directly; Home Assistant restores from backup `.tar` files. The decrypted output is meant for browsing and recovering individual files. To move a configuration to a new installation, restore the original backup in Home Assistant with its key.

**I lost the encryption key. Can the app recover it?**
No. Without the key the backup cannot be decrypted; that is the point of the encryption. If your Home Assistant instance still runs, you can show the key or download the emergency kit there.

**Why is the output folder named `…_decrypted` even for an unencrypted backup?**
To keep the name predictable. The completion message tells you whether the backup was decrypted or only extracted.

**Why are some files renamed?**
Windows does not allow some names that Linux does. See [How file names are adjusted for Windows](#how-file-names-are-adjusted-for-windows).

**Does it work on macOS or Linux?**
Releases are built for Windows only. The decryption core (`crates/habackup`) is cross-platform and its tests run on Linux, and the app itself is a Tauri app, so building it for other systems is possible but not tested.

**Can I decrypt from the command line?**
Not yet; the app is GUI only. The `habackup` crate in this repository can be used from Rust code.

## How it works

### Backup layout

A Home Assistant backup is an uncompressed tar archive (PAX format):

```
backup.tar
├── backup.json              metadata: name, date, type, versions, add-ons, folders, protected
├── homeassistant.tar.gz     the configuration folder (+ homeassistant.json)
├── <addon_slug>.tar.gz      one per add-on: addon.json + data/
└── <folder>.tar.gz          share, ssl, media, addons/local (as addons_local), …
```

Old backups call the metadata file `snapshot.json`. With compression disabled the inner archives are `.tar` instead of `.tar.gz`. Each inner archive may be encrypted with **SecureTar**; the outer tar and `backup.json` are never encrypted. The plaintext of an inner archive is a gzip-compressed (or plain) tar.

### SecureTar formats

| Version | Header | Cipher | Key derivation |
|---|---|---|---|
| v1 | 16-byte salt, no magic | AES-128-CBC, PKCS#7 padding | key = first 16 bytes of SHA-256 applied 100 times to the password; IV = first 16 bytes of SHA-256 applied 100 times to key ‖ salt |
| v2 | `SecureTar`, version byte 2, 6 reserved bytes; 8-byte plaintext size + 8 reserved; 16-byte salt (48 bytes total) | AES-128-CBC, PKCS#7 padding | same as v1 |
| v3 | `SecureTar`, version byte 3; plaintext size; root salt, validation salt, validation key, stream salt, secretstream header (136 bytes total) | XChaCha20-Poly1305 secretstream (libsodium), 1 MiB chunks + 17-byte tags | root key = Argon2id(password, root salt, 8 passes, 16 MiB); validation key and stream key = keyed BLAKE2b-256 of an empty message with the respective salt and personalization `SecureTarv3` |

How the key is checked:

- **v3** headers carry a validation key, so a wrong key is detected immediately, before any data is decrypted. The data itself is authenticated: every 1 MiB chunk has a Poly1305 tag and the last chunk must carry the *final* tag, so modified or truncated data is always detected.
- **v1 and v2** have no authentication. The key is checked by decrypting the first block and looking for a gzip or tar signature; damage is detected by the gzip checksum at the end of each archive.

The key is tried as typed first, then trimmed, then as a Home Assistant key found anywhere in the input, then without spaces, upper-cased, and finally regrouped as `XXXX-XXXX-…` if it has the 28 characters of a Home Assistant key. That is why pasting a sloppy key or a whole emergency kit works, while passwords of old backups are still used exactly as typed.

### Decryption steps

1. The backup is read once to list its parts (seeking over data, so even huge files are listed in a moment) and to read `backup.json`.
2. The key is checked against the first encrypted part. Nothing is written until it matches.
3. The output folder `<name>_decrypted` is created (or `… (2)`, `… (3)` if taken). Each part is opened on its own file handle and run through the pipeline described in [Performance](#performance).
4. After the last part, the app waits until every queued file is on disk. Any error or cancel deletes the output folder instead (retrying for a few seconds, since an antivirus may still be scanning fresh files); if the folder cannot be deleted, the error says so.

## Building from source

Requirements:

- Windows 10/11 with the [Tauri prerequisites](https://tauri.app/start/prerequisites/) (Microsoft C++ Build Tools, WebView2)
- [Rust](https://rustup.rs/) stable
- [Node.js](https://nodejs.org/) 22 or later

```sh
git clone https://github.com/JampireX/ha-backup-decrypt.git
cd ha-backup-decrypt
npm ci
npm run tauri dev        # run with hot reload (updates are disabled in dev builds)
npm run tauri build      # release build: target/release/ha-backup-decrypt.exe
```

The decryption core has no GUI dependencies and builds and tests on any platform:

```sh
cargo test -p habackup
```

Stack: [Tauri 2](https://tauri.app/) (Rust) for the app shell, [React 19](https://react.dev/) with [Vite](https://vite.dev/) for the interface, [dryoc](https://crates.io/crates/dryoc) for XChaCha20-Poly1305 secretstream and Argon2id, RustCrypto crates for AES, SHA-256 and BLAKE2b, [tar](https://crates.io/crates/tar) and [flate2](https://crates.io/crates/flate2) for archives.

## Project structure

```
crates/habackup/             decryption core, no GUI dependencies
  src/securetar.rs           SecureTar v1/v2/v3 headers, key derivation, streaming decryption
  src/keys.rs                key normalization, finding the key in an emergency kit
  src/backup.rs              inspect, key check, the decryption job
  src/pipe.rs                pipeline stages on their own threads
  src/extract.rs             writer thread pool, Windows-safe names, safe extraction
  tests/                     end-to-end tests and fixtures
src-tauri/                   Tauri app shell
  src/lib.rs                 commands for the interface
  src/job.rs                 background decryption job, progress events, cancel
  src/update.rs              self-update from GitHub Releases
  tauri.conf.json            app version, window, updater endpoint and public key
src/                         React interface
  App.jsx                    main screen
  BackupInfo.jsx             backup overview
  UpdateBar.jsx              update banner and status
  fitWindow.js               sizes the window to its content
  strings.js                 interface text
scripts/                     version bump, update manifest
.github/workflows/           build, test and release
```

## Testing

```sh
cargo test -p habackup
```

The end-to-end tests decrypt backups produced by the reference implementation, [`securetar`](https://pypi.org/project/securetar/) (the library Home Assistant itself uses), and compare every extracted file with the original by SHA-256. They cover v1, v2 and v3, unencrypted backups, single inner archives, uncompressed inner archives, wrong and missing keys, sloppy keys and emergency kit text, tampered and truncated data, cancellation (including in the middle of writing), output folder numbering, Windows name adjustments, case collisions, symlinks, hard links and 6,000-file archives.

The fixtures in `crates/habackup/tests/fixtures` are generated by `make_fixtures.py`:

```sh
python -m venv .venv
.venv/bin/pip install securetar==2026.10.0
.venv/bin/python crates/habackup/tests/fixtures/make_fixtures.py
```

Salts are random, so regenerated fixtures differ byte for byte but have the same contents.

## Releasing

1. `npm run bump -- patch` (or `minor`, `major`, or an exact `x.y.z`). This updates the version in `package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` and `Cargo.lock`.
2. Commit and push to `main`.

The [release workflow](.github/workflows/release.yml) builds and tests every push on Windows. On `main`, when no release exists for the version yet, it signs the exe, writes the update manifest `latest.json`, and publishes release `vX.Y.Z` with `HA-Backup-Decrypt.exe`, its `.sig` signature and `latest.json`. Installed copies pick the release up on their next update check.

The workflow needs the repository secret `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if the key has a password), created with `npx tauri signer generate`. The matching public key is in `src-tauri/tauri.conf.json`. Installed copies only accept updates signed with that key.

## License

[MIT](LICENSE). Use, modify and share it freely.

## Disclaimer

This is an independent project, not affiliated with or endorsed by Home Assistant, the Open Home Foundation or Nabu Casa. "Home Assistant" is used only to describe what the app works with. Always keep the original backup: the app never modifies it, but a backup is only as good as its copies.
