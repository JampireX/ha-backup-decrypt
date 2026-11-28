//! Backup-level operations: inspect, check a key, decrypt into a folder.

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde::Serialize;
use serde_json::Value;
use tar::EntryType;

use crate::extract::{self, Stats, Writer, safe_relative};
use crate::pipe;
use crate::securetar::{self, Encryption, Keyring};
use crate::{Error, Progress};

const HEAD_SIZE: usize = 512;
const META_MAX: u64 = 16 * 1024 * 1024;
const READ_BUF: usize = 1024 * 1024;
const OUTPUT_SUFFIX: &str = "_decrypted";
const META_NAMES: [&str; 2] = ["backup.json", "snapshot.json"];

/// How the chosen file is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Outer tar with `backup.json` and inner archives: a regular backup.
    Archive,
    /// One inner archive on its own (e.g. `homeassistant.tar.gz` taken out of a backup).
    Single,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub name: String,
    pub size: u64,
    /// An inner archive (`.tar.gz`/`.tar`) rather than a plain file.
    pub archive: bool,
    pub encryption: Encryption,
    /// Human name from `backup.json` (add-on name, folder), when known.
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Addon {
    pub slug: String,
    pub name: Option<String>,
    pub version: Option<String>,
}

/// The interesting parts of `backup.json`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meta {
    pub name: Option<String>,
    pub date: Option<String>,
    pub kind: Option<String>,
    pub homeassistant: Option<String>,
    pub supervisor: Option<String>,
    pub protected: Option<bool>,
    pub compressed: Option<bool>,
    pub addons: Vec<Addon>,
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub path: String,
    pub file_name: String,
    pub size: u64,
    pub layout: Layout,
    /// Strongest encryption found among members.
    pub encryption: Encryption,
    pub meta: Option<Meta>,
    pub members: Vec<Member>,
    /// Folder that a decryption started now would create.
    pub output_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyStatus {
    NotNeeded,
    Valid,
    Invalid,
    Empty,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    pub status: KeyStatus,
    /// The key matched only after normalising (spaces, case, dashes).
    pub normalized: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DecryptOptions {
    /// Extract inner archives into folders instead of saving decrypted `.tar.gz` files.
    pub unpack: bool,
    /// Folder in which `<backup name>_decrypted` is created; by default the backup's own folder.
    pub output_parent: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    pub code: &'static str,
    pub member: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub output_dir: String,
    pub stats: Stats,
    pub archives: u32,
    pub encrypted: bool,
    pub key_normalized: bool,
    pub warnings: Vec<Warning>,
}

fn rank(encryption: Encryption) -> u8 {
    match encryption {
        Encryption::None => 0,
        Encryption::V1 => 1,
        Encryption::V2 => 2,
        Encryption::V3 => 3,
    }
}

/// Name without `.tar.gz`, `.tgz` or `.tar`, if it has one of those.
pub fn archive_stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    [".tar.gz", ".tgz", ".tar"]
        .iter()
        .find(|ext| lower.ends_with(*ext) && lower.len() > ext.len())
        .map(|ext| &name[..name.len() - ext.len()])
}

/// `<name>_decrypted` next to the backup, `(2)`, `(3)`... if taken.
pub fn default_output_dir(path: &Path) -> PathBuf {
    output_dir_in(path, None)
}

/// `<name>_decrypted` (or `… (2)`, `… (3)` if taken) inside `parent`, by default the backup's folder.
pub fn output_dir_in(path: &Path, parent: Option<&Path>) -> PathBuf {
    let parent = parent.map(Path::to_path_buf).or_else(|| path.parent().map(Path::to_path_buf)).unwrap_or_default();
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "backup".into());
    let stem = archive_stem(&file_name)
        .map(str::to_string)
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or(file_name);
    unique_dir(&parent.join(format!("{stem}{OUTPUT_SUFFIX}")))
}

fn unique_dir(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (2..).map(|n| path.with_file_name(format!("{name} ({n})"))).find(|p| !p.exists()).unwrap()
}

fn read_head<R: Read>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(HEAD_SIZE);
    reader.take(HEAD_SIZE as u64).read_to_end(&mut head)?;
    Ok(head)
}

