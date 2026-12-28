//! Installing or updating depots into a game folder.
//!
//! - Files that are already correct are skipped.
//! - On updates, unchanged chunks are copied from the installed file instead
//!   of downloaded.
//! - Chunks download in parallel and are verified (SHA-1) before being written.
//! - New files are written to `*.sirpart` and renamed when complete.
//! - Updates can patch changed chunks in place with an optional rollback
//!   journal (see [`crate::patch`]).
//! - Finished chunks are checkpointed periodically to `.sirresume` so restarts
//!   resume where they stopped (see [`crate::resume`]).

use crate::cdn::Cdn;
use crate::manifest::{Chunk, FileEntry, Manifest};
use crate::patch::{self, Patching};
use crate::resume::{self, FileState, Fingerprint, Record};
use crate::{Error, Result, chunk, crypto};
use futures_util::StreamExt;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub struct DepotJob {
    pub depot: u32,
    pub manifest: Manifest,
    pub key: Vec<u8>,
    /// Currently installed version, if any (enables chunk reuse and patching).
    pub old: Option<Manifest>,
}

/// Live progress, shared with the UI.
#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes that must come over the network.
    pub download_total: AtomicU64,
    pub downloaded: AtomicU64,
    /// Bytes that end up on disk (including reused/skipped).
    pub disk_total: AtomicU64,
    pub disk_done: AtomicU64,
    pub files_total: AtomicUsize,
    pub files_done: AtomicUsize,
    pub paused: AtomicBool,
    pub cancel: AtomicBool,
    /// Stops without cleaning up so the download resumes later.
    pub stop: AtomicBool,
    /// Set once the download ends so progress updates stop.
    pub ended: AtomicBool,
    /// Bytes actually written to disk (excluding already-complete files).
    pub written: AtomicU64,
    /// KB/s, 0 = unlimited.
    pub limit_kbps: AtomicU64,
    /// Parallel chunk downloads.
    pub concurrency: AtomicU32,
    pub phase: std::sync::Mutex<Phase>,
    /// Non-fatal messages shown to the user (for example excluded depots).
    pub notes: std::sync::Mutex<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Preparing,
    Checking,
    Downloading,
    Finishing,
    Done,
}

impl Progress {
    pub fn set_phase(&self, p: Phase) {
        *self.phase.lock().unwrap() = p;
    }
    pub fn phase(&self) -> Phase {
        *self.phase.lock().unwrap()
    }
    pub fn fraction(&self) -> f32 {
        let t = self.disk_total.load(Ordering::Relaxed).max(1);
        self.disk_done.load(Ordering::Relaxed) as f32 / t as f32
    }
}

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub files: usize,
    pub skipped: usize,
    /// Files patched in place.
    pub patched: usize,
    pub reused_bytes: u64,
    pub downloaded_bytes: u64,
    pub removed: usize,
    /// Bytes already on disk from an earlier interrupted attempt.
    pub resumed_bytes: u64,
}

const SAVE_EVERY: Duration = Duration::from_secs(2);

struct Work {
    file: usize,
    /// Position in the file's chunk list for the resume record.
    index: usize,
    depot: u32,
    key: Arc<crypto::DepotKey>,
    chunk: Chunk,
    /// Source file index and byte offset in the installed version.
    reuse_from: Option<(usize, u64)>,
}

struct Planned {
    path: PathBuf,
    entry: FileEntry,
    print: Fingerprint,
    left: usize,
    in_place: bool,
    old_len: u64,
    changes: Vec<(u64, u64)>,
}

impl Planned {
    fn target(&self) -> PathBuf {
        if self.in_place {
            self.path.clone()
        } else {
            part_path(&self.path)
        }
    }

    fn finish(&self) -> Result<()> {
        if !self.in_place {
            return finish_file(&self.path);
        }
        ensure_not_symlink(&self.path)?;
        let file = OpenOptions::new().write(true).open(&self.path)?;
        if file.metadata()?.len() != self.entry.size {
            file.set_len(self.entry.size)?;
        }
        Ok(())
    }
}

fn sha1_file_with_buf(path: &Path, buf: &mut [u8]) -> Option<Vec<u8>> {
    let mut f = fs::File::open(path).ok()?;
    let mut h = Sha1::new();
    loop {
        let n = f.read(buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().to_vec())
}

fn part_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".sirpart");
    PathBuf::from(s)
}

pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn is_windows_reserved(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return true;
    }
    if stem.len() > 3
        && stem.is_char_boundary(3)
        && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
        && matches!(&stem[3..], "\u{00b9}" | "\u{00b2}" | "\u{00b3}")
    {
        return true;
    }
    false
}

fn is_valid_segment(seg: &str) -> bool {
    if seg.is_empty() || seg == "." || seg == ".." || seg.ends_with('.') || seg.ends_with(' ') {
        return false;
    }
    if seg.contains(['/', '\\', ':', '\0']) || seg.chars().any(|c| (c as u32) < 0x20) {
        return false;
    }
    let lower = seg.to_ascii_lowercase();
    if lower.ends_with(".sirpart")
        || matches!(
            lower.as_str(),
            resume::FILE_NAME | ".sirresume.tmp" | patch::JOURNAL | ".sirnew"
        )
        || is_windows_reserved(seg)
    {
        return false;
    }
    let mut comps = Path::new(seg).components();
    matches!((comps.next(), comps.next()), (Some(Component::Normal(s)), None) if !s.is_empty())
}

/// Validates a single folder name (for example `<library>/steamapps/common/<folder>`).
pub fn validate_folder_name(name: &str) -> Result<String> {
    if !is_valid_segment(name) {
        return Err(Error::Format(format!("unsafe folder name: {name:?}")));
    }
    Ok(name.to_string())
}

/// Validates a relative manifest path with `/` or `\` separators.
pub fn validate_rel_path(rel: &str) -> Result<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return Err(Error::Format(format!("unsafe manifest path: {rel:?}")));
    }
    let norm = rel.replace('\\', "/");
    let mut out = PathBuf::new();
    for seg in norm.split('/') {
        if !is_valid_segment(seg) {
            return Err(Error::Format(format!("unsafe manifest path: {rel:?}")));
        }
        out.push(seg);
    }
    if out.as_os_str().is_empty()
        || !out
            .components()
            .all(|c| matches!(c, Component::Normal(s) if !s.is_empty()))
    {
        return Err(Error::Format(format!("unsafe manifest path: {rel:?}")));
    }
    Ok(out)
}

