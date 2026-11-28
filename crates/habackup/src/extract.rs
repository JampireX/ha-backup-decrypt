//! Writing archive contents to disk with names Windows accepts, on a pool of writer threads.
//!
//! Backups come from Linux: names may contain `:` or `?`, end with a dot, be reserved
//! device names (`con`, `aux`, ...), differ only in case, or be symlinks. Every entry is
//! mapped to a safe relative path inside the destination; nothing is written outside it.
//!
//! A Home Assistant config holds thousands of small files, and on Windows creating a file
//! costs far more than writing it (NTFS metadata, antivirus scan on close). The reading
//! thread therefore only decides names and hands small files, already in memory, to a pool
//! of writers; large files are streamed by the reading thread itself. Names are reserved in
//! memory ([`Writer`] claims) because queued files are not on disk yet.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::Scope;
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use tar::EntryType;

use crate::{Error, Progress};

const COPY_BUF: usize = 256 * 1024;
/// Files up to this size are read into memory and written by the pool.
const SMALL_FILE_MAX: u64 = 4 * 1024 * 1024;
/// Memory held by queued and running write jobs.
const QUEUE_BYTES: u64 = 128 * 1024 * 1024;
/// Per-job bookkeeping counted against the queue budget, so empty files cannot pile up.
const JOB_COST: u64 = 4096;
const REMOVE_ATTEMPTS: u32 = 4;
const REMOVE_RETRY: Duration = Duration::from_millis(300);
const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// What happened while writing files, summed over the whole job.
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    /// Names changed to be valid on Windows or to avoid a collision.
    pub renamed: u64,
    /// Symlinks are not created (they need admin rights on Windows).
    pub symlinks: u64,
    /// Devices, fifos and entries with unsafe paths.
    pub skipped: u64,
}

/// Makes one path component valid on Windows. Returns the name and whether it changed.
pub fn sanitize_component(name: &str) -> (String, bool) {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    let trimmed_len = out.trim_end_matches([' ', '.']).len();
    if trimmed_len < out.len() {
        let tail = out.len() - trimmed_len;
        out.truncate(trimmed_len);
        out.push_str(&"_".repeat(tail));
    }
    let stem = out.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = RESERVED.contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        out.insert(0, '_');
    }
    if out.is_empty() {
        out.push('_');
    }
    let changed = out != name;
    (out, changed)
}

/// Splits an archive path into safe components. `None` for paths that try to leave the
/// destination (`..`). Leading `/` and `./` are dropped.
pub fn safe_relative(raw: &[u8]) -> Option<(PathBuf, bool)> {
    let text = String::from_utf8_lossy(raw);
    let mut path = PathBuf::new();
    let mut changed = matches!(text, std::borrow::Cow::Owned(_));
    for part in text.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return None,
            part => {
                let (clean, renamed) = sanitize_component(part);
                changed |= renamed;
                path.push(clean);
            }
        }
    }
    Some((path, changed))
}

/// First of `path`, `name (2).ext`, `name (3).ext`, ... for which `taken` is false.
fn next_free(path: &Path, taken: impl Fn(&Path) -> bool) -> PathBuf {
    if !taken(path) {
        return path.to_path_buf();
    }
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = match file_name.find('.') {
        Some(0) | None => (file_name.as_str(), ""),
        Some(dot) => file_name.split_at(dot),
    };
    (2..)
        .map(|n| path.with_file_name(format!("{stem} ({n}){ext}")))
        .find(|candidate| !taken(candidate))
        .unwrap()
}

/// `name (2).ext`, `name (3).ext`, ... next to `path`, first that does not exist.
pub fn unique_path(path: &Path) -> PathBuf {
    next_free(path, Path::exists)
}

fn write_error(path: &Path, error: io::Error) -> Error {
    Error::Write { path: path.to_path_buf(), source: error }
}

fn set_mtime(file: &File, mtime: Option<u64>) {
    if let Some(mtime) = mtime {
        let modified = UNIX_EPOCH + Duration::from_secs(mtime);
        let _ = file.set_times(fs::FileTimes::new().set_modified(modified));
    }
}

/// A small file waiting for a writer thread.
struct WriteJob {
    path: PathBuf,
    data: Vec<u8>,
    mtime: Option<u64>,
}

impl WriteJob {
    fn cost(&self) -> u64 {
        self.data.len() as u64 + JOB_COST
    }