fn layout_of(file: &mut File, path: &Path) -> Result<(Layout, Vec<u8>), Error> {
    let head = read_head(file).map_err(|e| Error::Read { path: path.to_path_buf(), source: e })?;
    file.seek(SeekFrom::Start(0)).map_err(|e| Error::Read { path: path.to_path_buf(), source: e })?;
    if securetar::is_tar(&head) {
        Ok((Layout::Archive, head))
    } else {
        Ok((Layout::Single, head))
    }
}

/// Top-level member name, `None` for entries inside folders.
fn top_level_name(raw: &[u8]) -> Option<String> {
    let (relative, _) = safe_relative(raw)?;
    let mut parts = relative.components();
    let first = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some(first.as_os_str().to_string_lossy().into_owned())
}

fn is_regular(kind: EntryType) -> bool {
    matches!(kind, EntryType::Regular | EntryType::Continuous)
}

fn string_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut current = value;
    for key in path {
        current = current.get(key)?;
    }
    match current {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn parse_meta(json: &Value) -> Meta {
    let addons = json
        .get("addons")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| match item {
                    Value::String(slug) => Some(Addon { slug: slug.clone(), ..Addon::default() }),
                    Value::Object(_) => Some(Addon {
                        slug: string_at(item, &["slug"])?,
                        name: string_at(item, &["name"]),
                        version: string_at(item, &["version"]),
                    }),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let folders = json
        .get("folders")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let homeassistant = string_at(json, &["homeassistant", "version"]).or_else(|| string_at(json, &["homeassistant"]));
    Meta {
        name: string_at(json, &["name"]),
        date: string_at(json, &["date"]),
        kind: string_at(json, &["type"]),
        homeassistant,
        supervisor: string_at(json, &["supervisor_version"]),
        protected: json.get("protected").and_then(Value::as_bool),
        compressed: json.get("compressed").and_then(Value::as_bool),
        addons,
        folders,
    }
}

/// Supervisor names folder archives after the folder with `/` replaced by `_`.
fn member_title(meta: &Meta, stem: &str) -> Option<String> {
    if stem == "homeassistant" {
        return Some("Home Assistant".into());
    }
    if let Some(addon) = meta.addons.iter().find(|addon| addon.slug == stem) {
        return addon.name.clone();
    }
    meta.folders.iter().find(|folder| folder.replace('/', "_") == stem).cloned()
}

/// Reads what the backup is made of without decrypting anything.
pub fn inspect(path: &Path) -> Result<Inspection, Error> {
    let mut file = extract::open_input(path)?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (layout, head) = layout_of(&mut file, path)?;
    let mut members = Vec::new();
    let mut meta = None;
    match layout {
        Layout::Single => {
            ensure_single_archive(path, &head)?;
            let encryption = securetar::classify(&head);
            members.push(Member { name: file_name.clone(), size, archive: true, encryption, title: None });
        }
        Layout::Archive => {
            let mut archive = tar::Archive::new(BufReader::new(file));
            let entries = archive.entries_with_seek().map_err(Error::from_read)?;
            for entry in entries {
                let mut entry = entry.map_err(Error::from_read)?;
                if !is_regular(entry.header().entry_type()) {
                    continue;
                }
                let raw = entry.path_bytes().into_owned();
                let Some(name) = top_level_name(&raw) else {
                    continue;
                };
                let member_size = entry.size();
                if META_NAMES.contains(&name.as_str()) && member_size <= META_MAX {
                    let mut text = Vec::new();
                    entry.read_to_end(&mut text).map_err(Error::from_read)?;
                    if let Ok(json) = serde_json::from_slice::<Value>(&text) {
                        meta = Some(parse_meta(&json));
                    }
                    members.push(Member { name, size: member_size, archive: false, encryption: Encryption::None, title: None });
                    continue;
                }
                let head = read_head(&mut entry).map_err(Error::from_read)?;
                let archive_like = archive_stem(&name).is_some();
                let encryption = if archive_like || securetar::has_magic(&head) {
                    securetar::classify(&head)
                } else {
                    Encryption::None
                };
                members.push(Member { name, size: member_size, archive: archive_like || encryption.is_encrypted(), encryption, title: None });
            }
        }
    }
    if let Some(meta) = &meta {
        for member in members.iter_mut().filter(|m| m.archive) {
            if let Some(stem) = archive_stem(&member.name) {
                member.title = member_title(meta, stem);
            }
        }
    }
    let encryption = members.iter().map(|m| m.encryption).max_by_key(|e| rank(*e)).unwrap_or(Encryption::None);
    Ok(Inspection {
        path: path.to_string_lossy().into_owned(),
        file_name,
        size,
        layout,
        encryption,
        meta,
        members,
        output_dir: default_output_dir(path).to_string_lossy().into_owned(),
    })
}

/// A lone file is accepted when it is SecureTar, gzip, or at least named like an archive
/// (v1 files have no magic, so the name is all there is to go on).
fn ensure_single_archive(path: &Path, head: &[u8]) -> Result<(), Error> {
    let named_like_archive = path.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| archive_stem(&n).is_some());
    if securetar::classify(head) == Encryption::V1 && !named_like_archive {
        return Err(Error::NotBackup);
    }
    Ok(())
}

/// Resolves the password on the first encrypted member. `Ok(false)` when nothing is encrypted.
fn resolve_key(path: &Path, keyring: &mut Keyring) -> Result<bool, Error> {
    let mut file = extract::open_input(path)?;
    let (layout, head) = layout_of(&mut file, path)?;
    if layout == Layout::Single {
        ensure_single_archive(path, &head)?;
        let size = file.metadata().map(|m| m.len()).ok();
        let (_, encryption) = securetar::open(BufReader::new(file), size, keyring)?;
        return Ok(encryption.is_encrypted());
    }
    let mut archive = tar::Archive::new(BufReader::new(file));
    for entry in archive.entries_with_seek().map_err(Error::from_read)? {
        let mut entry = entry.map_err(Error::from_read)?;
        if !is_regular(entry.header().entry_type()) {
            continue;
        }
        let Some(name) = top_level_name(&entry.path_bytes()) else {
            continue;
        };
        let size = entry.size();
        let head = read_head(&mut entry).map_err(Error::from_read)?;
        let candidate = archive_stem(&name).is_some() || securetar::has_magic(&head);
        if !candidate || securetar::classify(&head) == Encryption::None {
            continue;
        }
        securetar::open(Cursor::new(head).chain(entry), Some(size), keyring)?;
        return Ok(true);
    }
    Ok(false)
}

/// Checks a key against the backup without writing anything.
pub fn check_key(path: &Path, key: &str) -> Result<KeyCheck, Error> {
    let mut keyring = Keyring::new(Some(key));
    match resolve_key(path, &mut keyring) {
        Ok(false) => Ok(KeyCheck { status: KeyStatus::NotNeeded, normalized: false }),
        Ok(true) => Ok(KeyCheck { status: KeyStatus::Valid, normalized: keyring.normalized() }),
        Err(Error::WrongKey) => Ok(KeyCheck { status: KeyStatus::Invalid, normalized: false }),
        Err(Error::KeyRequired) => Ok(KeyCheck { status: KeyStatus::Empty, normalized: false }),
        Err(error) => Err(error),
    }
}

/// Counts bytes read from the backup and stops the job on cancel.
struct Counting<'a, R> {
    inner: R,
    progress: &'a Progress,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.progress.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let read = self.inner.read(buf)?;
        self.progress.add_read(read as u64);
        Ok(read)
    }
}

