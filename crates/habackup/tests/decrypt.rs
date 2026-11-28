//! End-to-end tests on backups produced by the reference SecureTar implementation
//! (see `fixtures/make_fixtures.py`).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use habackup::extract::sanitize_component;
use habackup::{DecryptOptions, Encryption, Error, KeyStatus, Layout, Progress, check_key, decrypt, inspect};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

fn manifest() -> Value {
    serde_json::from_slice(&fs::read(fixtures().join("manifest.json")).unwrap()).unwrap()
}

fn key() -> String {
    manifest()["key"].as_str().unwrap().to_string()
}

/// Copies a fixture into a fresh temp dir, so the output folder lands there.
fn stage(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    fs::copy(fixtures().join(name), &path).unwrap();
    (dir, path)
}

fn unpack() -> DecryptOptions {
    DecryptOptions { unpack: true, output_parent: None }
}

fn hashes(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(relative, hex(&Sha256::digest(fs::read(&path).unwrap())));
            }
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sanitized(original: &str) -> String {
    original.split('/').map(|part| sanitize_component(part).0).collect::<Vec<_>>().join("/")
}

/// Every file of the reference tree is present with the same content (names made Windows-safe).
fn assert_tree(actual: &BTreeMap<String, String>, expected: &Value) {
    for (original, hash) in expected.as_object().unwrap() {
        let name = sanitized(original);
        let found = actual.get(&name).map(String::as_str) == hash.as_str();
        // Case-only collisions (Case.txt / case.txt) get a numbered name on Windows.
        let renamed = name.replace(".txt", " (2).txt");
        let found_renamed = actual.get(&renamed).map(String::as_str) == hash.as_str();
        assert!(found || found_renamed, "missing or different: {original} -> {name}; have {:?}", actual.keys());
    }
}

fn no_leftovers(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".partial"), "partial folder left behind: {name}");
    }
}

fn prefixed(map: &BTreeMap<String, String>, prefix: &str) -> BTreeMap<String, String> {
    map.iter()
        .filter_map(|(k, v)| k.strip_prefix(prefix).map(|rest| (rest.to_string(), v.clone())))
        .collect()
}

#[test]
fn v3_unpacks_everything() {
    let (dir, path) = stage("v3.tar");
    let progress = Progress::new();
    let outcome = decrypt(&path, Some(&key()), &unpack(), &progress).unwrap();
    let out = dir.path().join("v3_decrypted");
    assert_eq!(Path::new(&outcome.output_dir), out);
    assert!(outcome.encrypted);
    assert_eq!(outcome.archives, 4);
    assert!(!outcome.key_normalized);
    assert_eq!(outcome.stats.symlinks, 1);
    let files = hashes(&out);
    assert!(files.contains_key("backup.json"));
    assert_tree(&prefixed(&files, "homeassistant/"), &manifest()["bigTree"]);
    assert!(files.contains_key("core_mosquitto/addon.json"));
    assert!(files.contains_key("core_mosquitto/data/options.json"));
    assert_eq!(fs::read_to_string(out.join("share").join("notes.txt")).unwrap(), "shared notes\n");
    assert!(out.join("ssl").join("fullchain.pem").is_file());
    let snapshot = progress.snapshot();
    assert_eq!(snapshot.read, fs::metadata(&path).unwrap().len());
    assert_eq!(snapshot.files, outcome.stats.files);
    no_leftovers(dir.path());
}

#[test]
fn v3_keeps_inner_archives_when_not_unpacking() {
    let (dir, path) = stage("v3.tar");
    let options = DecryptOptions { unpack: false, output_parent: None };
    decrypt(&path, Some(&key()), &options, &Progress::new()).unwrap();
    let out = dir.path().join("v3_decrypted");
    let ha = fs::read(out.join("homeassistant.tar.gz")).unwrap();
    assert_eq!(&ha[..3], b"\x1f\x8b\x08");
    let mut tar_bytes = Vec::new();
    flate2::read::GzDecoder::new(&ha[..]).read_to_end(&mut tar_bytes).unwrap();
    let names: Vec<String> = tar::Archive::new(&tar_bytes[..])
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().any(|n| n.ends_with("configuration.yaml")));
    let ssl = fs::read(out.join("ssl.tar")).unwrap();
    assert_eq!(&ssl[257..262], b"ustar");
}

