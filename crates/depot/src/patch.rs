//! In-place delta patching with an optional rollback journal (`.sirjournal`).
//!
//! Files being patched are recorded as [`crate::resume::FileState::Patching`]
//! before the first write, and chunks are marked only after being flushed.
//! When enabled, the journal holds replaced byte ranges and is completed and
//! fsynced before any installed file is modified, so [`undo`] can restore the
//! previous version on cancellation.

use crate::install::{is_symlink_or_reparse, resolve_inside};
use crate::manifest::{Chunk, FileEntry};
use crate::resume::{Bits, Record, sync_dir};
use crate::{Error, Result, chunk};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const JOURNAL: &str = ".sirjournal";
const HEADER: &[u8] = b"sirjournal 1\n";
const END: &[u8] = b"complete";
/// Maximum bytes stored in a single journal entry.
const PIECE: u64 = 1 << 20;
/// Files with no unchanged chunks and size up to this limit are rebuilt anew.
const SMALL: u64 = 16 << 20;
/// Maximum memory held while untangling chunks that swapped places.
const HELD: u64 = 64 << 20;

/// Options controlling how an update modifies installed files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Patching {
    /// Writes changed chunks directly into installed files instead of building copies.
    pub in_place: bool,
    /// Saves overwritten byte ranges in `.sirjournal` until the update completes.
    pub journal: bool,
    /// Treats existing files as left by an unfinished earlier update attempt.
    pub unfinished: bool,
    /// Unix timestamp of when the installed version finished, used to detect external edits.
    pub installed_at: Option<u64>,
    /// Verifies every installed file even if it appears unchanged.
    pub check: bool,
}

pub(crate) fn journal_path(dir: &Path) -> PathBuf {
    dir.join(JOURNAL)
}

/// Returns true if an update stopped halfway through patching files in `dir`.
pub fn begun(dir: &Path) -> bool {
    Record::load(dir).is_patching() || journal_path(dir).exists()
}

/// Returns true if `f`'s chunks cover `0..f.size` with valid SHA-1 hashes and no gaps.
pub(crate) fn is_covered(f: &FileEntry) -> bool {
    let mut chunks: Vec<&Chunk> = f.chunks.iter().collect();
    chunks.sort_by_key(|c| c.offset);
    let mut at = 0;
    for c in chunks {
        if c.offset != at || c.sha.len() != 20 {
            return false;
        }
        at += c.size as u64;
    }
    at == f.size
}

/// Returns `old` if `on_disk` matches its size and was not modified after `installed_at`.
pub(crate) fn trusted<'a>(
    old: Option<&'a FileEntry>,
    on_disk: &fs::Metadata,
    installed_at: Option<u64>,
) -> Option<&'a FileEntry> {
    let changed = on_disk
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    // FAT and some network filesystems keep only 2-second timestamp granularity.
    old.filter(|o| o.size == on_disk.len() && installed_at.is_some_and(|at| changed <= at + 2))
}

/// Returns the chunks of `f` already at their target offsets in `path`, or `None` if stopped.
pub(crate) fn in_place(
    path: &Path,
    f: &FileEntry,
    known: Option<&Bits>,
    old: Option<&FileEntry>,
    stopped: impl Fn() -> bool,
) -> Result<Option<Bits>> {
    let same: std::collections::HashSet<(u64, u32, &[u8])> = old
        .iter()
        .flat_map(|o| &o.chunks)
        .map(|c| (c.offset, c.size, c.sha.as_slice()))
        .collect();
    let mut here = Bits::new(f.chunks.len());
    let mut unsure = Vec::new();
    for (i, c) in f.chunks.iter().enumerate() {
        if known.is_some_and(|k| k.get(i)) || same.contains(&(c.offset, c.size, c.sha.as_slice())) {
            here.set(i);
        } else {
            unsure.push(i);
        }
    }
    unsure.sort_by_key(|&i| f.chunks[i].offset);
    let mut file = File::open(path)?;
    let mut buf = Vec::new();
    for i in unsure {
        if stopped() {
            return Ok(None);
        }
        let c = &f.chunks[i];
        buf.resize(c.size as usize, 0);
        file.seek(SeekFrom::Start(c.offset))?;
        let found = match file.read_exact(&mut buf) {
            Ok(()) => chunk::verify(&buf, &c.sha),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => false,
            Err(e) => return Err(e.into()),
        };
        if found {
            here.set(i);
        } else if old.is_some() && known.is_none() {
            break;
        }
    }
    Ok(Some(here))
}

/// Returns true on macOS for Mach-O binaries because in-place writes invalidate signatures.
pub(crate) fn needs_new_file(path: &Path) -> bool {
    cfg!(target_os = "macos") && is_mac_program(path)
}