fn drain<R: Read>(reader: &mut R, progress: &Progress) -> Result<(), Error> {
    io::copy(reader, &mut io::sink()).map(|_| ()).map_err(|e| progress.read_failure(e))
}

/// gzip decompression that, at the end of the gzip stream, also reads its source to the end:
/// the source may still have to check something (the final block of an encrypted stream).
struct Gunzip<R: Read> {
    gz: GzDecoder<R>,
    finished: bool,
}

impl<R: Read> Read for Gunzip<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.gz.read(buf)?;
        if read == 0 && !self.finished {
            self.finished = true;
            io::copy(self.gz.get_mut(), &mut io::sink())?;
        }
        Ok(read)
    }
}

/// A regular file of the outer tar, located by offset so it can be read on any thread.
struct OuterMember {
    raw_path: Vec<u8>,
    offset: u64,
    size: u64,
    mtime: Option<u64>,
}

fn outer_members(path: &Path) -> Result<Vec<OuterMember>, Error> {
    let file = extract::open_input(path)?;
    let mut archive = tar::Archive::new(BufReader::new(file));
    let mut members = Vec::new();
    for entry in archive.entries_with_seek().map_err(Error::from_read)? {
        let entry = entry.map_err(Error::from_read)?;
        if is_regular(entry.header().entry_type()) {
            members.push(OuterMember {
                raw_path: entry.path_bytes().into_owned(),
                offset: entry.raw_file_position(),
                size: entry.size(),
                mtime: entry.header().mtime().ok(),
            });
        }
    }
    Ok(members)
}