#[test]
fn v2_unpacks() {
    let (dir, path) = stage("v2.tar");
    let outcome = decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap();
    assert!(outcome.encrypted);
    let files = hashes(&dir.path().join("v2_decrypted"));
    assert_tree(&prefixed(&files, "homeassistant/"), &manifest()["tree"]);
}

#[test]
fn v1_unpacks_with_legacy_password() {
    let (dir, path) = stage("v1.tar");
    let password = manifest()["legacyPassword"].as_str().unwrap().to_string();
    let outcome = decrypt(&path, Some(&password), &unpack(), &Progress::new()).unwrap();
    assert!(outcome.encrypted);
    let files = hashes(&dir.path().join("v1_decrypted"));
    assert!(files.contains_key("snapshot.json"));
    assert_tree(&prefixed(&files, "homeassistant/"), &manifest()["tree"]);
}

#[test]
fn plain_backup_needs_no_key() {
    let (dir, path) = stage("plain.tar");
    assert_eq!(check_key(&path, "anything").unwrap().status, KeyStatus::NotNeeded);
    let outcome = decrypt(&path, None, &unpack(), &Progress::new()).unwrap();
    assert!(!outcome.encrypted);
    let files = hashes(&dir.path().join("plain_decrypted"));
    assert_tree(&prefixed(&files, "homeassistant/"), &manifest()["tree"]);
}

#[test]
fn single_encrypted_member_extracts_flat() {
    let (dir, path) = stage("single_v3.tar.gz");
    let info = inspect(&path).unwrap();
    assert_eq!(info.layout, Layout::Single);
    assert_eq!(info.encryption, Encryption::V3);
    decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap();
    let files = hashes(&dir.path().join("single_v3_decrypted"));
    assert_tree(&files, &manifest()["bigTree"]);
}