    fn run(&self) -> Result<(), Error> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)
            .map_err(|e| write_error(&self.path, e))?;
        file.write_all(&self.data).map_err(|e| write_error(&self.path, e))?;
        // On the open handle: reopening just to set the time would cost a second create/scan.
        set_mtime(&file, self.mtime);
        Ok(())
    }
}

#[derive(Default)]
struct PoolState {
    queue: VecDeque<WriteJob>,
    /// Bytes of queued and running jobs.
    bytes: u64,
    /// Queued and running jobs.
    pending: usize,
    closed: bool,
    error: Option<Error>,
}

#[derive(Default)]
struct Pool {
    state: Mutex<PoolState>,
    /// Signals writers: a job was queued or the pool closed.
    work: Condvar,
    /// Signals the reader: a job finished.
    done: Condvar,
}

impl Pool {
    fn lock(&self) -> MutexGuard<'_, PoolState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn worker(&self, progress: &Progress) {
        loop {
            let job = {
                let mut state = self.lock();
                loop {
                    if let Some(job) = state.queue.pop_front() {
                        break job;
                    }
                    if state.closed {
                        return;
                    }
                    state = self.work.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            };
            let result = if progress.is_cancelled() {
                Err(Error::Cancelled)
            } else {
                catch_unwind(AssertUnwindSafe(|| job.run()))
                    .unwrap_or_else(|_| Err(Error::Internal("a writer thread crashed".into())))
            };
            if result.is_ok() {
                progress.add_written(job.data.len() as u64);
                progress.add_file();
            }
            let mut state = self.lock();
            state.bytes -= job.cost();
            state.pending -= 1;
            if let Err(error) = result
                && state.error.is_none()
            {
                state.error = Some(error);
            }
            drop(state);
            self.done.notify_all();
        }
    }
}

/// What a path inside the output is reserved for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    File,
    Dir,
}

/// Writes everything of one job: owns the writer pool, the name reservations and the stats.
/// Dropping it without [`Writer::finish`] abandons queued files (the output is deleted anyway).
pub struct Writer<'env> {
    pool: Arc<Pool>,
    progress: &'env Progress,
    claims: HashMap<String, Claim>,
    pub stats: Stats,
}

/// Writer threads: file creation waits on the disk and the antivirus, not the CPU, so more
/// threads than cores pay off.
fn writer_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_mul(2).clamp(4, 16)
}