fn is_mac_program(path: &Path) -> bool {
    let start = File::open(path)
        .and_then(|mut f| bytes::<4>(&mut f))
        .map(u32::from_be_bytes);
    matches!(
        start,
        Ok(0xfeed_face | 0xfeed_facf | 0xcefa_edfe | 0xcffa_edfe | 0xcafe_babe | 0xcafe_babf)
    )
}

/// Returns true when rebuilding a file anew is cheaper than patching it in place.
pub(crate) fn better_anew(size: u64, stays: u64, journal: bool) -> bool {
    // With a journal each changed byte is written twice, so past 50% a copy writes less.
    if journal {
        (size - stays) * 2 >= size
    } else {
        stays == 0 && size <= SMALL
    }
}

/// Returns sorted, merged byte ranges in `0..old_len` that an update overwrites or truncates.
pub(crate) fn rewritten(f: &FileEntry, here: &Bits, old_len: u64) -> Vec<(u64, u64)> {
    let mut parts: Vec<(u64, u64)> = f
        .chunks
        .iter()
        .enumerate()
        .filter(|(i, _)| !here.get(*i))
        .map(|(_, c)| (c.offset, c.offset + c.size as u64))
        .collect();
    if old_len > f.size {
        parts.push((f.size, old_len));
    }
    parts.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (start, end) in parts
        .into_iter()
        .map(|(s, e)| (s, e.min(old_len)))
        .filter(|(s, e)| s < e)
    {
        match out.last_mut() {
            Some(last) if last.1 >= start => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// Returns true if any sorted range in `parts` overlaps `start..end`.
pub(crate) fn touches(parts: &[(u64, u64)], start: u64, end: u64) -> bool {
    let at = parts.partition_point(|p| p.1 <= start);
    parts.get(at).is_some_and(|p| p.0 < end)
}

/// Chunk copy scheduled out of a file range that is about to be overwritten.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Move {
    /// Source file index and byte offset.
    pub from: (usize, u64),
    /// Destination file index and byte offset, or `None` for a new `.sirpart` file.
    pub to: Option<(usize, u64)>,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Buffers the chunk in memory before its source range is overwritten.
    Hold(usize),
    Copy(usize),
    /// Drops the local copy because memory budget is full, forcing a download.
    Fetch(usize),
}

/// Orders chunk copies so no source range is overwritten before it is read.
pub(crate) fn order(moves: &[Move]) -> Vec<Step> {
    order_within(moves, HELD)
}

fn order_within(moves: &[Move], limit: u64) -> Vec<Step> {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Waiting,
        Open,
        Held,
        Done,
    }
    let mut sources: BTreeMap<(usize, u64), Vec<usize>> = BTreeMap::new();
    for (i, m) in moves.iter().enumerate() {
        sources.entry(m.from).or_default().push(i);
    }
    let longest = moves.iter().map(|m| m.size).max().unwrap_or(0);
    let under = |i: usize| -> Vec<usize> {
        let Some((file, to)) = moves[i].to else {
            return Vec::new();
        };
        let near = sources.range((file, to.saturating_sub(longest))..(file, to + moves[i].size));
        near.flat_map(|(_, all)| all)
            .copied()
            .filter(|&j| j != i && moves[j].from.1 + moves[j].size > to)
            .collect()
    };
    let mut state = vec![State::Waiting; moves.len()];
    let mut steps = Vec::with_capacity(moves.len());
    let mut held = 0;
    for first in 0..moves.len() {
        let mut stack = vec![first];
        while let Some(&i) = stack.last() {
            if state[i] == State::Waiting {
                state[i] = State::Open;
                stack.extend(under(i).into_iter().filter(|&j| state[j] == State::Waiting));
                continue;
            }
            stack.pop();
            if state[i] == State::Done {
                continue;
            }
            for j in under(i) {
                if state[j] != State::Open {
                    continue;
                }
                if held + moves[j].size <= limit {
                    held += moves[j].size;
                    state[j] = State::Held;
                    steps.push(Step::Hold(j));
                } else {
                    state[j] = State::Done;
                    steps.push(Step::Fetch(j));
                }
            }
            if state[i] == State::Held {
                held -= moves[i].size;
            }
            state[i] = State::Done;
            steps.push(Step::Copy(i));
        }
    }
    steps
}

/// File ranges to back up into the journal before patching.
pub(crate) struct Original {
    /// Relative path from the manifest.
    pub name: String,
    pub path: PathBuf,
    /// Sorted byte ranges from [`rewritten`].
    pub parts: Vec<(u64, u64)>,
}

/// Saves overwritten byte ranges to `.sirjournal`. Returns `false` if stopped early.
pub(crate) fn write_journal(
    dir: &Path,
    files: &[Original],
    stopped: impl Fn() -> bool,
) -> Result<bool> {
    let path = journal_path(dir);
    let mut out = BufWriter::with_capacity(PIECE as usize, File::create(&path)?);
    out.write_all(HEADER)?;
    let mut buf = Vec::new();
    for f in files {
        let mut from = File::open(&f.path)?;
        let meta = from.metadata()?;
        let changed = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        let pieces: Vec<(u64, u32)> = f
            .parts
            .iter()
            .flat_map(|&(start, end)| {
                (start..end)
                    .step_by(PIECE as usize)
                    .map(move |at| (at, (end - at).min(PIECE) as u32))
            })
            .collect();
        out.write_all(&(f.name.len() as u32).to_le_bytes())?;
        out.write_all(f.name.as_bytes())?;
        out.write_all(&meta.len().to_le_bytes())?;
        out.write_all(&changed.as_secs().to_le_bytes())?;
        out.write_all(&changed.subsec_nanos().to_le_bytes())?;
        out.write_all(&(pieces.len() as u32).to_le_bytes())?;
        for (at, len) in pieces {
            if stopped() {
                drop(out);
                fs::remove_file(&path)?;
                return Ok(false);
            }
            buf.resize(len as usize, 0);
            from.seek(SeekFrom::Start(at))?;
            from.read_exact(&mut buf)?;
            out.write_all(&at.to_le_bytes())?;
            out.write_all(&len.to_le_bytes())?;
            out.write_all(&Sha1::digest(&buf))?;
            out.write_all(&buf)?;
        }
    }
    // Write the completion marker only after all preceding data is synced to disk.
    out.write_all(&u32::MAX.to_le_bytes())?;
    out.flush()?;
    let mut file = out.into_inner().map_err(|e| Error::Io(e.into_error()))?;
    file.sync_all()?;
    file.write_all(END)?;
    file.sync_all()?;
    sync_dir(dir)?;
    Ok(true)
}

struct Saved {
    name: String,
    len: u64,
    changed: SystemTime,
    /// `(file_offset, length, sha1, journal_offset)`.
    pieces: Vec<(u64, u32, [u8; 20], u64)>,
}

fn bytes<const N: usize>(from: &mut impl Read) -> std::io::Result<[u8; N]> {
    let mut b = [0; N];
    from.read_exact(&mut b)?;
    Ok(b)
}

fn read_journal(dir: &Path) -> std::io::Result<Option<Vec<Saved>>> {
    let file = match File::open(journal_path(dir)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let size = file.metadata()?.len();
    let mut from = BufReader::new(file);
    let mut read = || -> std::io::Result<Option<Vec<Saved>>> {
        if bytes::<{ HEADER.len() }>(&mut from)? != HEADER {
            return Ok(None);
        }
        let mut files = Vec::new();
        loop {
            let name_len = u32::from_le_bytes(bytes(&mut from)?);
            if name_len == u32::MAX {
                return Ok((bytes::<{ END.len() }>(&mut from)? == END).then_some(files));
            }
            if name_len as u64 > size {
                return Ok(None);
            }
            let mut name = vec![0; name_len as usize];
            from.read_exact(&mut name)?;
            let Ok(name) = String::from_utf8(name) else {
                return Ok(None);
            };
            let len = u64::from_le_bytes(bytes(&mut from)?);
            let secs = u64::from_le_bytes(bytes(&mut from)?);
            let nanos = u32::from_le_bytes(bytes(&mut from)?);
            if nanos >= 1_000_000_000 {
                return Ok(None);
            }
            let Some(changed) = UNIX_EPOCH.checked_add(Duration::new(secs, nanos)) else {
                return Ok(None);
            };
            let mut pieces = Vec::new();
            for _ in 0..u32::from_le_bytes(bytes(&mut from)?) {
                let at = u64::from_le_bytes(bytes(&mut from)?);
                let len = u32::from_le_bytes(bytes(&mut from)?);
                let sha = bytes(&mut from)?;
                pieces.push((at, len, sha, from.stream_position()?));
                from.seek_relative(len as i64)?;
            }
            files.push(Saved {
                name,
                len,
                changed,
                pieces,
            });
        }
    };
    match read() {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        done => done,
    }
}

/// Returns true if a completed journal exists in `dir`.
pub(crate) fn has_journal(dir: &Path) -> std::io::Result<bool> {
    Ok(read_journal(dir)?.is_some())
}

/// Removes the journal file if present.
pub fn remove_journal(dir: &Path) -> std::io::Result<()> {
    match fs::remove_file(journal_path(dir)) {
        Ok(()) => sync_dir(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Restores files from `.sirjournal`. Returns `false` if patched without a journal.
pub fn undo(dir: &Path) -> Result<bool> {
    let Some(files) = read_journal(dir)? else {
        remove_journal(dir)?;
        return Ok(!Record::load(dir).is_patching());
    };
    let mut journal = File::open(journal_path(dir))?;
    let mut buf = Vec::new();
    // Pre-verify every target and journal piece before clearing `.sirresume`,
    // otherwise a failed rollback would lose resume state.
    for f in &files {
        let path = resolve_inside(dir, &f.name)?;
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !is_symlink_or_reparse(&m)) {
            return Err(Error::Format(format!(
                "{} is gone, so the update can't be taken back",
                f.name
            )));
        }
        for (_, len, sha, pos) in &f.pieces {
            buf.resize(*len as usize, 0);
            journal.seek(SeekFrom::Start(*pos))?;
            journal.read_exact(&mut buf)?;
            if !chunk::verify(&buf, sha) {
                return Err(Error::Format(format!(
                    "the update journal is damaged ({})",
                    f.name
                )));
            }
        }
    }
    Record::default().save(dir)?;
    for f in &files {
        let path = resolve_inside(dir, &f.name)?;
        let mut to = OpenOptions::new().write(true).open(&path)?;
        for (at, len, _, pos) in &f.pieces {
            buf.resize(*len as usize, 0);
            journal.seek(SeekFrom::Start(*pos))?;
            journal.read_exact(&mut buf)?;
            to.seek(SeekFrom::Start(*at))?;
            to.write_all(&buf)?;
        }
        to.set_len(f.len)?;
        to.set_modified(f.changed)?;
        to.sync_all()?;
    }
    drop(journal);
    remove_journal(dir)?;
    Record::remove(dir);
    tracing::info!(
        "took back an unfinished update: {} files as they were",
        files.len()
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::{DepotJob, Progress, Report, update};
    use crate::{Cdn, Manifest};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    fn data(id: usize) -> Vec<u8> {
        (0..200 + id * 37 % 900)
            .map(|b| (b * 7 + id * 31 + b / 251) as u8)
            .collect()
    }

    fn content(ids: &[usize]) -> Vec<u8> {
        ids.iter().flat_map(|&id| data(id)).collect()
    }

    fn entry(name: &str, ids: &[usize]) -> FileEntry {
        let mut at = 0;
        let mut chunks: Vec<Chunk> = ids
            .iter()
            .map(|&id| {
                let d = data(id);
                let c = Chunk {
                    sha: Sha1::digest(&d).to_vec(),
                    offset: at,
                    size: d.len() as u32,
                    compressed: d.len() as u32,
                };
                at += d.len() as u64;
                c
            })
            .collect();
        chunks.reverse();
        FileEntry {
            name: name.into(),
            size: at,
            sha: Sha1::digest(content(ids)).to_vec(),
            chunks,
            directory: false,
            executable: false,
            link: None,
        }
    }

    type Files<'a> = &'a [(&'a str, &'a [usize])];

    fn manifest(files: Files) -> Manifest {
        Manifest {
            files: files.iter().map(|(n, ids)| entry(n, ids)).collect(),
            ..Default::default()
        }
    }

    fn write(dir: &Path, files: Files) {
        for (name, ids) in files {
            fs::write(dir.join(name), content(ids)).unwrap();
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sir-patch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SERVER: &str = "server.bin";

    async fn run(
        dir: &Path,
        old: Files<'_>,
        new: Files<'_>,
        server: &[usize],
        how: Patching,
    ) -> (Result<Report>, Arc<Progress>) {
        write(dir, &[(SERVER, server)]);
        let mut old = manifest(old);
        old.files.insert(0, entry(SERVER, server));
        let job = DepotJob {
            depot: 1,
            manifest: manifest(new),
            key: vec![0; 32],
            old: Some(old),
        };
        let progress = Arc::new(Progress::default());
        (
            update(
                Arc::new(Cdn::new(Vec::new())),
                dir,
                vec![job],
                how,
                progress.clone(),
            )
            .await,
            progress,
        )
    }

    fn written(p: &Progress) -> usize {
        p.written.load(Ordering::Relaxed) as usize
    }

    fn how(journal: bool) -> Patching {
        Patching {
            in_place: true,
            journal,
            installed_at: Some(u64::MAX - 2),
            ..Default::default()
        }
    }

    fn assert_files(dir: &Path, files: Files) {
        for (name, ids) in files {
            assert!(
                fs::read(dir.join(name)).unwrap() == content(ids),
                "{name} is wrong"
            );
        }
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != SERVER)
            .collect();
        names.sort();
        let mut want: Vec<&str> = files.iter().map(|f| f.0).collect();
        want.sort();
        assert_eq!(names, want);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn writes_only_what_changed() {
        let old: Files = &[
            ("a.pak", &[10, 11, 12, 13, 14, 15]),
            ("same.pak", &[6, 7]),
            ("gone.pak", &[8]),
        ];
        for new in [
            &[10, 11, 912, 13, 14, 15][..],
            &[10, 11, 12, 13, 14, 15, 21, 22],
            &[10, 11, 12, 13, 14],
            &[10, 11, 12, 13, 20],
        ] {
            for journal in [false, true] {
                let dir = temp("changed");
                write(&dir, old);
                let new: Files = &[("a.pak", new), ("same.pak", &[6, 7]), ("new.pak", &[23])];
                let (r, p) = run(&dir, old, new, &[912, 20, 21, 22, 23], how(journal)).await;
                let r = r.unwrap();
                assert_files(&dir, new);
                assert_eq!((r.patched, r.skipped, r.removed), (1, 1, 2), "{new:?}");
                let fresh: Vec<usize> = new[0].1.iter().copied().filter(|&id| id >= 20).collect();
                assert_eq!(
                    written(&p),
                    content(&fresh).len() + data(23).len(),
                    "{new:?}"
                );
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }

    fn remove_parts(dir: &Path) {
        for part in ["a.pak.sirpart", "b.pak.sirpart"] {
            let _ = fs::remove_file(dir.join(part));
        }
    }

    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) % n as u64) as usize
        }
    }

    fn next_version(rng: &mut Rng, old: &[usize], fresh: &mut usize) -> Vec<usize> {
        let mut new = old.to_vec();
        for _ in 0..1 + rng.below(2) {
            let at = rng.below(new.len() + 1);
            match rng.below(5) {
                0 => {
                    new.insert(at, *fresh);
                    *fresh += 1;
                }
                1 if at < new.len() => {
                    new.remove(at);
                }
                2 if at < new.len() => {
                    new[at] = *fresh;
                    *fresh += 1;
                }
                3 if at < new.len() => {
                    let other = rng.below(new.len());
                    new.swap(at, other);
                }
                _ => {
                    if !old.is_empty() {
                        new.insert(at, old[rng.below(old.len())]);
                    }
                }
            }
        }
        new
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 6)]
    async fn any_update_can_be_interrupted_continued_and_taken_back() {
        let all =
            futures_util::future::join_all((1..=6).map(|seed| tokio::spawn(random_updates(seed))))
                .await;
        let sum = all
            .into_iter()
            .map(|r| r.unwrap())
            .fold([0; 3], |a, b| [a[0] + b[0], a[1] + b[1], a[2] + b[2]]);
        assert!(sum[0] > 50 && sum[1] > 40 && sum[2] > 8, "{sum:?}");
    }

    async fn random_updates(seed: u64) -> [usize; 3] {
        let mut rng = Rng(seed);
        let name = format!("any{seed}");
        let (mut interrupted, mut patched, mut taken_back) = (0, 0, 0);
        for round in 0..14 {
            let journal = round % 3 > 0;
            let dir = temp(&name);
            let mut fresh = 100;
            let (a, b): (Vec<usize>, Vec<usize>) = (
                (0..20 + rng.below(30)).collect(),
                (50..50 + rng.below(12)).collect(),
            );
            let (a2, b2) = (
                next_version(&mut rng, &a, &mut fresh),
                next_version(&mut rng, &b, &mut fresh),
            );
            let (a3, b3) = (
                next_version(&mut rng, &a2, &mut fresh),
                next_version(&mut rng, &b2, &mut fresh),
            );
            let server: Vec<usize> = (100..fresh).collect();
            let v1: Files = &[("a.pak", &a), ("b.pak", &b)];
            let (a2, b2) = if round % 5 == 0 {
                (a2.iter().chain(&b).copied().collect(), b2)
            } else {
                (a2, b2)
            };
            let v2: Files = &[("a.pak", &a2), ("b.pak", &b2)];
            let v3: Files = &[("a.pak", &a3), ("b.pak", &b3)];
            write(&dir, v1);
            let before: Vec<_> = v1
                .iter()
                .map(|f| fs::metadata(dir.join(f.0)).unwrap().modified().unwrap())
                .collect();

            let new: Vec<usize> = a2
                .iter()
                .chain(&b2)
                .copied()
                .filter(|&id| id >= 100)
                .collect();
            if !new.is_empty() {
                let missing = new[rng.below(new.len())];
                let some: Vec<usize> = server.iter().copied().filter(|&id| id != missing).collect();
                assert!(run(&dir, v1, v2, &some, how(journal)).await.0.is_err());
                interrupted += 1;
                let how = Patching {
                    unfinished: true,
                    ..how(journal)
                };
                match if journal {
                    [0, 1, 1, 3][rng.below(4)]
                } else {
                    rng.below(4)
                } {
                    0 => {
                        let all: Vec<usize> = server
                            .iter()
                            .copied()
                            .chain((0..100).filter(|_| !journal))
                            .collect();
                        run(&dir, v1, v3, &all, how).await.0.unwrap();
                        remove_parts(&dir);
                        assert_files(&dir, v3);
                        continue;
                    }
                    1 if begun(&dir) => {
                        assert_eq!(undo(&dir).unwrap(), journal);
                        if journal {
                            remove_parts(&dir);
                            assert_files(&dir, v1);
                            let after: Vec<_> = v1
                                .iter()
                                .map(|f| fs::metadata(dir.join(f.0)).unwrap().modified().unwrap())
                                .collect();
                            assert_eq!(before, after);
                            taken_back += 1;
                        }
                    }
                    2 => {
                        let anew = Patching {
                            in_place: false,
                            ..how
                        };
                        run(&dir, v1, v2, &server, anew).await.0.unwrap();
                        assert_files(&dir, v2);
                        continue;
                    }
                    _ => {}
                }
                let r = run(&dir, v1, v2, &server, how).await.0.unwrap();
                patched += r.patched;
            } else {
                patched += run(&dir, v1, v2, &server, how(journal))
                    .await
                    .0
                    .unwrap()
                    .patched;
            }
            assert_files(&dir, v2);
            run(&dir, v2, v3, &server, how(!journal)).await.0.unwrap();
            assert_files(&dir, v3);
            let _ = fs::remove_dir_all(&dir);
        }
        let _ = fs::remove_dir_all(temp(&name));
        [interrupted, patched, taken_back]
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn continuing_writes_only_the_rest() {
        let dir = temp("rest");
        let old: Files = &[("a.pak", &[0, 1, 2, 3, 4, 5, 6, 7])];
        let new: Files = &[("a.pak", &[0, 1, 2, 3, 4, 5, 6, 7, 20, 21, 22])];
        write(&dir, old);
        assert!(run(&dir, old, new, &[20, 21], how(false)).await.0.is_err());
        assert!(begun(&dir));
        let (r, p) = run(
            &dir,
            old,
            new,
            &[22],
            Patching {
                unfinished: true,
                ..how(false)
            },
        )
        .await;
        assert_eq!(
            r.unwrap().resumed_bytes as usize,
            content(&[0, 1, 2, 3, 4, 5, 6, 7, 20, 21]).len()
        );
        assert_eq!(written(&p), data(22).len());
        assert_files(&dir, new);
        assert!(!begun(&dir));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_changed_by_a_mod_is_checked_first() {
        let old: Files = &[("a.pak", &[0, 1, 2, 3, 4, 5])];
        let new: Files = &[("a.pak", &[0, 1, 2, 3, 4, 20])];
        for (installed_at, right) in [(Some(0), true), (None, true), (Some(u64::MAX - 2), false)] {
            let dir = temp("mod");
            write(&dir, old);
            let mut modded = content(old[0].1);
            modded[5] ^= 1;
            fs::write(dir.join("a.pak"), modded).unwrap();
            let (r, _) = run(
                &dir,
                old,
                new,
                &[20, 0],
                Patching {
                    installed_at,
                    ..how(false)
                },
            )
            .await;
            assert_eq!(r.unwrap().patched, 1);
            assert_eq!(
                fs::read(dir.join("a.pak")).unwrap() == content(new[0].1),
                right
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_file_is_repaired() {
        let files: Files = &[("a.pak", &[10, 11, 12, 13, 14, 15]), ("b.pak", &[1, 2])];
        for in_place in [true, false] {
            let dir = temp("repair");
            write(&dir, files);
            let mut damaged = content(files[0].1);
            damaged[5] ^= 1;
            fs::write(dir.join("a.pak"), damaged).unwrap();
            let (r, p) = run(
                &dir,
                files,
                files,
                &[10],
                Patching {
                    in_place,
                    check: true,
                    ..how(true)
                },
            )
            .await;
            assert_eq!(r.unwrap().skipped, 1);
            assert_files(&dir, files);
            assert_eq!(
                written(&p),
                if in_place {
                    data(10).len()
                } else {
                    content(files[0].1).len()
                }
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn notes_of_an_update_someone_else_finished_dont_count() {
        let dir = temp("else");
        let old: Files = &[("a.pak", &[10, 11, 12, 13, 14, 15, 16, 17])];
        let new: Files = &[("a.pak", &[10, 11, 12, 13, 14, 15, 20, 21])];
        write(&dir, old);
        assert!(run(&dir, old, new, &[20], how(true)).await.0.is_err());
        assert!(journal_path(&dir).exists() && begun(&dir));
        write(&dir, old);
        run(&dir, old, new, &[20, 21], how(true)).await.0.unwrap();
        assert_files(&dir, new);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_crash_while_completing_goes_forward() {
        for journal in [false, true] {
            let dir = temp("completing");
            let old: Files = &[("a.pak", &[10, 11, 12, 13, 14, 15]), ("small.bin", &[6])];
            let new: Files = &[
                ("a.pak", &[10, 11, 12, 13, 20]),
                ("small.bin", &[21]),
                ("z.bin", &[22]),
            ];
            write(&dir, old);
            fs::create_dir(dir.join("z.bin")).unwrap();
            assert!(
                run(&dir, old, new, &[20, 21, 22], how(journal))
                    .await
                    .0
                    .is_err()
            );
            assert_eq!(fs::read(dir.join("small.bin")).unwrap(), data(21));
            assert!(!undo(&dir).unwrap() && begun(&dir));
            fs::remove_dir(dir.join("z.bin")).unwrap();
            let (r, p) = run(
                &dir,
                old,
                new,
                &[],
                Patching {
                    unfinished: true,
                    ..how(journal)
                },
            )
            .await;
            r.unwrap();
            assert_eq!(written(&p), 0);
            assert_files(&dir, new);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelled_before_the_first_write_nothing_changes() {
        let dir = temp("early");
        let old: Files = &[("a.pak", &[0, 1, 2, 3, 4, 5])];
        write(&dir, old);
        let progress = Arc::new(Progress::default());
        progress.cancel.store(true, Ordering::Relaxed);
        let job = DepotJob {
            depot: 1,
            manifest: manifest(&[("a.pak", &[0, 1, 2, 3, 4, 5, 20])]),
            key: vec![0; 32],
            old: Some(manifest(old)),
        };
        let r = update(
            Arc::new(Cdn::new(Vec::new())),
            &dir,
            vec![job],
            how(true),
            progress,
        )
        .await;
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        assert_files(&dir, old);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn too_little_room_is_noticed_before_anything_changes() {
        let dir = temp("room");
        let old: Files = &[("a.pak", &[0, 1, 2, 3, 4, 5])];
        write(&dir, old);
        let mut new = manifest(&[("a.pak", &[0, 1, 2, 3, 4, 20])]);
        new.files.push(FileEntry {
            size: 1 << 60,
            ..entry("huge.pak", &[21])
        });
        let job = DepotJob {
            depot: 1,
            manifest: new,
            key: vec![0; 32],
            old: Some(manifest(old)),
        };
        let r = update(
            Arc::new(Cdn::new(Vec::new())),
            &dir,
            vec![job],
            how(true),
            Arc::new(Progress::default()),
        )
        .await;
        assert!(matches!(r, Err(Error::NoSpace(_))), "{r:?}");
        assert_files(&dir, old);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_incomplete_journal_is_never_used() {
        let dir = temp("cut");
        write(&dir, &[("a.pak", &[0, 1, 2])]);
        let original = Original {
            name: "a.pak".into(),
            path: dir.join("a.pak"),
            parts: vec![(100, 300), (400, 500)],
        };
        assert!(write_journal(&dir, &[original], || false).unwrap());
        let whole = fs::read(journal_path(&dir)).unwrap();
        assert!(whole.len() < 300 + 150, "{} bytes", whole.len());
        fs::write(dir.join("a.pak"), b"patched").unwrap();
        for len in 0..whole.len() {
            fs::write(journal_path(&dir), &whole[..len]).unwrap();
            assert!(!has_journal(&dir).unwrap(), "cut to {len} bytes");
        }
        undo(&dir).unwrap();
        assert_eq!(fs::read(dir.join("a.pak")).unwrap(), b"patched");
        assert!(!journal_path(&dir).exists());

        // Damaged journal is refused and kept along with resume state.
        let mut damaged = whole.clone();
        damaged[150] ^= 1;
        fs::write(journal_path(&dir), damaged).unwrap();
        let mut rec = Record::default();
        rec.mark_chunk([1; 20], 1, 0);
        rec.save(&dir).unwrap();
        assert!(undo(&dir).is_err() && begun(&dir));
        assert!(Record::path(&dir).exists());

        for _ in 0..2 {
            fs::write(journal_path(&dir), &whole).unwrap();
            assert!(undo(&dir).unwrap());
        }
        let back = fs::read(dir.join("a.pak")).unwrap();
        let was = content(&[0, 1, 2]);
        assert!(
            back.len() == was.len()
                && back[100..300] == was[100..300]
                && back[400..500] == was[400..500]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_missing_target_keeps_resume_record() {
        let dir = temp("missing-target");
        write(&dir, &[("a.pak", &[0, 1, 2])]);
        let original = Original {
            name: "a.pak".into(),
            path: dir.join("a.pak"),
            parts: vec![(0, 100)],
        };
        assert!(write_journal(&dir, &[original], || false).unwrap());
        let mut rec = Record::default();
        rec.mark_chunk([2; 20], 1, 0);
        rec.save(&dir).unwrap();
        fs::remove_file(dir.join("a.pak")).unwrap();
        assert!(undo(&dir).is_err());
        assert!(Record::path(&dir).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_journal_timestamp_does_not_panic() {
        let dir = temp("bad-ts");
        let mut raw = Vec::new();
        raw.extend_from_slice(HEADER);
        raw.extend_from_slice(&5u32.to_le_bytes());
        raw.extend_from_slice(b"a.pak");
        raw.extend_from_slice(&10u64.to_le_bytes());
        raw.extend_from_slice(&u64::MAX.to_le_bytes());
        raw.extend_from_slice(&1_000_000_000u32.to_le_bytes());
        raw.extend_from_slice(&0u32.to_le_bytes());
        raw.extend_from_slice(&u32::MAX.to_le_bytes());
        raw.extend_from_slice(END);
        fs::write(journal_path(&dir), &raw).unwrap();
        assert!(!has_journal(&dir).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    fn carry_out(moves: &[Move], len: usize, steps: &[Step]) -> usize {
        let old: Vec<u32> = (0..len as u32).collect();
        let mut now = old.clone();
        let part = |m: &Move| m.from.1 as usize..(m.from.1 + m.size) as usize;
        let mut held: std::collections::HashMap<usize, Vec<u32>> = Default::default();
        let (mut copied, mut lost) = (vec![0; moves.len()], 0);
        for s in steps {
            match *s {
                Step::Hold(i) => {
                    held.insert(i, now[part(&moves[i])].to_vec());
                }
                Step::Copy(i) => {
                    let d = held
                        .remove(&i)
                        .unwrap_or_else(|| now[part(&moves[i])].to_vec());
                    assert_eq!(d, old[part(&moves[i])]);
                    let to = moves[i].to.unwrap().1 as usize;
                    now[to..to + d.len()].copy_from_slice(&d);
                    copied[i] += 1;
                }
                Step::Fetch(i) => {
                    copied[i] += 1;
                    lost += 1;
                }
            }
        }
        assert!(copied.iter().all(|&n| n == 1));
        lost
    }

    #[test]
    fn moved_chunks_are_copied_before_they_are_overwritten() {
        for (from, to) in [(0, 3), (3, 0)] {
            let moves: Vec<Move> = (0..50_000)
                .map(|i| Move {
                    from: (0, i * 10 + from),
                    to: Some((0, i * 10 + to)),
                    size: 10,
                })
                .collect();
            let steps = order_within(&moves, 0);
            assert_eq!(carry_out(&moves, 500_003, &steps), 0);
        }
        let mut rng = Rng(3);
        for _ in 0..200 {
            let mut to: Vec<u64> = (0..40).collect();
            for i in 0..to.len() {
                to.swap(i, rng.below(40));
            }
            let shift = rng.below(10) as u64;
            let moves: Vec<Move> = to
                .iter()
                .enumerate()
                .map(|(i, &t)| Move {
                    from: (0, i as u64 * 10),
                    to: Some((0, t * 10 + shift)),
                    size: 10,
                })
                .collect();
            assert_eq!(carry_out(&moves, 420, &order_within(&moves, u64::MAX)), 0);
            carry_out(&moves, 420, &order_within(&moves, 0));
        }
        let swap = [
            Move {
                from: (0, 0),
                to: Some((0, 10)),
                size: 10,
            },
            Move {
                from: (0, 10),
                to: Some((0, 0)),
                size: 10,
            },
        ];
        assert_eq!(order_within(&swap, 10).len(), 3);
        assert_eq!(carry_out(&swap, 20, &order_within(&swap, 9)), 1);
    }

    #[test]
    fn finds_the_parts_that_change() {
        let f = entry("a", &[0, 1, 2]);
        let mut here = Bits::new(3);
        here.set(1);
        let (one, two, end) = (data(0).len() as u64, content(&[0, 1]).len() as u64, f.size);
        assert_eq!(rewritten(&f, &here, end), [(0, one), (two, end)]);
        assert_eq!(rewritten(&f, &here, two + 5), [(0, one), (two, two + 5)]);
        assert_eq!(rewritten(&f, &here, end + 9), [(0, one), (two, end + 9)]);
        let parts = [(10, 20), (30, 40)];
        assert!(
            touches(&parts, 0, 11)
                && touches(&parts, 19, 25)
                && touches(&parts, 5, 50)
                && touches(&parts, 35, 36)
        );
        assert!(!touches(&parts, 0, 10) && !touches(&parts, 20, 30) && !touches(&parts, 40, 50));
        assert!(is_covered(&f));
        let gap = FileEntry {
            size: f.size + 1,
            ..f.clone()
        };
        assert!(!is_covered(&gap));
    }

    #[test]
    fn a_new_copy_when_that_is_less_work() {
        const GB: u64 = 1 << 30;
        assert!(!better_anew(100 * GB, 96 * GB, true) && !better_anew(100 * GB, 96 * GB, false));
        assert!(better_anew(100 * GB, 10 * GB, true) && !better_anew(100 * GB, 10 * GB, false));
        assert!(better_anew(1 << 20, 0, false) && !better_anew(100 * GB, 0, false));
    }

    #[test]
    fn knows_mac_programs() {
        let dir = temp("mach");
        for (bytes, program) in [
            (&[0xcf, 0xfa, 0xed, 0xfe, 7][..], true),
            (&[0xca, 0xfe, 0xba, 0xbe], true),
            (b"MZ\x90\0", false),
            (b"x", false),
        ] {
            fs::write(dir.join("f"), bytes).unwrap();
            assert_eq!(is_mac_program(&dir.join("f")), program);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