#[test]
fn wrong_key_writes_nothing() {
    let (dir, path) = stage("v3.tar");
    let error = decrypt(&path, Some("AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG"), &unpack(), &Progress::new()).unwrap_err();
    assert!(matches!(error, Error::WrongKey), "{error:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    let (dir, path) = stage("v2.tar");
    let error = decrypt(&path, Some("nope"), &unpack(), &Progress::new()).unwrap_err();
    assert!(matches!(error, Error::WrongKey), "{error:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn missing_key_is_reported() {
    let (_dir, path) = stage("v3.tar");
    let error = decrypt(&path, None, &unpack(), &Progress::new()).unwrap_err();
    assert!(matches!(error, Error::KeyRequired), "{error:?}");
    let error = decrypt(&path, Some(""), &unpack(), &Progress::new()).unwrap_err();
    assert!(matches!(error, Error::KeyRequired), "{error:?}");
}

#[test]
fn sloppy_key_is_normalized() {
    let (dir, path) = stage("v3.tar");
    let sloppy = format!("  {}\n", key().to_lowercase().replace('-', " "));
    let check = check_key(&path, &sloppy).unwrap();
    assert_eq!(check.status, KeyStatus::Valid);
    assert!(check.normalized);
    let outcome = decrypt(&path, Some(&sloppy), &unpack(), &Progress::new()).unwrap();
    assert!(outcome.key_normalized);
    assert!(dir.path().join("v3_decrypted").is_dir());
}

#[test]
fn key_from_emergency_kit_text() {
    let (_dir, path) = stage("v2.tar");
    let kit = format!("Home Assistant backup emergency kit\n\nEncryption key\n{}\n\nMore info\n", key());
    assert_eq!(check_key(&path, &kit).unwrap().status, KeyStatus::Valid);
}

#[test]
fn check_key_statuses() {
    let (_dir, path) = stage("v3.tar");
    assert_eq!(check_key(&path, &key()).unwrap().status, KeyStatus::Valid);
    assert_eq!(check_key(&path, "wrong").unwrap().status, KeyStatus::Invalid);
    assert_eq!(check_key(&path, "   ").unwrap().status, KeyStatus::Empty);
}

#[test]
fn inspect_reads_metadata() {
    let (dir, path) = stage("v3.tar");
    let info = inspect(&path).unwrap();
    assert_eq!(info.layout, Layout::Archive);
    assert_eq!(info.encryption, Encryption::V3);
    let meta = info.meta.unwrap();
    assert_eq!(meta.name.as_deref(), Some("Automatic backup 2026.11.3"));
    assert_eq!(meta.homeassistant.as_deref(), Some("2026.11.3"));
    assert_eq!(meta.protected, Some(true));
    let titles: Vec<_> = info.members.iter().map(|m| (m.name.as_str(), m.title.as_deref(), m.encryption)).collect();
    assert!(titles.contains(&("homeassistant.tar.gz", Some("Home Assistant"), Encryption::V3)));
    assert!(titles.contains(&("core_mosquitto.tar.gz", Some("Mosquitto broker"), Encryption::V3)));
    assert!(titles.contains(&("share.tar.gz", Some("share"), Encryption::V3)));
    assert!(titles.contains(&("backup.json", None, Encryption::None)));
    assert_eq!(Path::new(&info.output_dir), dir.path().join("v3_decrypted"));

    let (_dir, v1) = stage("v1.tar");
    let info = inspect(&v1).unwrap();
    assert_eq!(info.encryption, Encryption::V1);
    assert!(info.meta.is_some());
}

fn member_offset(path: &Path, name: &str) -> (u64, u64) {
    let mut archive = tar::Archive::new(fs::File::open(path).unwrap());
    for entry in archive.entries().unwrap() {
        let entry = entry.unwrap();
        if entry.path().unwrap().to_string_lossy().ends_with(name) {
            return (entry.raw_file_position(), entry.size());
        }
    }
    panic!("no member {name}");
}

#[test]
fn tampered_ciphertext_is_rejected() {
    for fixture in ["v3.tar", "v2.tar"] {
        let (dir, path) = stage(fixture);
        let (offset, size) = member_offset(&path, "homeassistant.tar.gz");
        let mut bytes = fs::read(&path).unwrap();
        let target = (offset + size / 2) as usize;
        bytes[target] ^= 0x55;
        fs::write(&path, bytes).unwrap();
        let error = decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap_err();
        assert!(matches!(error, Error::Corrupted(_)), "{fixture}: {error:?}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{fixture}: output left behind");
    }
}

#[test]
fn truncated_backup_is_rejected() {
    let (dir, path) = stage("v3.tar");
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() * 3 / 5]).unwrap();
    let error = decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap_err();
    assert!(matches!(error, Error::Corrupted(_)), "{error:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn cancel_removes_output() {
    let (dir, path) = stage("v3.tar");
    let progress = Progress::new();
    progress.cancel();
    let error = decrypt(&path, Some(&key()), &unpack(), &progress).unwrap_err();
    assert!(matches!(error, Error::Cancelled), "{error:?}");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn output_in_another_folder() {
    let (dir, path) = stage("v2.tar");
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let options = DecryptOptions { unpack: true, output_parent: Some(elsewhere.clone()) };
    assert_eq!(habackup::output_dir_in(&path, Some(&elsewhere)), elsewhere.join("v2_decrypted"));
    let outcome = decrypt(&path, Some(&key()), &options, &Progress::new()).unwrap();
    assert_eq!(Path::new(&outcome.output_dir), elsewhere.join("v2_decrypted"));
    assert!(elsewhere.join("v2_decrypted").join("homeassistant").join("data").join("configuration.yaml").is_file());
    assert!(!dir.path().join("v2_decrypted").exists());

    let missing = DecryptOptions { unpack: true, output_parent: Some(dir.path().join("missing")) };
    let error = decrypt(&path, Some(&key()), &missing, &Progress::new()).unwrap_err();
    assert_eq!(error.code(), "write", "{error:?}");
    assert!(!dir.path().join("missing").exists());
}

#[test]
fn second_run_gets_numbered_folder() {
    let (dir, path) = stage("v2.tar");
    decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap();
    let second = decrypt(&path, Some(&key()), &unpack(), &Progress::new()).unwrap();
    assert_eq!(Path::new(&second.output_dir), dir.path().join("v2_decrypted (2)"));
}

#[test]
fn not_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.jpg");
    fs::write(&path, vec![0xffu8; 4096]).unwrap();
    assert!(matches!(inspect(&path), Err(Error::NotBackup)));
    assert!(matches!(decrypt(&path, Some("x"), &unpack(), &Progress::new()), Err(Error::NotBackup)));
    assert!(matches!(inspect(&dir.path().join("missing.tar")), Err(Error::NotFound)));
}

/// A plain backup whose `homeassistant.tar.gz` holds `count` small files in a few folders.
fn many_files_backup(dir: &Path, count: usize) -> PathBuf {
    let mut inner = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for index in 0..count {
        let body = format!("file {index}\n").repeat(index % 7 + 1);
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(1_764_218_700);
        header.set_entry_type(tar::EntryType::Regular);
        let name = format!("data/www/icons/set{}/icon-{index}.svg", index % 20);
        inner.append_data(&mut header, name, body.as_bytes()).unwrap();
    }
    let mut header = tar::Header::new_gnu();
    header.set_size(0);
    header.set_mode(0o755);
    header.set_entry_type(tar::EntryType::Directory);
    inner.append_data(&mut header, "data/www/empty/", &[][..]).unwrap();
    let inner = inner.into_inner().unwrap().finish().unwrap();
    let path = dir.join("many.tar");
    let mut outer = tar::Builder::new(fs::File::create(&path).unwrap());
    for (name, data) in [("./backup.json", br#"{"name":"many","protected":false}"#.to_vec()), ("./homeassistant.tar.gz", inner)] {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        outer.append_data(&mut header, name, &data[..]).unwrap();
    }
    outer.finish().unwrap();
    path
}

#[test]
fn many_small_files() {
    const COUNT: usize = 6000;
    let dir = tempfile::tempdir().unwrap();
    let path = many_files_backup(dir.path(), COUNT);
    let started = std::time::Instant::now();
    let progress = Progress::new();
    let outcome = decrypt(&path, None, &unpack(), &progress).unwrap();
    eprintln!("{COUNT} files in {:?}", started.elapsed());
    assert_eq!(outcome.stats.files, COUNT as u64 + 1);
    assert_eq!(progress.snapshot().files, COUNT as u64 + 1);
    let icons = dir.path().join("many_decrypted").join("homeassistant").join("data").join("www").join("icons");
    for index in [0, 1, 999, COUNT - 1] {
        let file = icons.join(format!("set{}", index % 20)).join(format!("icon-{index}.svg"));
        assert_eq!(fs::read_to_string(&file).unwrap(), format!("file {index}\n").repeat(index % 7 + 1));
        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(modified, std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_764_218_700));
    }
    let written: usize = fs::read_dir(&icons).unwrap().map(|d| fs::read_dir(d.unwrap().path()).unwrap().count()).sum();
    assert_eq!(written, COUNT);
    let empty = icons.parent().unwrap().join("empty");
    assert!(empty.is_dir() && fs::read_dir(&empty).unwrap().count() == 0, "empty folder from the archive is missing");
}

#[test]
fn cancel_while_writing_removes_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = many_files_backup(dir.path(), 20_000);
    let progress = Progress::new();
    let result = std::thread::scope(|scope| {
        let job = scope.spawn(|| decrypt(&path, None, &unpack(), &progress));
        while progress.snapshot().files < 200 && !job.is_finished() {
            std::thread::yield_now();
        }
        progress.cancel();
        job.join().unwrap()
    });
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, vec![std::ffi::OsString::from("many.tar")]);
}