/// Windows compares names case-insensitively; claims do the same on every system so the
/// result does not depend on where the backup was decrypted.
fn claim_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl<'env> Writer<'env> {
    pub fn new<'scope>(scope: &'scope Scope<'scope, 'env>, progress: &'env Progress) -> Self {
        let pool = Arc::new(Pool::default());
        for _ in 0..writer_threads() {
            let pool = pool.clone();
            scope.spawn(move || pool.worker(progress));
        }
        Writer { pool, progress, claims: HashMap::new(), stats: Stats::default() }
    }

    pub fn progress(&self) -> &'env Progress {
        self.progress
    }

    fn claim(&self, path: &Path) -> Option<Claim> {
        self.claims.get(&claim_key(path)).copied()
    }

    fn taken(&self, path: &Path) -> bool {
        self.claim(path).is_some() || path.exists()
    }

    /// Creates `path` and its parents unless already done.
    fn make_dir(&mut self, path: &Path) -> Result<(), Error> {
        if self.claim(path) == Some(Claim::Dir) {
            return Ok(());
        }
        for ancestor in path.ancestors().skip(1) {
            match self.claim(ancestor) {
                Some(Claim::Dir) => break,
                Some(Claim::File) => {
                    let error = io::Error::new(io::ErrorKind::AlreadyExists, "a file has this folder's name");
                    return Err(write_error(ancestor, error));
                }
                None => {}
            }
        }
        fs::create_dir_all(path).map_err(|e| write_error(path, e))?;
        self.claims.insert(claim_key(path), Claim::Dir);
        Ok(())
    }

    /// A directory from an archive; renamed only when a file already has its name.
    pub fn dir(&mut self, path: &Path) -> Result<PathBuf, Error> {
        let path = if self.claim(path) == Some(Claim::File) || path.is_file() {
            self.stats.renamed += 1;
            next_free(path, |p| self.taken(p))
        } else {
            path.to_path_buf()
        };
        self.make_dir(&path)?;
        self.stats.dirs += 1;
        Ok(path)
    }

    /// A new directory that must not merge with anything existing (`name (2)` if taken).
    pub fn new_dir(&mut self, path: &Path) -> Result<PathBuf, Error> {
        let path = next_free(path, |p| self.taken(p));
        self.make_dir(&path)?;
        Ok(path)
    }

    /// Reserves the path for a new file: creates its folder, avoids overwriting (duplicates,
    /// names differing only in case).
    fn place_file(&mut self, target: &Path, renamed: bool) -> Result<PathBuf, Error> {
        if let Some(parent) = target.parent() {
            self.make_dir(parent)?;
        }
        let path = next_free(target, |p| self.taken(p));
        if renamed || path != target {
            self.stats.renamed += 1;
        }
        self.claims.insert(claim_key(&path), Claim::File);
        Ok(path)
    }

    /// Returns the first failure of a writer thread, if any.
    fn check(&self) -> Result<(), Error> {
        match self.pool.lock().error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn submit(&mut self, job: WriteJob) -> Result<(), Error> {
        let cost = job.cost();
        let mut state = self.pool.lock();
        while state.error.is_none() && state.pending > 0 && state.bytes + cost > QUEUE_BYTES {
            state = self.pool.done.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        state.bytes += cost;
        state.pending += 1;
        state.queue.push_back(job);
        drop(state);
        self.pool.work.notify_one();
        Ok(())
    }

    /// Waits until every queued file is on disk.
    pub fn flush(&self) -> Result<(), Error> {
        let mut state = self.pool.lock();
        while state.error.is_none() && state.pending > 0 {
            state = self.pool.done.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        match state.error.take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Writes `reader` as a new file at `target` (or a free name next to it). `size` is the
    /// expected length when known: small files go to the pool, the rest is streamed here.
    pub fn file<R: Read>(
        &mut self,
        reader: &mut R,
        target: &Path,
        renamed: bool,
        size: Option<u64>,
        mtime: Option<u64>,
    ) -> Result<PathBuf, Error> {
        self.check()?;
        let path = self.place_file(target, renamed)?;
        match size {
            Some(size) if size <= SMALL_FILE_MAX => {
                let mut data = Vec::with_capacity(size as usize);
                reader.take(size).read_to_end(&mut data).map_err(|e| self.progress.read_failure(e))?;
                if (data.len() as u64) < size {
                    return Err(Error::Corrupted("the archive ends in the middle of a file".into()));
                }
                self.stats.files += 1;
                self.stats.bytes += size;
                self.submit(WriteJob { path: path.clone(), data, mtime })?;
            }
            _ => {
                let written = self.stream(reader, &path, mtime)?;
                self.stats.files += 1;
                self.stats.bytes += written;
                self.progress.add_file();
            }
        }
        Ok(path)
    }

    /// Copies `reader` into a new file on this thread. Read errors are damaged input, write
    /// errors are disk errors.
    fn stream<R: Read>(&self, reader: &mut R, path: &Path, mtime: Option<u64>) -> Result<u64, Error> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| write_error(path, e))?;
        let mut buf = vec![0u8; COPY_BUF];
        let mut total = 0u64;
        loop {
            let read = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(self.progress.read_failure(error)),
            };
            file.write_all(&buf[..read]).map_err(|e| write_error(path, e))?;
            total += read as u64;
            self.progress.add_written(read as u64);
        }
        set_mtime(&file, mtime);
        Ok(total)
    }

    /// A hard link: a copy of a file written earlier in the same archive.
    fn copy(&mut self, source: &Path, target: &Path, renamed: bool, mtime: Option<u64>) -> Result<PathBuf, Error> {
        self.flush()?;
        let path = self.place_file(target, renamed)?;
        let size = fs::copy(source, &path).map_err(|e| write_error(&path, e))?;
        if let Ok(file) = OpenOptions::new().write(true).open(&path) {
            set_mtime(&file, mtime);
        }
        self.progress.add_written(size);
        self.progress.add_file();
        self.stats.files += 1;
        self.stats.bytes += size;
        Ok(path)
    }

    /// Waits for the pool to write everything and returns the totals.
    pub fn finish(self) -> Result<Stats, Error> {
        self.flush()?;
        Ok(self.stats.clone())
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.lock();
        state.closed = true;
        let abandoned: Vec<WriteJob> = state.queue.drain(..).collect();
        state.bytes -= abandoned.iter().map(WriteJob::cost).sum::<u64>();
        state.pending -= abandoned.len();
        drop(state);
        self.pool.work.notify_all();
    }
}