struct Job<'scope, 'env> {
    scope: &'scope std::thread::Scope<'scope, 'env>,
    path: &'env Path,
    options: &'env DecryptOptions,
    keyring: Keyring,
    progress: &'env Progress,
    writer: Writer<'env>,
    archives: u32,
    encrypted: bool,
    warnings: Vec<Warning>,
}

impl<'scope, 'env> Job<'scope, 'env> {
    /// Bytes `offset..offset + size` of the backup, on an own file handle (sendable to a thread).
    fn section(&self, offset: u64, size: u64) -> Result<Counting<'env, io::Take<BufReader<File>>>, Error> {
        let mut file = extract::open_input(self.path)?;
        file.seek(SeekFrom::Start(offset)).map_err(|e| Error::Read { path: self.path.to_path_buf(), source: e })?;
        let inner = BufReader::with_capacity(READ_BUF, file).take(size);
        Ok(Counting { inner, progress: self.progress })
    }

    /// Decrypts one inner archive. `dir` is where its folder or file goes; `flat` puts the
    /// extracted contents straight into `dir` (single-file input).
    ///
    /// Stages: file reading + decryption on one thread, gzip on another, tar parsing here,
    /// file writing on the writer pool.
    fn inner<R: Read + Send + 'scope>(&mut self, reader: R, size: u64, name: &str, dir: &Path, flat: bool) -> Result<(), Error> {
        let progress = self.progress;
        let (plain, encryption) = securetar::open(reader, Some(size), &mut self.keyring)?;
        self.archives += 1;
        self.encrypted |= encryption.is_encrypted();
        let mut plain = pipe::spawn(self.scope, plain);
        let (file_name, renamed) = extract::sanitize_component(name);
        if !self.options.unpack {
            self.writer.file(&mut plain, &dir.join(&file_name), renamed, None, None)?;
            return Ok(());
        }
        let head = read_head(&mut plain).map_err(|e| progress.read_failure(e))?;
        let mut source = Cursor::new(head.clone()).chain(plain);
        if !securetar::is_gzip(&head) && !securetar::is_tar(&head) {
            self.writer.file(&mut source, &dir.join(&file_name), renamed, None, None)?;
            self.warnings.push(Warning { code: "not_archive", member: name.to_string() });
            return Ok(());
        }
        let target = if flat {
            dir.to_path_buf()
        } else {
            let stem = archive_stem(&file_name).unwrap_or(&file_name).to_string();
            self.writer.new_dir(&dir.join(stem))?
        };
        if securetar::is_gzip(&head) {
            let mut tar_stream = pipe::spawn(self.scope, Gunzip { gz: GzDecoder::new(source), finished: false });
            extract::extract_tar(&mut tar_stream, &target, &mut self.writer)?;
            drain(&mut tar_stream, progress)
        } else {
            extract::extract_tar(&mut source, &target, &mut self.writer)?;
            drain(&mut source, progress)
        }
    }

    fn archive(&mut self, work: &Path) -> Result<(), Error> {
        let progress = self.progress;
        for member in outer_members(self.path)? {
            progress.check_cancel()?;
            let Some((relative, renamed)) = safe_relative(&member.raw_path) else {
                continue;
            };
            let Some(name) = relative.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            progress.set_member(&name);
            let mut reader = self.section(member.offset, member.size)?;
            let head = read_head(&mut reader).map_err(|e| progress.read_failure(e))?;
            let source = Cursor::new(head.clone()).chain(reader);
            let top = relative.components().count() == 1;
            let original = String::from_utf8_lossy(&member.raw_path);
            let original_name = original.rsplit('/').next().unwrap_or(&name).to_string();
            if top && (archive_stem(&name).is_some() || securetar::has_magic(&head)) {
                self.inner(source, member.size, &original_name, work, false)?;
            } else {
                let mut source = source;
                let target = work.join(&relative);
                self.writer.file(&mut source, &target, renamed, Some(member.size), member.mtime)?;
            }
        }
        Ok(())
    }

    fn single(&mut self, size: u64, name: &str, work: &Path) -> Result<(), Error> {
        self.progress.set_member(name);
        let reader = self.section(0, size)?;
        self.inner(reader, size, name, work, true)
    }
}