/// Outer tar with the given members, inner archives built by the caller.
fn plain_backup(dir: &Path, name: &str, members: &[(&str, Vec<u8>)]) -> PathBuf {
    let path = dir.join(name);
    let mut outer = tar::Builder::new(fs::File::create(&path).unwrap());
    for (member, data) in members {
        let mut header = tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        outer.append_data(&mut header, member, &data[..]).unwrap();
    }
    outer.finish().unwrap();
    path
}

#[test]
fn odd_members_and_link_spellings() {
    let dir = tempfile::tempdir().unwrap();
    let mut inner = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut header = tar::Header::new_gnu();
    header.set_size(6);
    header.set_mode(0o644);
    inner.append_data(&mut header, "./data/a.txt", &b"hello\n"[..]).unwrap();
    // The link target is spelled without the "./" the file was stored with.
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Link);
    link.set_size(0);
    inner.append_link(&mut link, "./data/b.txt", "data/a.txt").unwrap();
    let inner = inner.into_inner().unwrap().finish().unwrap();
    let path = plain_backup(
        dir.path(),
        "odd.tar",
        &[
            ("./backup.json", br#"{"name":"odd"}"#.to_vec()),
            // Named like an archive but far too short to be one, encrypted or not.
            ("./tiny.tar.gz", b"not much".to_vec()),
            ("./homeassistant.tar.gz", inner),
        ],
    );
    let info = inspect(&path).unwrap();
    assert_eq!(info.encryption, Encryption::None);
    let outcome = decrypt(&path, None, &unpack(), &Progress::new()).unwrap();
    let out = dir.path().join("odd_decrypted");
    assert_eq!(fs::read(out.join("tiny.tar.gz")).unwrap(), b"not much");
    assert!(outcome.warnings.iter().any(|w| w.code == "not_archive" && w.member == "tiny.tar.gz"));
    assert_eq!(fs::read_to_string(out.join("homeassistant").join("data").join("b.txt")).unwrap(), "hello\n");
}