/// Extracts a tar stream into `dest` (created if missing).
pub fn extract_tar<R: Read>(reader: R, dest: &Path, writer: &mut Writer) -> Result<(), Error> {
    let progress = writer.progress();
    writer.make_dir(dest)?;
    let mut archive = tar::Archive::new(reader);
    // Written path of every regular file, by its name in the archive, for hard links.
    let mut written: HashMap<Vec<u8>, PathBuf> = HashMap::new();
    let entries = archive.entries().map_err(|e| progress.read_failure(e))?;
    for entry in entries {
        progress.check_cancel()?;
        let mut entry = entry.map_err(|e| progress.read_failure(e))?;
        let raw_path = entry.path_bytes().into_owned();
        let Some((relative, renamed)) = safe_relative(&raw_path) else {
            writer.stats.skipped += 1;
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = dest.join(&relative);
        let kind = entry.header().entry_type();
        let mtime = entry.header().mtime().ok();
        match kind {
            EntryType::Directory => {
                writer.dir(&target)?;
            }
            EntryType::Regular | EntryType::Continuous | EntryType::GNUSparse => {
                progress.set_file(&relative.to_string_lossy());
                let size = entry.size();
                let path = writer.file(&mut entry, &target, renamed, Some(size), mtime)?;
                written.insert(raw_path, path);
            }
            EntryType::Link => {
                let source = entry.link_name_bytes().and_then(|name| written.get(name.as_ref()).cloned());
                match source {
                    Some(source) => {
                        let path = writer.copy(&source, &target, renamed, mtime)?;
                        written.insert(raw_path, path);
                    }
                    None => writer.stats.skipped += 1,
                }
            }
            EntryType::Symlink => writer.stats.symlinks += 1,
            EntryType::XGlobalHeader | EntryType::XHeader | EntryType::GNULongName | EntryType::GNULongLink => {}
            _ => writer.stats.skipped += 1,
        }
    }
    Ok(())
}

/// Removes a partially written output folder. Retries for a few seconds, because an
/// antivirus may still hold files that were just written. Returns whether the folder is gone.
pub fn remove_dir(path: &Path) -> bool {
    for attempt in 1..=REMOVE_ATTEMPTS {
        if !path.exists() {
            return true;
        }
        let _ = fs::remove_dir_all(path);
        if !path.exists() {
            return true;
        }
        if attempt < REMOVE_ATTEMPTS {
            std::thread::sleep(REMOVE_RETRY * attempt);
        }
    }
    false
}

/// Opens a file for reading with a readable error.
pub fn open_input(path: &Path) -> Result<File, Error> {
    File::open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::NotFound,
        _ => Error::Read { path: path.to_path_buf(), source: error },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(sanitize_component("a:b?.txt"), ("a_b_.txt".into(), true));
        assert_eq!(sanitize_component("trailing. "), ("trailing__".into(), true));
        assert_eq!(sanitize_component("con"), ("_con".into(), true));
        assert_eq!(sanitize_component("Aux.yaml"), ("_Aux.yaml".into(), true));
        assert_eq!(sanitize_component("com1.log"), ("_com1.log".into(), true));
        assert_eq!(sanitize_component("com0.log"), ("com0.log".into(), false));
        assert_eq!(sanitize_component("console.log"), ("console.log".into(), false));
        assert_eq!(sanitize_component("configuration.yaml"), ("configuration.yaml".into(), false));
    }

    #[test]
    fn rejects_escaping_paths() {
        assert!(safe_relative(b"../etc/passwd").is_none());
        assert!(safe_relative(b"data/../../x").is_none());
        let (path, changed) = safe_relative(b"/./data//config/a:b").unwrap();
        assert_eq!(path, PathBuf::from("data").join("config").join("a_b"));
        assert!(changed);
    }

    #[test]
    fn unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.tar.gz");
        assert_eq!(unique_path(&file), file);
        fs::write(&file, b"1").unwrap();
        assert_eq!(unique_path(&file), dir.path().join("x (2).tar.gz"));
        let hidden = dir.path().join(".env");
        fs::write(&hidden, b"1").unwrap();
        assert_eq!(unique_path(&hidden), dir.path().join(".env (2)"));
    }
}