/// Checks that `dir`, if it exists, is a real directory and not a symlink or reparse point.
pub fn ensure_real_dir(dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if is_symlink_or_reparse(&m) => Err(Error::Format(format!(
            "refusing symlink directory: {}",
            dir.display()
        ))),
        Ok(m) if !m.is_dir() => Err(Error::Format(format!("not a directory: {}", dir.display()))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

fn ensure_not_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if is_symlink_or_reparse(&m) => Err(Error::Format(format!(
            "refusing symlink target: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

/// Validates `rel` and rejects symlinks along every existing component under `dir`.
pub fn resolve_inside(dir: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = validate_rel_path(rel)?;
    ensure_real_dir(dir)?;
    let mut cur = dir.to_path_buf();
    let mut comps = rel_path.components().peekable();
    while let Some(c) = comps.next() {
        cur.push(c);
        let is_last = comps.peek().is_none();
        match fs::symlink_metadata(&cur) {
            Ok(m) => {
                if is_symlink_or_reparse(&m) {
                    return Err(Error::Format(format!(
                        "refusing symlink path component in {rel:?}"
                    )));
                }
                if !is_last && !m.is_dir() {
                    return Err(Error::Format(format!("non-directory ancestor in {rel:?}")));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                for rest in comps {
                    cur.push(rest);
                }
                break;
            }
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(cur)
}

/// Brings `dir` to the versions in `jobs`, rebuilding changed files anew.
pub async fn install(
    cdn: Arc<Cdn>,
    dir: &Path,
    jobs: Vec<DepotJob>,
    progress: Arc<Progress>,
) -> Result<Report> {
    update(cdn, dir, jobs, Patching::default(), progress).await
}

/// Brings `dir` to the versions in `jobs` using the patching options in `how`.
pub async fn update(
    cdn: Arc<Cdn>,
    dir: &Path,
    jobs: Vec<DepotJob>,
    how: Patching,
    progress: Arc<Progress>,
) -> Result<Report> {
    progress.set_phase(Phase::Checking);
    let dir_buf = dir.to_path_buf();
    let progress_plan = progress.clone();

    let plan = tokio::task::spawn_blocking(move || -> Result<_> {
        let dir = dir_buf.as_path();
        let mut report = Report::default();
        ensure_real_dir(dir)?;
        for job in &jobs {
            for f in &job.manifest.files {
                validate_rel_path(&f.name)?;
            }
        }
        fs::create_dir_all(dir)?;
        ensure_real_dir(dir)?;
        ensure_not_symlink(&Record::path(dir))?;
        ensure_not_symlink(&dir.join(".sirresume.tmp"))?;
        ensure_not_symlink(&patch::journal_path(dir))?;

        let key_of = |name: &str| name.replace('\\', "/").to_lowercase();
        let mut owner: HashMap<String, usize> = HashMap::new();
        for (i, job) in jobs.iter().enumerate() {
            for f in job.manifest.files.iter().filter(|f| !f.directory) {
                owner.insert(key_of(&f.name), i);
            }
        }

        let mut saved = Record::load(dir);
        if !how.unfinished {
            saved.files.retain(|_, s| !matches!(s, FileState::Patching(_)));
        }
        let mut journaled = how.unfinished && patch::has_journal(dir)?;
        let mixed = !saved.files.is_empty() && {
            let wanted: HashSet<Fingerprint> = jobs
                .iter()
                .flat_map(|j| &j.manifest.files)
                .map(resume::fingerprint)
                .collect();
            saved
                .files
                .iter()
                .any(|(fp, s)| !matches!(s, FileState::Partial(_)) && !wanted.contains(fp))
        };
        if journaled && (mixed || !saved.is_patching()) {
            // Keep the journal intact if rollback fails so recovery state is never lost.
            patch::undo(dir)?;
            saved = Record::default();
            journaled = false;
        }
        if !journaled {
            patch::remove_journal(dir)?;
        }

        let mut record = Record::default();
        let installed_at = how.installed_at.filter(|_| !how.check);
        let mut files: Vec<Planned> = Vec::new();
        let mut work: Vec<Work> = Vec::new();
        let mut sources: Vec<(PathBuf, String)> = Vec::new();
        let mut kept = 0u64;
        let mut begun = false;
        let mut hash_buf = vec![0u8; 256 * 1024];

        for (job_index, job) in jobs.iter().enumerate() {
            let key = Arc::new(crypto::DepotKey::new(&job.key)?);
            let mut old_files: HashMap<String, &FileEntry> = HashMap::new();
            let mut old_chunks: HashMap<&[u8], (usize, u64)> = HashMap::new();
            for f in job
                .old
                .iter()
                .flat_map(|m| &m.files)
                .filter(|f| !f.directory && f.link.is_none())
            {
                let Ok(old_path) = resolve_inside(dir, &f.name) else {
                    continue;
                };
                let is_reg = fs::symlink_metadata(&old_path)
                    .map(|m| !is_symlink_or_reparse(&m) && m.is_file())
                    .unwrap_or(false);
                if !is_reg {
                    continue;
                }
                old_files.insert(key_of(&f.name), f);
                for c in &f.chunks {
                    if c.sha.len() == 20 {
                        old_chunks
                            .entry(c.sha.as_slice())
                            .or_insert((sources.len(), c.offset));
                    }
                }
                sources.push((old_path, key_of(&f.name)));
            }
            for f in &job.manifest.files {
                let path = resolve_inside(dir, &f.name)?;
                if f.directory {
                    fs::create_dir_all(&path)?;
                    ensure_real_dir(&path)?;
                    continue;
                }
                let fkey = key_of(&f.name);
                if f.link.is_some() || owner.get(&fkey) != Some(&job_index) {
                    continue;
                }
                progress_plan
                    .disk_total
                    .fetch_add(f.size, Ordering::Relaxed);
                report.files += 1;
                let fp = resume::fingerprint(f);
                let on_disk = fs::symlink_metadata(&path)
                    .ok()
                    .filter(|m| !is_symlink_or_reparse(m) && m.is_file());
                let size_ok = on_disk.as_ref().is_some_and(|m| m.len() == f.size);
                let old = old_files.get(&fkey).copied();
                let trusted = on_disk
                    .as_ref()
                    .and_then(|m| patch::trusted(old, m, installed_at));
                let patching = match saved.files.get(&fp) {
                    Some(FileState::Patching(b))
                        if on_disk.is_some() && b.len() == f.chunks.len() =>
                    {
                        Some(b.clone())
                    }
                    _ => None,
                };
                let same_as_old = old.is_some_and(|o| f.sha.len() == 20 && o.sha == f.sha)
                    && (!mixed && !how.check || trusted.is_some());
                let finished_before =
                    f.sha.len() == 20 && saved.files.get(&fp) == Some(&FileState::Finished);
                let mut complete =
                    size_ok && patching.is_none() && (same_as_old || finished_before);
                let part_len = fs::symlink_metadata(part_path(&path))
                    .ok()
                    .filter(|m| !is_symlink_or_reparse(m) && m.is_file())
                    .map(|m| m.len());
                let mut done = match saved.files.get(&fp) {
                    Some(FileState::Partial(b))
                        if part_len == Some(f.size) && b.len() == f.chunks.len() =>
                    {
                        Some(b.clone())
                    }
                    _ => None,
                };
                let can_patch = || {
                    how.in_place
                        && !journaled
                        && patch::is_covered(f)
                        && !patch::needs_new_file(&path)
                        && OpenOptions::new().write(true).open(&path).is_ok()
                };
                let mut in_place = false;
                if !complete
                    && on_disk.is_some()
                    && (patching.is_some() || done.is_none() && can_patch())
                {
                    let stopped = || {
                        progress_plan.cancel.load(Ordering::Relaxed)
                            || progress_plan.stop.load(Ordering::Relaxed)
                    };
                    let Some(here) =
                        patch::in_place(&path, f, patching.as_ref(), trusted, stopped)?
                    else {
                        return Err(stop_reason(&progress_plan));
                    };
                    let stays: u64 = f
                        .chunks
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| here.get(*i))
                        .map(|(_, c)| c.size as u64)
                        .sum();
                    complete = size_ok && patching.is_none() && stays == f.size;
                    in_place = !complete
                        && (patching.is_some() || !patch::better_anew(f.size, stays, how.journal));
                    if in_place {
                        done = Some(here);
                    }
                } else if !complete && size_ok {
                    complete = sha1_file_with_buf(&path, &mut hash_buf)
                        .is_some_and(|h| f.sha.len() == 20 && h == f.sha);
                }
                if complete {
                    report.skipped += 1;
                    progress_plan.disk_done.fetch_add(f.size, Ordering::Relaxed);
                    record.mark_finished(fp);
                    continue;
                }
                if let Some(b) = &done {
                    record.files.insert(
                        fp,
                        if in_place {
                            FileState::Patching(b.clone())
                        } else {
                            FileState::Partial(b.clone())
                        },
                    );
                }
                let idx = files.len();
                let mut left = 0;
                for (index, c) in f.chunks.iter().enumerate() {
                    if done.as_ref().is_some_and(|b| b.get(index)) {
                        progress_plan
                            .disk_done
                            .fetch_add(c.size as u64, Ordering::Relaxed);
                        if in_place && patching.is_none() {
                            kept += c.size as u64;
                        } else {
                            report.resumed_bytes += c.size as u64;
                        }
                        continue;
                    }
                    left += 1;
                    let reuse_from = if c.sha.len() == 20 {
                        old_chunks.get(c.sha.as_slice()).copied()
                    } else {
                        None
                    };
                    if reuse_from.is_none() {
                        progress_plan
                            .download_total
                            .fetch_add(c.compressed as u64, Ordering::Relaxed);
                    }
                    work.push(Work {
                        file: idx,
                        index,
                        depot: job.depot,
                        key: key.clone(),
                        chunk: c.clone(),
                        reuse_from,
                    });
                }
                let old_len = if in_place {
                    on_disk.map_or(0, |m| m.len())
                } else {
                    part_len.unwrap_or(0)
                };
                let changes = done
                    .as_ref()
                    .filter(|_| in_place)
                    .map(|here| patch::rewritten(f, here, old_len))
                    .unwrap_or_default();
                begun |= patching.is_some();
                report.patched += usize::from(in_place);
                files.push(Planned {
                    path,
                    entry: f.clone(),
                    print: fp,
                    left,
                    in_place,
                    old_len,
                    changes,
                });
            }
        }
        progress_plan
            .files_total
            .store(files.len(), Ordering::Relaxed);

        let journal = how.journal && !journaled && !begun && report.patched > 0;
        let changed: u64 = files
            .iter()
            .flat_map(|f| &f.changes)
            .map(|(start, end)| end - start)
            .sum();
        let need = files
            .iter()
            .map(|f| f.entry.size.saturating_sub(f.old_len))
            .sum::<u64>()
            + if journal { changed } else { 0 };
        if let Ok(free) = fs4::available_space(dir)
            && need > free
        {
            return Err(Error::NoSpace(need - free));
        }
        if report.patched > 0 {
            let size: u64 = files
                .iter()
                .filter(|f| f.in_place)
                .map(|f| f.entry.size)
                .sum();
            tracing::info!(
                "patching {} files in place: {} of {} MB change, {} MB of room needed (journal: {})",
                report.patched,
                changed / 1_048_576,
                size / 1_048_576,
                need / 1_048_576,
                journal || journaled
            );
        }
        if journal {
            let originals = files
                .iter()
                .filter(|f| f.in_place)
                .map(|f| patch::Original {
                    name: f.entry.name.clone(),
                    path: f.path.clone(),
                    parts: f.changes.clone(),
                })
                .collect::<Vec<_>>();
            let stopped = || {
                progress_plan.cancel.load(Ordering::Relaxed)
                    || progress_plan.stop.load(Ordering::Relaxed)
            };
            match patch::write_journal(dir, &originals, stopped) {
                Ok(true) => {}
                Ok(false) => return Err(stop_reason(&progress_plan)),
                Err(e) => {
                    let _ = patch::remove_journal(dir);
                    return Err(e);
                }
            }
        }

        // Persist Patching state before touching installed files.
        let reserved = if report.patched > 0 {
            record.save(dir).map_err(Error::Io)
        } else {
            Ok(())
        }
        .and_then(|()| reserve(dir, &files));
        if let Err(e) = reserved {
            if !begun && !journaled {
                for f in files
                    .iter()
                    .filter(|f| f.in_place && f.old_len < f.entry.size)
                {
                    let _ = OpenOptions::new()
                        .write(true)
                        .open(&f.path)
                        .and_then(|file| file.set_len(f.old_len));
                }
                let _ = patch::remove_journal(dir);
                Record::remove(dir);
            }
            return Err(e);
        }

        Ok((jobs, report, record, files, work, sources, kept))
    })
    .await
    .map_err(|e| Error::Format(format!("install plan task failed: {e}")))??;

    let (jobs, mut report, mut record, files, work, sources, kept) = plan;

    let hold = report.patched > 0 || (how.in_place && jobs.iter().any(|j| j.old.is_some()));
    let remaining: Vec<AtomicUsize> = files.iter().map(|f| AtomicUsize::new(f.left)).collect();
    for (i, f) in files.iter().enumerate() {
        if f.left == 0 {
            if !hold {
                f.finish()?;
                record.mark_finished(f.print);
            }
            progress.files_done.fetch_add(1, Ordering::Relaxed);
            remaining[i].store(usize::MAX, Ordering::Relaxed);
        }
    }
    if report.resumed_bytes > 0 {
        tracing::info!(
            "resuming: {} MB already on disk from the last attempt",
            report.resumed_bytes / 1_048_576
        );
    }

    let checkpoint = Arc::new(Checkpoint::new(dir, record, &files));
    checkpoint.save(true);
    let saver = {
        let checkpoint = checkpoint.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SAVE_EVERY).await;
                let checkpoint = checkpoint.clone();
                let _ = tokio::task::spawn_blocking(move || checkpoint.save(false)).await;
            }
        })
    };

    progress.set_phase(Phase::Downloading);
    let reused = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let concurrency = progress.concurrency.load(Ordering::Relaxed).clamp(1, 64) as usize;
    let cpu = Arc::new(Semaphore::new(unpack_threads(
        std::thread::available_parallelism().map_or(1, |n| n.get()),
    )));
    // Keep twice as many chunks in flight as connections so network stays busy during decode/write.
    let under_way = concurrency * 2;
    let (net, disk) = (
        Arc::new(Semaphore::new(concurrency)),
        Arc::new(Semaphore::new(under_way)),
    );
    let ended = Arc::new(Semaphore::new(0));

    let key_of = |name: &str| name.replace('\\', "/").to_lowercase();
    let patched: HashMap<String, usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.in_place)
        .map(|(i, f)| (key_of(&f.entry.name), i))
        .collect();
    let changing = |w: &Work| {
        let (source, at) = w.reuse_from?;
        let file = *patched.get(&sources[source].1)?;
        patch::touches(&files[file].changes, at, at + w.chunk.size as u64).then_some(patch::Move {
            from: (file, at),
            to: files[w.file]
                .in_place
                .then_some((w.file, w.chunk.offset)),
            size: w.chunk.size as u64,
        })
    };
    let mut moves = Vec::new();
    let (moved, mut work): (Vec<Work>, Vec<Work>) = work.into_iter().partition(|w| {
        let m = changing(w);
        moves.extend(m);
        m.is_some()
    });
    let sources: Arc<Vec<PathBuf>> = Arc::new(sources.into_iter().map(|(path, _)| path).collect());
    let writer = Arc::new(Writer {
        files,
        remaining,
        progress: progress.clone(),
        checkpoint: checkpoint.clone(),
        hold,
    });
    let mut result: Result<()> = Ok(());
    match copy_moved(moved, &moves, &sources, &writer, &disk, &reused).await {
        Ok(lost) => work.extend(lost),
        Err(e) => {
            result = Err(e);
            work.clear();
        }
    }
    work.sort_by_key(|w| (w.file, w.chunk.offset));

    let mut chunks = futures_util::stream::iter(work.into_iter().map(|w| {
        let (cdn, sources, writer, progress, reused) = (
            cdn.clone(),
            sources.clone(),
            writer.clone(),
            progress.clone(),
            reused.clone(),
        );
        let (cpu, net, disk, ended) = (cpu.clone(), net.clone(), disk.clone(), ended.clone());
        async move {
            if ended.is_closed() {
                return Err(Error::Cancelled);
            }
            until_ended(&ended, wait_while_paused(&progress))
                .await
                .unwrap_or(Err(Error::Cancelled))?;
            let reusable = match w.reuse_from {
                Some((src, off)) => {
                    let (size, sha) = (w.chunk.size as usize, w.chunk.sha.clone());
                    on_cpu(&cpu, move || {
                        read_range(&sources[src], off, size).filter(|d| chunk::verify(d, &sha))
                    })
                    .await?
                }
                None => None,
            };
            let data = match reusable {
                Some(d) => {
                    reused.fetch_add(d.len() as u64, Ordering::Relaxed);
                    d
                }
                None => {
                    if w.reuse_from.is_some() {
                        progress
                            .download_total
                            .fetch_add(w.chunk.compressed as u64, Ordering::Relaxed);
                    }
                    loop {
                        match download(&cdn, &w, &progress, started, &net, &cpu, &ended).await {
                            Ok(d) => break d,
                            Err(_) if progress.paused.load(Ordering::Relaxed) => {
                                until_ended(&ended, wait_while_paused(&progress))
                                    .await
                                    .unwrap_or(Err(Error::Cancelled))?
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
            };
            blocking(&disk, move || writer.put(&w, &data)).await??;
            Ok(())
        }
    }))
    .buffer_unordered(under_way);

    // Close `ended` on the first failure so queued network requests stop immediately
    // while already-received chunks finish decoding, writing, and checkpointing.
    while let Some(done) = chunks.next().await {
        if result.is_ok() && done.is_err() {
            result = done;
            ended.close();
        }
    }
    if result.is_ok() && progress.cancel.load(Ordering::Relaxed) {
        result = Err(Error::Cancelled);
    }
    saver.abort();
    if let Err(e) = result {
        // Wait for in-flight disk writes so cleanup or retry cannot race them.
        let _ = disk.acquire_many(under_way as u32).await;
        if !matches!(e, Error::Cancelled) || writer.hold {
            let checkpoint = checkpoint.clone();
            let _ = tokio::task::spawn_blocking(move || checkpoint.save(false)).await;
        }
        checkpoint.close();
        return Err(e);
    }

    progress.set_phase(Phase::Finishing);
    if hold {
        let (at, writer) = (dir.to_path_buf(), writer.clone());
        tokio::task::spawn_blocking(move || writer.finish_all(&at))
            .await
            .map_err(|_| Error::Cancelled)??;
    }

    let dir_finish = dir.to_path_buf();
    let removed = tokio::task::spawn_blocking(move || -> usize {
        let dir = dir_finish.as_path();
        let key_of = |name: &str| name.replace('\\', "/").to_lowercase();
        let mut removed = 0usize;
        for job in &jobs {
            if let Some(old) = &job.old {
                let keep: HashSet<String> =
                    job.manifest.files.iter().map(|f| key_of(&f.name)).collect();
                for f in old
                    .files
                    .iter()
                    .filter(|f| !f.directory && !keep.contains(&key_of(&f.name)))
                {
                    if let Ok(path) = resolve_inside(dir, &f.name)
                        && fs::remove_file(path).is_ok()
                    {
                        removed += 1;
                    }
                }
            }
        }
        #[cfg(unix)]
        for job in &jobs {
            for f in job
                .manifest
                .files
                .iter()
                .filter(|f| !f.directory && f.link.is_none())
            {
                match resolve_inside(dir, &f.name) {
                    Ok(p) if f.executable || looks_executable(&p) => {
                        if let Err(e) = make_executable(&p) {
                            tracing::warn!("couldn't mark {} executable: {e}", f.name);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("couldn't mark {} executable: {e}", f.name),
                }
            }
        }
        removed
    })
    .await
    .map_err(|e| Error::Format(format!("install finishing task failed: {e}")))?;

    checkpoint.close();
    Record::remove(dir);
    report.removed = removed;
    report.reused_bytes = kept + reused.load(Ordering::Relaxed);
    report.downloaded_bytes = progress.downloaded.load(Ordering::Relaxed);
    progress.set_phase(Phase::Done);
    Ok(report)
}

fn stop_reason(progress: &Progress) -> Error {
    if progress.cancel.load(Ordering::Relaxed) {
        Error::Cancelled
    } else {
        Error::Stopped
    }
}

fn reserve(dir: &Path, files: &[Planned]) -> Result<()> {
    for f in files {
        if let Some(parent) = f.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let checked = resolve_inside(dir, &f.entry.name)?;
        if f.in_place {
            if f.old_len < f.entry.size {
                OpenOptions::new()
                    .write(true)
                    .open(&checked)?
                    .set_len(f.entry.size)?;
            }
            continue;
        }
        let part = part_path(&checked);
        ensure_not_symlink(&part)?;
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&part)?;
        file.set_len(f.entry.size)?;
    }
    Ok(())
}

async fn copy_moved(
    work: Vec<Work>,
    moves: &[patch::Move],
    sources: &Arc<Vec<PathBuf>>,
    writer: &Arc<Writer>,
    disk: &Arc<Semaphore>,
    reused: &AtomicU64,
) -> Result<Vec<Work>> {
    let work: Vec<Arc<Work>> = work.into_iter().map(Arc::new).collect();
    let read = |w: &Arc<Work>| {
        let (w, sources) = (w.clone(), sources.clone());
        move || {
            let (source, at) = w.reuse_from?;
            read_range(&sources[source], at, w.chunk.size as usize)
                .filter(|d| chunk::verify(d, &w.chunk.sha))
        }
    };
    let mut held: HashMap<usize, Vec<u8>> = HashMap::new();
    let mut lost = Vec::new();
    for step in patch::order(moves) {
        wait_while_paused(&writer.progress).await?;
        match step {
            patch::Step::Hold(i) => {
                if let Some(data) = blocking(disk, read(&work[i])).await? {
                    held.insert(i, data);
                }
            }
            patch::Step::Copy(i) => {
                let (read, held, w, writer) = (
                    read(&work[i]),
                    held.remove(&i),
                    work[i].clone(),
                    writer.clone(),
                );
                let copied = blocking(disk, move || match held.or_else(read) {
                    Some(data) => writer.put(&w, &data).map(|()| true),
                    None => Ok(false),
                });
                if copied.await?? {
                    reused.fetch_add(work[i].chunk.size as u64, Ordering::Relaxed);
                } else {
                    lost.push(i);
                }
            }
            patch::Step::Fetch(i) => lost.push(i),
        }
    }
    let again = |i: usize| {
        let w = &work[i];
        writer
            .progress
            .download_total
            .fetch_add(w.chunk.compressed as u64, Ordering::Relaxed);
        Work {
            file: w.file,
            index: w.index,
            depot: w.depot,
            key: w.key.clone(),
            chunk: w.chunk.clone(),
            reuse_from: None,
        }
    };
    Ok(lost.into_iter().map(again).collect())
}

struct Writer {
    files: Vec<Planned>,
    remaining: Vec<AtomicUsize>,
    progress: Arc<Progress>,
    checkpoint: Arc<Checkpoint>,
    hold: bool,
}

impl Writer {
    fn put(&self, w: &Work, data: &[u8]) -> Result<()> {
        let f = &self.files[w.file];
        let target = f.target();
        ensure_not_symlink(&target)?;
        let file = OpenOptions::new().write(true).open(&target)?;
        write_file_at(&file, w.chunk.offset, data)?;
        drop(file);
        self.checkpoint.wrote(w.file, w.index);
        self.progress
            .disk_done
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        self.progress
            .written
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        if self.remaining[w.file].fetch_sub(1, Ordering::AcqRel) == 1 {
            if !self.hold {
                f.finish()?;
                self.checkpoint.finished(w.file);
            }
            self.progress.files_done.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn finish_all(&self, dir: &Path) -> Result<()> {
        for f in self.files.iter().filter(|f| f.in_place) {
            OpenOptions::new().write(true).open(&f.path)?.sync_all()?;
        }
        self.checkpoint.save(true);
        patch::remove_journal(dir)?;
        self.files.iter().try_for_each(Planned::finish)
    }
}

struct Checkpoint {
    dir: PathBuf,
    files: Vec<(PathBuf, PathBuf, Fingerprint, usize)>,
    pending: std::sync::Mutex<Pending>,
    record: std::sync::Mutex<Option<Record>>,
}

#[derive(Default)]
struct Pending {
    chunks: Vec<(usize, usize)>,
    finished: Vec<usize>,
}

impl Checkpoint {
    fn new(dir: &Path, record: Record, files: &[Planned]) -> Checkpoint {
        let files = files
            .iter()
            .map(|f| (f.target(), f.path.clone(), f.print, f.entry.chunks.len()))
            .collect();
        Checkpoint {
            dir: dir.to_path_buf(),
            files,
            pending: Default::default(),
            record: std::sync::Mutex::new(Some(record)),
        }
    }

    fn wrote(&self, file: usize, index: usize) {
        self.pending.lock().unwrap().chunks.push((file, index));
    }

    fn finished(&self, file: usize) {
        self.pending.lock().unwrap().finished.push(file);
    }

    fn save(&self, always: bool) {
        let mut guard = self.record.lock().unwrap();
        let Some(record) = guard.as_mut() else {
            return;
        };
        let pending = std::mem::take(&mut *self.pending.lock().unwrap());
        if pending.chunks.is_empty() && pending.finished.is_empty() && !always {
            return;
        }
        let finished_set: HashSet<usize> = pending.finished.iter().copied().collect();
        let sync_ok = |p: &Path| {
            !fs::symlink_metadata(p).is_ok_and(|m| is_symlink_or_reparse(&m))
                && OpenOptions::new()
                    .write(true)
                    .open(p)
                    .and_then(|f| f.sync_data())
                    .is_ok()
        };
        let mut flushed_chunks = HashSet::new();
        for &(file, _) in &pending.chunks {
            if !flushed_chunks.contains(&file) && sync_ok(&self.files[file].0) {
                flushed_chunks.insert(file);
            }
        }
        let mut flushed_finished = HashSet::new();
        for &file in &finished_set {
            if sync_ok(&self.files[file].1) {
                flushed_finished.insert(file);
            }
        }
        for (file, index) in pending
            .chunks
            .into_iter()
            .filter(|c| flushed_chunks.contains(&c.0))
        {
            let (_, _, fp, n) = self.files[file];
            record.mark_chunk(fp, n, index);
        }
        for file in pending
            .finished
            .into_iter()
            .filter(|f| flushed_finished.contains(f))
        {
            record.mark_finished(self.files[file].2);
        }
        if let Err(e) = record.save(&self.dir) {
            tracing::warn!("couldn't save download progress: {e}");
        }
    }

    fn close(&self) {
        *self.record.lock().unwrap() = None;
    }
}

fn unpack_threads(cores: usize) -> usize {
    cores.saturating_sub((cores / 4).max(1)).clamp(1, 12)
}

async fn on_cpu<T: Send + 'static>(
    cpu: &Arc<Semaphore>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    blocking(cpu, work).await
}

async fn blocking<T: Send + 'static>(
    slots: &Arc<Semaphore>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let permit = slots
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| Error::Cancelled)?;
    let run = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    });
    run.await.map_err(|e| {
        if e.is_panic() {
            std::panic::resume_unwind(e.into_panic())
        } else {
            Error::Cancelled
        }
    })
}

async fn download(
    cdn: &Cdn,
    w: &Work,
    progress: &Progress,
    started: Instant,
    net: &Semaphore,
    cpu: &Arc<Semaphore>,
    ended: &Semaphore,
) -> Result<Vec<u8>> {
    let mut last = None;
    for _ in 0..3 {
        let fetch = async {
            let _connection = net.acquire().await.map_err(|_| Error::Cancelled)?;
            cdn.chunk(w.depot, &w.chunk.sha).await
        };
        let raw = until_ended(ended, fetch)
            .await
            .unwrap_or(Err(Error::Cancelled))?;
        let len = raw.len() as u64;
        let (key, sha) = (w.key.clone(), w.chunk.sha.clone());
        let unpacked = on_cpu(cpu, move || {
            let mut scratch = Vec::new();
            let data = chunk::decode_with_key(&raw, &key, &mut scratch)?;
            Ok::<_, Error>(chunk::verify(&data, &sha).then_some(data))
        })
        .await?;
        match unpacked {
            Ok(Some(data)) => {
                let total = progress.downloaded.fetch_add(len, Ordering::Relaxed) + len;
                until_ended(ended, throttle(progress, total, started)).await;
                return Ok(data);
            }
            Ok(None) => {
                last = Some(Error::Format(format!(
                    "chunk {} failed verification",
                    chunk::hex(&w.chunk.sha)
                )))
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or(Error::NoServers))
}

async fn until_ended<T>(ended: &Semaphore, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        done = work => Some(done),
        _ = ended.acquire() => None,
    }
}

async fn wait_while_paused(progress: &Progress) -> Result<()> {
    loop {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        if progress.stop.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        if !progress.paused.load(Ordering::Relaxed) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn throttle(progress: &Progress, total: u64, started: Instant) {
    let limit = progress.limit_kbps.load(Ordering::Relaxed);
    if limit == 0 {
        return;
    }
    let should_take = Duration::from_secs_f64(total as f64 / (limit as f64 * 1024.0));
    let took = started.elapsed();
    if should_take > took {
        tokio::time::sleep(should_take - took).await;
    }
}

fn read_range(path: &Path, offset: u64, len: usize) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return None;
    }
    let mut f = fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

#[cfg(unix)]
fn write_file_at(file: &File, offset: u64, data: &[u8]) -> Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(data, offset)?;
    Ok(())
}

#[cfg(windows)]
fn write_file_at(file: &File, mut offset: u64, mut data: &[u8]) -> Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let n = file.seek_write(data, offset)?;
        if n == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into());
        }
        data = &data[n..];
        offset += n as u64;
    }
    Ok(())
}

/// Detects ELF, Mach-O, and shebang files so unflagged executables still launch.
#[cfg(unix)]
fn looks_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_file() || meta.len() < 2 {
        return false;
    }
    if meta.permissions().mode() & 0o100 != 0 {
        return false;
    }
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 4];
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return false,
        }
    }
    if n >= 2 && &buf[..2] == b"#!" {
        return true;
    }
    if n == 4 && &buf == b"\x7fELF" {
        return true;
    }
    #[cfg(target_os = "macos")]
    if n == 4
        && matches!(
            buf,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf]
                | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        )
    {
        return true;
    }
    false
}