#[test]
fn folder_named_like_a_file_moves_aside() {
    let dir = tempfile::tempdir().unwrap();
    let mut inner = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut add = |name: &str, body: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        inner.append_data(&mut header, name, body).unwrap();
    };
    // Distinct on Linux, the same name on Windows.
    add("data/Notes", b"a file\n");
    add("data/notes/a.txt", b"a\n");
    add("data/notes/sub/b.txt", b"b\n");
    let inner = inner.into_inner().unwrap().finish().unwrap();
    let path = plain_backup(dir.path(), "clash.tar", &[("./homeassistant.tar.gz", inner)]);
    let outcome = decrypt(&path, None, &unpack(), &Progress::new()).unwrap();
    let data = dir.path().join("clash_decrypted").join("homeassistant").join("data");
    assert_eq!(fs::read_to_string(data.join("Notes")).unwrap(), "a file\n");
    assert_eq!(fs::read_to_string(data.join("notes (2)").join("a.txt")).unwrap(), "a\n");
    assert_eq!(fs::read_to_string(data.join("notes (2)").join("sub").join("b.txt")).unwrap(), "b\n");
    assert!(outcome.stats.renamed >= 1);
}

#[test]
fn a_folder_is_not_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(inspect(dir.path()), Err(Error::NotBackup)));
    assert!(matches!(decrypt(dir.path(), None, &unpack(), &Progress::new()), Err(Error::NotBackup)));
}