/// Removes the output of a failed job; if that is impossible, says where it was left.
fn cleanup(dir: &Path, error: Error) -> Error {
    if extract::remove_dir(dir) {
        error
    } else {
        Error::LeftOver { error: Box::new(error), path: dir.to_path_buf() }
    }
}

/// Decrypts the backup into a new folder next to it (or `options.output_dir`).
///
/// Files are written straight into the final folder: nothing is renamed or overwritten, so
/// network shares that only allow creating files work too. If the job fails or is cancelled,
/// the folder is deleted again ([`Error::LeftOver`] when even that is not allowed).
pub fn decrypt(path: &Path, key: Option<&str>, options: &DecryptOptions, progress: &Progress) -> Result<Outcome, Error> {
    let mut keyring = Keyring::new(key.filter(|k| !k.is_empty()));
    resolve_key(path, &mut keyring)?;
    let mut file = extract::open_input(path)?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    progress.set_total(size);
    let (layout, _) = layout_of(&mut file, path)?;
    drop(file);
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(parent) = &options.output_parent
        && !parent.is_dir()
    {
        let error = io::Error::new(io::ErrorKind::NotFound, "the output folder does not exist");
        return Err(Error::Write { path: parent.clone(), source: error });
    }
    let output = output_dir_in(path, options.output_parent.as_deref());

    // Every thread of the job lives in this scope: when it returns, nothing writes any more,
    // so a failed job's folder can be removed safely.
    let result = std::thread::scope(|scope| {
        let mut job = Job {
            scope,
            path,
            options,
            keyring,
            progress,
            writer: Writer::new(scope, progress, &output),
            archives: 0,
            encrypted: false,
            warnings: Vec::new(),
        };
        job.writer.new_dir(&output)?;
        match layout {
            Layout::Archive => job.archive(&output)?,
            Layout::Single => job.single(size, &file_name, &output)?,
        }
        let Job { writer, keyring, archives, encrypted, warnings, .. } = job;
        let stats = writer.finish()?;
        Ok::<_, Error>((stats, archives, encrypted, keyring.normalized(), warnings))
    });
    let (stats, archives, encrypted, key_normalized, warnings) = result.map_err(|error| cleanup(&output, error))?;
    progress.finish();
    Ok(Outcome {
        output_dir: output.to_string_lossy().into_owned(),
        stats,
        archives,
        encrypted,
        key_normalized,
        warnings,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn cleanup_reports_undeletable_output() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("x_decrypted");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("a.txt"), b"a").unwrap();
        // A folder whose entries cannot be deleted, like a create-only network share.
        fs::set_permissions(&output, fs::Permissions::from_mode(0o555)).unwrap();
        let removable = fs::remove_file(output.join("a.txt")).is_ok();
        if !removable {
            let error = cleanup(&output, Error::Cancelled);
            assert_eq!(error.code(), "cancelled");
            assert!(matches!(&error, Error::LeftOver { path, .. } if *path == output));
            assert!(error.detail().unwrap().contains("Partially written files remain"));
        }
        fs::set_permissions(&output, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(cleanup(&output, Error::Cancelled), Error::Cancelled));
        assert!(!output.exists());
    }
}