/// Adds execute bits wherever read bits are set.
#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path)?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing non-regular file",
        ));
    }
    let mode = meta.permissions().mode();
    let want = mode | ((mode & 0o444) >> 2);
    if want != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(want))?;
    }
    Ok(())
}

fn finish_file(path: &Path) -> Result<()> {
    let part = part_path(path);
    ensure_not_symlink(&part)?;
    ensure_not_symlink(path)?;
    if path.exists() {
        fs::remove_file(path)?;
    }
    fs::rename(&part, path)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod exec_tests {
    use super::*;

    #[test]
    fn marks_programs_executable() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("sir-exec-{}", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        super::make_executable(&p).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn detects_elf_and_shebang_without_flag() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("sir-magic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let elf = root.join("game.bin.x86_64");
        fs::write(&elf, b"\x7fELF\x02\x01\x01\x00").unwrap();
        fs::set_permissions(&elf, fs::Permissions::from_mode(0o644)).unwrap();

        let script = root.join("launch");
        fs::write(&script, b"#!/bin/bash\nexec ./game.bin.x86_64\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();

        let data = root.join("readme.txt");
        fs::write(&data, b"not a binary").unwrap();
        fs::set_permissions(&data, fs::Permissions::from_mode(0o644)).unwrap();

        let empty = root.join("empty");
        fs::write(&empty, b"").unwrap();
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o644)).unwrap();

        let link = root.join("link_elf");
        symlink(&elf, &link).unwrap();

        assert!(looks_executable(&elf));
        assert!(looks_executable(&script));
        assert!(!looks_executable(&data));
        assert!(!looks_executable(&empty));
        assert!(!looks_executable(&link));

        make_executable(&elf).unwrap();
        assert!(!looks_executable(&elf));

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn install_marks_unflagged_elf_and_shebang_executable() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("sir-install-magic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("game");
        fs::create_dir_all(&dir).unwrap();

        let elf_bytes = b"\x7fELF\x02\x01\x01\x00";
        let script_bytes = b"#!/bin/sh\necho hi\n";
        let txt_bytes = b"plain text";
        for (name, bytes) in [
            ("Celeste.bin.x86_64", &elf_bytes[..]),
            ("Celeste", &script_bytes[..]),
            ("readme.txt", &txt_bytes[..]),
        ] {
            let p = dir.join(name);
            fs::write(&p, bytes).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        }

        let entry = |name: &str, bytes: &[u8]| FileEntry {
            name: name.into(),
            size: bytes.len() as u64,
            sha: Sha1::digest(bytes).to_vec(),
            chunks: vec![],
            directory: false,
            executable: false,
            link: None,
        };
        let m = Manifest {
            depot: 1,
            gid: 1,
            files: vec![
                entry("Celeste.bin.x86_64", elf_bytes),
                entry("Celeste", script_bytes),
                entry("readme.txt", txt_bytes),
            ],
            ..Default::default()
        };
        let job = DepotJob {
            depot: 1,
            manifest: m,
            key: vec![0; 32],
            old: None,
        };
        install(
            Arc::new(Cdn::new(vec![])),
            &dir,
            vec![job],
            Arc::new(Progress::default()),
        )
        .await
        .unwrap();

        assert_eq!(
            fs::metadata(dir.join("Celeste.bin.x86_64"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(dir.join("Celeste"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(
            fs::metadata(dir.join("readme.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );

        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    const CHUNK: usize = 1000;

    fn chunk_data(i: usize) -> Vec<u8> {
        (0..CHUNK).map(|b| (b * 7 + i * 31) as u8).collect()
    }

    fn sha(data: &[u8]) -> Vec<u8> {
        Sha1::digest(data).to_vec()
    }

    fn entry(name: &str, chunks: &[usize]) -> FileEntry {
        let data: Vec<u8> = chunks.iter().flat_map(|&i| chunk_data(i)).collect();
        FileEntry {
            name: name.into(),
            size: data.len() as u64,
            sha: sha(&data),
            chunks: chunks
                .iter()
                .enumerate()
                .map(|(n, &i)| Chunk {
                    sha: sha(&chunk_data(i)),
                    offset: (n * CHUNK) as u64,
                    size: CHUNK as u32,
                    compressed: CHUNK as u32,
                })
                .collect(),
            directory: false,
            executable: false,
            link: None,
        }
    }

    fn job(dir: &Path, have: &[usize]) -> DepotJob {
        let old = entry("old.bin", have);
        let data: Vec<u8> = have.iter().flat_map(|&i| chunk_data(i)).collect();
        fs::write(dir.join("old.bin"), data).unwrap();
        let manifest = Manifest {
            files: vec![entry("game.bin", &[0, 1, 2])],
            ..Default::default()
        };
        DepotJob {
            depot: 1,
            manifest,
            key: vec![0; 32],
            old: Some(Manifest {
                files: vec![old],
                ..Default::default()
            }),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sir-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn run(dir: &Path, have: &[usize]) -> Result<Report> {
        install(
            Arc::new(Cdn::new(Vec::new())),
            dir,
            vec![job(dir, have)],
            Arc::new(Progress::default()),
        )
        .await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_interrupted_download_resumes_where_it_was() {
        let dir = temp("resume-run");
        assert!(run(&dir, &[0, 1]).await.is_err());
        let fp = resume::fingerprint(&entry("game.bin", &[0, 1, 2]));
        let FileState::Partial(bits) = &Record::load(&dir).files[&fp] else {
            panic!("no record")
        };
        assert_eq!((bits.get(0), bits.get(1), bits.get(2)), (true, true, false));

        let r = run(&dir, &[2]).await.unwrap();
        assert_eq!(r.resumed_bytes, 2 * CHUNK as u64);
        assert_eq!(r.reused_bytes, CHUNK as u64);
        let want: Vec<u8> = (0..3).flat_map(chunk_data).collect();
        assert_eq!(fs::read(dir.join("game.bin")).unwrap(), want);
        assert!(!Record::path(&dir).exists());
        assert!(!dir.join("game.bin.sirpart").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failure_keeps_the_chunks_under_way() {
        let dir = temp("under-way");
        let progress = Arc::new(Progress::default());
        progress.concurrency.store(4, Ordering::Relaxed);
        let result = install(
            Arc::new(Cdn::new(Vec::new())),
            &dir,
            vec![job(&dir, &[0, 1])],
            progress,
        )
        .await;
        assert!(matches!(result, Err(Error::NoServers)), "{result:?}");
        let fp = resume::fingerprint(&entry("game.bin", &[0, 1, 2]));
        let saved = Record::load(&dir);
        let Some(FileState::Partial(bits)) = saved.files.get(&fp) else {
            panic!("no record")
        };
        assert_eq!((bits.get(0), bits.get(1), bits.get(2)), (true, true, false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_record_without_its_file_is_ignored() {
        let dir = temp("stale");
        assert!(run(&dir, &[0, 1]).await.is_err());
        fs::remove_file(dir.join("game.bin.sirpart")).unwrap();
        let r = run(&dir, &[0, 1, 2]).await.unwrap();
        assert_eq!(r.resumed_bytes, 0);
        assert_eq!(r.reused_bytes, 3 * CHUNK as u64);
        let want: Vec<u8> = (0..3).flat_map(chunk_data).collect();
        assert_eq!(fs::read(dir.join("game.bin")).unwrap(), want);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_only_chunks_that_reached_the_disk() {
        let dir = temp("checkpoint");
        let files = [entry("a.bin", &[0, 1]), entry("gone.bin", &[0])].map(|f| Planned {
            path: dir.join(&f.name),
            print: resume::fingerprint(&f),
            left: f.chunks.len(),
            entry: f,
            in_place: false,
            old_len: 0,
            changes: Vec::new(),
        });
        let prints = files.each_ref().map(|f| f.print);
        fs::write(dir.join("a.bin.sirpart"), vec![0u8; 2 * CHUNK]).unwrap();
        // Existing old target must not satisfy sync for missing `.sirpart`.
        fs::write(dir.join("gone.bin"), vec![0u8; CHUNK]).unwrap();
        let cp = Checkpoint::new(&dir, Record::default(), &files);
        cp.wrote(0, 1);
        cp.wrote(1, 0);
        cp.save(false);
        let saved = Record::load(&dir);
        let FileState::Partial(bits) = &saved.files[&prints[0]] else {
            panic!()
        };
        assert!(bits.get(1) && !bits.get(0));
        assert!(!saved.files.contains_key(&prints[1]));
        cp.close();
        cp.wrote(0, 0);
        cp.save(true);
        assert_eq!(Record::load(&dir), saved);
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    fn empty_file(name: &str) -> FileEntry {
        FileEntry {
            name: name.into(),
            size: 0,
            sha: Sha1::digest(b"").to_vec(),
            chunks: vec![],
            directory: false,
            executable: true,
            link: None,
        }
    }

    #[tokio::test]
    async fn rejects_traversal_reserved_and_sirpart_manifest_names() {
        let root = std::env::temp_dir().join(format!("sir-aur02-trav-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("game");
        fs::create_dir_all(&dir).unwrap();
        let cdn = Arc::new(Cdn::new(vec![]));

        for bad in [
            "../escaped.txt",
            "sub/../../escaped.txt",
            r"..\escaped.txt",
            "./dot.txt",
            "sub/./dot.txt",
            "/abs_escaped.txt",
            r"\abs_escaped.txt",
            r"C:\evil.dll",
            "C:evil.dll",
            "bad\0name.txt",
            "CON",
            "sub/NUL.txt",
            "com1.bin",
            "game.exe.sirpart",
            "GAME.EXE.SIRPART",
            ".sirresume",
            ".sirresume.tmp",
            ".sirjournal",
            ".sirnew",
        ] {
            let m = Manifest {
                depot: 1,
                gid: 1,
                files: vec![empty_file(bad)],
                ..Default::default()
            };
            let job = DepotJob {
                depot: 1,
                manifest: m,
                key: vec![0; 32],
                old: None,
            };
            let res = install(cdn.clone(), &dir, vec![job], Arc::new(Progress::default())).await;
            assert!(res.is_err(), "expected {bad:?} to be rejected");
        }
        assert!(!root.join("escaped.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn rejects_symlink_escape_and_old_manifest_traversal() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("sir-aur02-sym-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let outside = root.join("outside");
        let dir = root.join("game");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(root.join("victim.txt"), b"keep").unwrap();
        fs::write(outside.join("sym_victim.txt"), b"keep").unwrap();
        symlink(&outside, dir.join("sub")).unwrap();

        let cdn = Arc::new(Cdn::new(vec![]));
        let m = Manifest {
            depot: 1,
            gid: 2,
            files: vec![empty_file("sub/pwned.txt")],
            ..Default::default()
        };
        let job = DepotJob {
            depot: 1,
            manifest: m,
            key: vec![0; 32],
            old: None,
        };
        assert!(
            install(cdn.clone(), &dir, vec![job], Arc::new(Progress::default()))
                .await
                .is_err()
        );
        assert!(!outside.join("pwned.txt").exists());

        let new_m = Manifest {
            depot: 1,
            gid: 3,
            files: vec![empty_file("ok.txt")],
            ..Default::default()
        };
        let old_m = Manifest {
            depot: 1,
            gid: 1,
            files: vec![
                empty_file("../victim.txt"),
                empty_file("sub/sym_victim.txt"),
            ],
            ..Default::default()
        };
        let job2 = DepotJob {
            depot: 1,
            manifest: new_m,
            key: vec![0; 32],
            old: Some(old_m),
        };
        install(cdn.clone(), &dir, vec![job2], Arc::new(Progress::default()))
            .await
            .unwrap();
        assert!(root.join("victim.txt").exists());
        assert!(outside.join("sym_victim.txt").exists());

        symlink(outside.join("sym_victim.txt"), dir.join("evil.txt.sirpart")).unwrap();
        let m3 = Manifest {
            depot: 1,
            gid: 4,
            files: vec![empty_file("evil.txt")],
            ..Default::default()
        };
        assert!(
            install(
                cdn.clone(),
                &dir,
                vec![DepotJob {
                    depot: 1,
                    manifest: m3,
                    key: vec![0; 32],
                    old: None
                }],
                Arc::new(Progress::default())
            )
            .await
            .is_err()
        );
        assert_eq!(fs::read(outside.join("sym_victim.txt")).unwrap(), b"keep");

        let sym_game = root.join("sym_game");
        symlink(&outside, &sym_game).unwrap();
        let m4 = Manifest {
            depot: 1,
            gid: 5,
            files: vec![empty_file("ok.txt")],
            ..Default::default()
        };
        assert!(
            install(
                cdn,
                &sym_game,
                vec![DepotJob {
                    depot: 1,
                    manifest: m4,
                    key: vec![0; 32],
                    old: None
                }],
                Arc::new(Progress::default())
            )
            .await
            .is_err()
        );
        assert!(!outside.join("ok.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn does_not_skip_existing_file_when_manifest_sha_is_empty() {
        let root = std::env::temp_dir().join(format!("sir-aur02-sha-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("game");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("tampered.bin"), b"abcd").unwrap();

        let f = FileEntry {
            name: "tampered.bin".into(),
            size: 4,
            sha: vec![],
            chunks: vec![Chunk {
                sha: vec![],
                offset: 0,
                size: 4,
                compressed: 4,
            }],
            directory: false,
            executable: false,
            link: None,
        };
        let m = Manifest {
            depot: 1,
            gid: 2,
            files: vec![f],
            ..Default::default()
        };
        let job = DepotJob {
            depot: 1,
            manifest: m,
            key: vec![0; 32],
            old: None,
        };
        let res = install(
            Arc::new(Cdn::new(vec![])),
            &dir,
            vec![job],
            Arc::new(Progress::default()),
        )
        .await;
        assert!(res.is_err(), "empty SHA must not skip verification");
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod failure_tests {
    use super::*;
    use crate::cdn::Server;
    use std::net::TcpListener;

    fn broken_server() -> (Arc<Cdn>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                count.fetch_add(1, Ordering::Relaxed);
                drop(stream);
            }
        });
        (
            Arc::new(Cdn::new(vec![Server {
                host,
                https: true,
                load: 0.0,
            }])),
            hits,
        )
    }

    fn job(chunks: u64) -> DepotJob {
        let file = FileEntry {
            name: "game.bin".into(),
            size: chunks,
            sha: vec![1; 20],
            chunks: (0..chunks)
                .map(|i| Chunk {
                    sha: vec![i as u8; 20],
                    offset: i,
                    size: 1,
                    compressed: 1,
                })
                .collect(),
            directory: false,
            executable: false,
            link: None,
        };
        DepotJob {
            depot: 1,
            manifest: Manifest {
                files: vec![file],
                ..Default::default()
            },
            key: vec![0; 32],
            old: None,
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sir-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[tokio::test]
    async fn gives_up_at_the_first_failed_chunk() {
        let (cdn, hits) = broken_server();
        let dir = temp_dir("fail-fast");
        let progress = Arc::new(Progress::default());
        progress.concurrency.store(4, Ordering::Relaxed);
        let result = install(cdn, &dir, vec![job(40)], progress).await;
        let hits = hits.load(Ordering::Relaxed);
        let _ = fs::remove_dir_all(&dir);
        assert!(matches!(result, Err(Error::Http(_))), "{result:?}");
        // 4 chunks in flight with 5 attempts each, leaving the other 36 unstarted.
        assert!(
            hits <= 24,
            "kept downloading after a failure: {hits} connections"
        );
    }

    #[tokio::test]
    async fn a_failure_while_paused_is_retried_not_fatal() {
        let (cdn, _) = broken_server();
        let dir = temp_dir("paused");
        let progress = Arc::new(Progress::default());
        progress.concurrency.store(4, Ordering::Relaxed);
        let (at, shared) = (dir.clone(), progress.clone());
        let task = tokio::spawn(async move { install(cdn, &at, vec![job(8)], shared).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        progress.paused.store(true, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(6)).await;
        let finished_while_paused = task.is_finished();
        progress.cancel.store(true, Ordering::Relaxed);
        let result = task.await.unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(!finished_while_paused, "failed while paused: {result:?}");
        assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    }
}
