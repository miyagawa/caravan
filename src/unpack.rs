//! Archive extraction (tar.gz, tar.bz2, tar, zip) in pure Rust, with path sanitizing.
//!
//! Entries that would land outside the unpack directory (absolute paths, `..`, paths
//! through a symlink, symlinks whose target leaves it) and special files are not
//! extracted; each one is named in the warnings `take_warnings` returns, never dropped
//! silently.

use crate::platform;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

fn safe_rel(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => out.push(s),
            Component::CurDir => {}
            _ => return None, // absolute, .., prefix
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

/// What an archive holds, by its first bytes (by its name when they don't say)
#[derive(Debug, PartialEq)]
enum Kind {
    Zip,
    TarGz,
    TarBz2,
    Tar,
}

/// The names cpanm unpacks: `.zip` with unzip, anything else with tar, whose own sniffing
/// takes gzip, bzip2 and plain tar whatever the file is called (.tar.gz, .tgz, .tar.bz2,
/// .tbz, .tbz2, .tar)
fn kind(file: &Path) -> Result<Kind> {
    let mut magic = [0u8; 6];
    let mut n = 0;
    let mut f = File::open(file).with_context(|| format!("opening {}", file.display()))?;
    while n < magic.len() {
        match f.read(&mut magic[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(match &magic[..n] {
        [0x1f, 0x8b, ..] => Kind::TarGz,
        [b'B', b'Z', b'h', ..] => Kind::TarBz2,
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => Kind::Zip,
        [0xfd, b'7', b'z', b'X', b'Z', 0] => bail!("{}: xz-compressed archives aren't supported", file.display()),
        _ => {
            let lower = file.to_string_lossy().to_ascii_lowercase();
            if lower.ends_with(".zip") {
                Kind::Zip
            } else if lower.ends_with(".gz") || lower.ends_with(".tgz") {
                Kind::TarGz
            } else if lower.ends_with(".bz2") || lower.ends_with(".tbz") || lower.ends_with(".tbz2") {
                Kind::TarBz2
            } else {
                Kind::Tar
            }
        }
    })
}

/// The decompressed tar stream of `file`. Gzip may come in several members (as from
/// `cat a.gz b.gz` or pigz), all of which are read.
fn tar_reader(file: &Path, kind: &Kind) -> Result<Box<dyn Read>> {
    if *kind == Kind::TarBz2 {
        return Ok(Box::new(Bzip2Streams::new(std::fs::read(file).with_context(|| format!("reading {}", file.display()))?)));
    }
    let f = BufReader::new(File::open(file).with_context(|| format!("opening {}", file.display()))?);
    Ok(match kind {
        Kind::TarGz => Box::new(flate2::read::MultiGzDecoder::new(f)),
        _ => Box::new(f),
    })
}

/// bzip2-rs stops at the end of the first bzip2 stream, so a file of several (pbzip2's,
/// or `cat a.bz2 b.bz2`) is decoded stream by stream. Each stream starts on a byte
/// boundary with "BZh", the level, and a block's or the end's 48-bit magic; that's 10
/// fixed bytes, which compressed data doesn't otherwise hold at a byte boundary (and if
/// it did, the stream cut there would fail to decode: an error, not missing files).
struct Bzip2Streams {
    data: Vec<u8>,
    /// where each stream starts, the next first
    starts: std::collections::VecDeque<usize>,
    cur: Option<bzip2_rs::DecoderReader<std::io::Cursor<Vec<u8>>>>,
}

impl Bzip2Streams {
    fn new(data: Vec<u8>) -> Bzip2Streams {
        const BLOCK: [u8; 6] = [0x31, 0x41, 0x59, 0x26, 0x53, 0x59];
        const END: [u8; 6] = [0x17, 0x72, 0x45, 0x38, 0x50, 0x90];
        let starts = data.windows(10).enumerate().filter(|(i, w)| *i == 0 || (w[..3] == *b"BZh" && (b'1'..=b'9').contains(&w[3]) && (w[4..] == BLOCK || w[4..] == END))).map(|(i, _)| i).collect();
        Bzip2Streams { data, starts, cur: None }
    }
}

impl Read for Bzip2Streams {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.cur.is_none() {
                let Some(start) = self.starts.pop_front() else { return Ok(0) };
                let end = self.starts.front().copied().unwrap_or(self.data.len());
                self.cur = Some(bzip2_rs::DecoderReader::new(std::io::Cursor::new(self.data[start..end].to_vec())));
            }
            let n = self.cur.as_mut().unwrap().read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            self.cur = None;
        }
    }
}

/// The archive's name without its extension: the directory an archive without a root
/// directory is unpacked into
fn archive_stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [".tar.gz", ".tar.bz2", ".tar.z", ".tgz", ".tbz2", ".tbz", ".tar", ".zip", ".gz", ".bz2"] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// Warnings from unpacks, by the directory returned, until `take_warnings` collects them
static WARNINGS: Mutex<Option<HashMap<PathBuf, Vec<String>>>> = Mutex::new(None);

/// The warnings (entries not unpacked, and why) from the unpack that returned `dir`
pub fn take_warnings(dir: &Path) -> Vec<String> {
    WARNINGS.lock().unwrap().as_mut().and_then(|m| m.remove(dir)).unwrap_or_default()
}

/// A top-level name in the archive, and whether it's a directory
type Tops = Vec<(String, bool)>;

fn add_top(tops: &mut Tops, rel: &Path, is_dir: bool) {
    let name = rel.components().next().unwrap().as_os_str().to_string_lossy().into_owned();
    let is_dir = is_dir || rel.components().count() > 1;
    match tops.iter_mut().find(|(n, _)| *n == name) {
        Some(t) => t.1 |= is_dir,
        None => tops.push((name, is_dir)),
    }
}

/// Unpack `file` into `dest_dir`; returns the directory to build in. As in cpanm, that's
/// the archive's (first) root directory. An archive without one (its files at the top, as
/// Makefile.PL or lib/) is put in a directory named after the archive. Entries not
/// unpacked for safety are listed by `take_warnings` with the returned directory.
pub fn unpack(file: &Path, dest_dir: &Path, settings: &crate::settings::Settings) -> Result<PathBuf> {
    let name = file.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let mut warn = vec![];
    let tops = match kind(file)? {
        Kind::Zip => unzip(file, dest_dir, &mut warn)?,
        k => untar(tar_reader(file, &k)?, dest_dir, &mut warn, !settings.disabled("par-unpack"))?,
    };
    let dir = pick_root(&name, dest_dir, &tops)?;
    let mut w = WARNINGS.lock().unwrap();
    let m = w.get_or_insert_with(HashMap::new);
    if warn.is_empty() {
        m.remove(&dir);
    } else {
        m.insert(dir.clone(), warn.into_iter().map(|w| format!("{name}: {w}")).collect());
    }
    Ok(dir)
}

/// The directory to build in: the root directory, or (when there's none, or the build
/// files are at the top) a new one named after the archive with all the entries moved in
fn pick_root(name: &str, dest: &Path, tops: &Tops) -> Result<PathBuf> {
    let build_file_at_top = tops.iter().any(|(n, d)| !d && matches!(n.as_str(), "Makefile.PL" | "Build.PL" | "META.json" | "META.yml" | "cpanfile" | "dist.ini"));
    if tops.is_empty() {
        bail!("Failed to unpack {name}: no directory");
    }
    if !build_file_at_top && let Some((root, _)) = tops.iter().find(|(_, d)| *d) {
        return Ok(dest.join(root));
    }
    let stem = archive_stem(name);
    let stem = if stem.is_empty() || stem.starts_with('.') { "dist" } else { stem };
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dest.join(format!(".caravan-wrap-{}-{}", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    for (n, _) in tops {
        crate::platform::rename(dest.join(n), tmp.join(n)).with_context(|| format!("moving {n} under {stem}"))?;
    }
    let out = dest.join(stem);
    // left by an earlier unpack of the same archive
    if let Ok(m) = std::fs::symlink_metadata(&out) {
        if m.is_dir() {
            std::fs::remove_dir_all(&out)?;
        } else {
            std::fs::remove_file(&out)?;
        }
    }
    crate::platform::rename(&tmp, &out).with_context(|| format!("moving entries to {}", out.display()))?;
    Ok(out)
}

/// The contents of the first file directly under the archive's root directory (or at its
/// top, in an archive without one) whose name `want` accepts (caravan diff reads Changes this
/// way, without unpacking).
pub fn read_top_file(file: &Path, want: impl Fn(&str) -> bool) -> Result<Option<(String, Vec<u8>)>> {
    let top = |p: &Path| -> Option<String> {
        let rel = safe_rel(p)?;
        let parts: Vec<_> = rel.components().collect();
        (parts.len() <= 2).then(|| parts[parts.len() - 1].as_os_str().to_string_lossy().into_owned()).filter(|n| want(n))
    };
    let k = kind(file)?;
    if k == Kind::Zip {
        let mut z = zip::ZipArchive::new(File::open(file)?)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            if let Some(n) = e.enclosed_name().as_deref().and_then(top)
                && e.is_file()
            {
                let mut v = vec![];
                e.read_to_end(&mut v)?;
                return Ok(Some((n, v)));
            }
        }
        return Ok(None);
    }
    let mut ar = tar::Archive::new(tar_reader(file, &k)?);
    for e in ar.entries()? {
        let mut e = e?;
        if !e.header().entry_type().is_file() {
            continue;
        }
        let path = e.path()?.into_owned();
        if let Some(n) = top(&path) {
            let mut v = vec![];
            e.read_to_end(&mut v)?;
            return Ok(Some((n, v)));
        }
    }
    Ok(None)
}

/// Regular files up to this size go to the writer threads in memory; bigger ones are
/// written as they're read, on the unpacking thread
const IN_MEMORY: u64 = 8 << 20;

/// A regular file for a writer thread: path, contents, mode, mtime
struct FileJob {
    out: PathBuf,
    data: Vec<u8>,
    mode: u32,
    mtime: u64,
}

fn write_file(j: &FileJob) -> std::io::Result<()> {
    use std::io::Write;
    // an earlier entry or run may have left a read-only file here
    let mut f = match File::create(&j.out) {
        Ok(f) => f,
        Err(_) => {
            let _ = std::fs::remove_file(&j.out);
            File::create(&j.out)?
        }
    };
    f.write_all(&j.data)?;
    // the header's mode, plus owner rw so builds can change the file
    platform::set_file_mode(&f, (j.mode & 0o777) | 0o600)?;
    let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(j.mtime));
    Ok(())
}

/// Where the symlink at `link` (relative to `dest`) pointing at `target` ends up in the tree
/// as it is on disk, following the symlinks there; None if that's outside `dest` (at any
/// step), or the links loop. The tree, not the archive's list of links, decides: a link
/// that wasn't made (a directory has its name, or another link does on a case-insensitive
/// file system) is whatever is there instead.
fn resolve_on_disk(dest: &Path, link: &Path, target: &Path) -> Option<PathBuf> {
    fn walk(dest: &Path, mut cur: PathBuf, target: &Path, hops: &mut u32) -> Option<PathBuf> {
        for c in target.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !cur.pop() {
                        return None;
                    }
                }
                Component::Normal(s) => {
                    cur.push(s);
                    if let Ok(t) = std::fs::read_link(dest.join(&cur)) {
                        *hops += 1;
                        if *hops > 40 {
                            return None;
                        }
                        cur.pop();
                        cur = walk(dest, cur, &t, hops)?;
                    }
                }
                _ => return None, // absolute
            }
        }
        Some(cur)
    }
    walk(dest, link.parent()?.to_path_buf(), target, &mut 0)
}

/// Whether a proper prefix of `rel` is one of the archive's symlinks: writing it would
/// follow the link
fn under_link(links: &HashMap<PathBuf, PathBuf>, rel: &Path) -> bool {
    !links.is_empty() && rel.ancestors().skip(1).any(|a| links.contains_key(a))
}

/// Regular files are written by a few threads (creating files is ~85% of unpacking:
/// Moose's 1,135 entries decompress in 12ms and take 89ms to extract on one thread, 33ms
/// this way);
/// this thread decompresses and makes directories. Hard links, then symlinks, are made
/// after all the files, so no entry is ever written through a symlink, and each symlink
/// is checked against the tree they all made.
/// The engine runs two unpacks at once: with all of a cold install's tarballs
/// unpacking together (and 4 writers each), Dist::Zilla takes 6.5s instead of 3.9s.
fn untar(reader: Box<dyn Read>, dest: &Path, warn: &mut Vec<String>, par: bool) -> Result<Tops> {
    let writers = if par { 4 } else { 0 };
    let (tx, rx) = std::sync::mpsc::sync_channel::<FileJob>(64);
    let rx = std::sync::Mutex::new(rx);
    let err: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
    let waiting = Waiting::default();
    let mut hard: Vec<(PathBuf, PathBuf)> = vec![];
    let mut links: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut link_order: Vec<PathBuf> = vec![];
    let mut tops = std::thread::scope(|s| -> Result<Tops> {
        for _ in 0..writers {
            s.spawn(|| {
                loop {
                    let job = { rx.lock().unwrap().recv() };
                    let Ok(job) = job else { break };
                    if let Err(e) = write_file(&job) {
                        err.lock().unwrap().get_or_insert(anyhow!("extracting {}: {e}", job.out.display()));
                    }
                    waiting.paths.lock().unwrap().remove(&job.out);
                    waiting.written.notify_all();
                }
            });
        }
        let mut st = Untar { dest, tx: if writers > 0 { Some(&tx) } else { None }, waiting: &waiting, hard: &mut hard, links: &mut links, link_order: &mut link_order, names: Names::new(), warn };
        let r = st.entries(reader);
        drop(tx);
        r
    })?;
    if let Some(e) = err.into_inner().unwrap() {
        return Err(e);
    }
    for (target, rel) in hard {
        if links.contains_key(&target) || under_link(&links, &target) {
            warn.push(format!("not unpacked: {} (a hard link to a symlink)", rel.display()));
            continue;
        }
        let out = dest.join(&rel);
        let _ = std::fs::remove_file(&out);
        std::fs::hard_link(dest.join(&target), &out).or_else(|_| std::fs::copy(dest.join(&target), &out).map(|_| ())).with_context(|| format!("linking {}", out.display()))?;
    }
    // make the symlinks, then check each against the tree they made, dropping the ones
    // that lead outside until none does (dropping one can change where another leads)
    let mut made_links: Vec<PathBuf> = vec![];
    for rel in link_order {
        let out = dest.join(&rel);
        match std::fs::symlink_metadata(&out) {
            Ok(m) if m.is_dir() => {
                warn.push(format!("not unpacked: {} (a symlink, and a directory in the archive too)", rel.display()));
                continue;
            }
            // another link of this name, to a case-insensitive file system
            Ok(m) if m.file_type().is_symlink() => {
                warn.push(format!("not unpacked: {} (a symlink, and another symlink of the same name)", rel.display()));
                continue;
            }
            Ok(_) => std::fs::remove_file(&out).with_context(|| format!("replacing {}", out.display()))?,
            Err(_) => {}
        }
        match platform::symlink(&links[&rel], &out) {
            Ok(()) => made_links.push(rel),
            // Windows, without the privilege to make one, and nothing to stand in for it
            Err(e) if platform::LINKS_MAY_FAIL => warn.push(format!("not unpacked: {} (a symlink to {}: {e})", rel.display(), links[&rel].display())),
            Err(e) => return Err(e).with_context(|| format!("extracting {}", rel.display())),
        }
    }
    loop {
        // each round checks every link with the others still there, then drops the bad ones
        let (bad, ok): (Vec<PathBuf>, Vec<PathBuf>) = made_links.into_iter().partition(|rel| resolve_on_disk(dest, rel, &links[rel]).is_none());
        made_links = ok;
        if bad.is_empty() {
            break;
        }
        for rel in bad {
            let out = dest.join(&rel);
            platform::remove_link(&out).with_context(|| format!("removing {}", out.display()))?;
            warn.push(format!("not unpacked: {} (a symlink to {}, outside the archive)", rel.display(), links[&rel].display()));
        }
    }
    // top-level entries that ended up not unpacked don't count as the archive's
    tops.retain(|(n, _)| std::fs::symlink_metadata(dest.join(n)).is_ok());
    Ok(tops)
}

/// The files given to the writer threads and not written yet (at most what the channel and
/// the writers hold), and the signal that one was written
#[derive(Default)]
struct Waiting {
    paths: std::sync::Mutex<HashSet<PathBuf>>,
    written: std::sync::Condvar,
}

struct Untar<'a, 'b> {
    dest: &'a Path,
    tx: Option<&'a std::sync::mpsc::SyncSender<FileJob>>,
    /// the files sent to `tx` that aren't written yet
    waiting: &'a Waiting,
    /// hard links (target, link), both relative to dest, made after the files
    hard: &'a mut Vec<(PathBuf, PathBuf)>,
    /// symlinks (link -> target), made last
    links: &'a mut HashMap<PathBuf, PathBuf>,
    link_order: &'a mut Vec<PathBuf>,
    names: Names,
    warn: &'b mut Vec<String>,
}

/// The names unpacked so far, where two that differ only in case are one file (Windows):
/// the second would overwrite the first, so it's left out, and said
struct Names {
    folds: bool,
    seen: HashMap<String, PathBuf>,
}

impl Names {
    fn new() -> Names {
        Names { folds: platform::FOLDS_CASE, seen: HashMap::new() }
    }

    /// Why `rel` can't be unpacked beside what was: only for a file whose name another
    /// spelling has (a directory spelled two ways is one directory, with both's files)
    fn clash(&mut self, rel: &Path, is_dir: bool) -> Option<&'static str> {
        if !self.folds || is_dir {
            return None;
        }
        match self.seen.entry(platform::folded(rel)) {
            std::collections::hash_map::Entry::Occupied(e) => (e.get() != rel).then_some("another file's name but for case, and one file here"),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(rel.to_path_buf());
                None
            }
        }
    }
}

impl Untar<'_, '_> {
    fn entries(&mut self, reader: Box<dyn Read>) -> Result<Tops> {
        let dest = self.dest;
        let mut ar = tar::Archive::new(reader);
        ar.set_preserve_permissions(true);
        ar.set_overwrite(true);
        let mut tops: Tops = vec![];
        // a file dated in the future is dated now: make would otherwise find Makefile.PL
        // newer than the Makefile it writes, and stop (cpanminus #578)
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(u64::MAX, |d| d.as_secs());
        // directories made so far: a create_dir_all per entry is a stat per path component
        let mut made: HashSet<PathBuf> = HashSet::new();
        for entry in ar.entries()? {
            let mut entry = entry?;
            let ty = entry.header().entry_type();
            if ty.is_pax_global_extensions() || ty.is_pax_local_extensions() || ty.is_gnu_longname() || ty.is_gnu_longlink() {
                continue;
            }
            let path = entry.path()?.into_owned();
            let Some(rel) = safe_rel(&path) else {
                // "./" alone is the root itself, not an unsafe path
                if path.components().any(|c| !matches!(c, Component::CurDir)) {
                    self.warn.push(format!("not unpacked: {} (outside the archive)", path.display()));
                }
                continue;
            };
            // skip macOS resource forks like ._Foo and PaxHeader dirs
            if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with("._")) || rel.starts_with("PaxHeader") {
                continue;
            }
            if under_link(self.links, &rel) {
                self.warn.push(format!("not unpacked: {} (under a symlink)", rel.display()));
                continue;
            }
            if let Some(why) = platform::unpack_problem(&rel).or_else(|| self.names.clash(&rel, ty.is_dir())) {
                self.warn.push(format!("not unpacked: {} ({why})", rel.display()));
                continue;
            }
            if ty.is_character_special() || ty.is_block_special() || ty.is_fifo() {
                self.warn.push(format!("not unpacked: {} (a device or fifo)", rel.display()));
                continue;
            }
            let link_target = if ty.is_symlink() || ty.is_hard_link() {
                match entry.link_name() {
                    Ok(Some(t)) => Some(t.into_owned()),
                    _ => {
                        self.warn.push(format!("not unpacked: {} (a link without a target)", rel.display()));
                        continue;
                    }
                }
            } else {
                None
            };
            if ty.is_symlink() {
                let target = link_target.unwrap();
                if target.has_root() {
                    self.warn.push(format!("not unpacked: {} (a symlink to {}, outside the archive)", rel.display(), target.display()));
                    continue;
                }
                add_top(&mut tops, &rel, false);
                self.mkparent(&rel, &mut made)?;
                if self.links.insert(rel.clone(), target).is_none() {
                    self.link_order.push(rel);
                }
                continue;
            }
            if ty.is_hard_link() {
                let target = link_target.unwrap();
                let Some(t) = safe_rel(&target) else {
                    self.warn.push(format!("not unpacked: {} (a hard link to {}, outside the archive)", rel.display(), target.display()));
                    continue;
                };
                add_top(&mut tops, &rel, false);
                self.mkparent(&rel, &mut made)?;
                // its target may still be with a writer thread
                self.hard.push((t, rel));
                continue;
            }
            add_top(&mut tops, &rel, ty.is_dir());
            let out = dest.join(&rel);
            self.mkparent(&rel, &mut made)?;
            // the header's size is the archive's claim: a file is read to memory only when
            // it's small, and either way one cut short is an error
            let size = entry.header().size().unwrap_or(0);
            // a path that's in the archive again is this entry's, as tar leaves it: the
            // earlier copy, which a writer may still have, is written first
            {
                let mut paths = self.waiting.paths.lock().unwrap();
                while paths.contains(&out) {
                    paths = self.waiting.written.wait(paths).unwrap();
                }
            }
            if let Some(tx) = self.tx
                && ty.is_file()
                && size <= IN_MEMORY
            {
                let mut data = Vec::with_capacity(size as usize);
                entry.read_to_end(&mut data).with_context(|| format!("extracting {}", rel.display()))?;
                if data.len() as u64 != size {
                    bail!("extracting {}: the archive ends inside it ({} of {size} bytes)", rel.display(), data.len());
                }
                let mode = entry.header().mode().unwrap_or(0o644);
                let mtime = entry.header().mtime().unwrap_or(0).min(now);
                self.waiting.paths.lock().unwrap().insert(out.clone());
                if tx.send(FileJob { out, data, mode, mtime }).is_err() {
                    bail!("extracting {}: writer stopped", rel.display());
                }
                continue;
            }
            entry.unpack(&out).with_context(|| format!("extracting {}", rel.display()))?;
            if ty.is_file() && std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) != size {
                bail!("extracting {}: the archive ends inside it ({size} bytes claimed)", rel.display());
            }
            if ty.is_file() && entry.header().mtime().is_ok_and(|m| m > now) {
                let _ = File::options().write(true).open(&out).and_then(|f| f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(now)));
            }
            if ty.is_dir() {
                made.insert(out.clone());
            }
            // make sure files are writable/readable by us (some tarballs have 0444 dirs): the
            // header has the mode unpack set, so only those need a chmod, not an lstat each
            {
                let mode = entry.header().mode().unwrap_or(0o644) & 0o7777;
                let want = mode | if ty.is_dir() { 0o700 } else { 0o600 };
                if want != mode {
                    let _ = platform::set_mode(&out, want);
                }
            }
        }
        Ok(tops)
    }

    fn mkparent(&self, rel: &Path, made: &mut HashSet<PathBuf>) -> Result<()> {
        if let Some(parent) = self.dest.join(rel).parent()
            && !made.contains(parent)
        {
            std::fs::create_dir_all(parent)?;
            made.insert(parent.to_path_buf());
        }
        Ok(())
    }
}

fn unzip(file: &Path, dest: &Path, warn: &mut Vec<String>) -> Result<Tops> {
    let f = File::open(file)?;
    let mut z = zip::ZipArchive::new(f)?;
    let mut tops: Tops = vec![];
    let mut names = Names::new();
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let Some(rel) = e.enclosed_name().as_deref().and_then(safe_rel) else {
            if !e.name().trim_start_matches("./").is_empty() {
                warn.push(format!("not unpacked: {} (outside the archive)", e.name()));
            }
            continue;
        };
        if rel.starts_with("__MACOSX") {
            continue;
        }
        if let Some(why) = platform::unpack_problem(&rel).or_else(|| names.clash(&rel, e.is_dir())) {
            warn.push(format!("not unpacked: {} ({why})", rel.display()));
            continue;
        }
        add_top(&mut tops, &rel, e.is_dir());
        let out = dest.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut w = File::create(&out)?;
        std::io::copy(&mut e, &mut w)?;
        if let Some(mode) = e.unix_mode() {
            let _ = platform::set_mode(&out, (mode & 0o777) | 0o600);
        }
    }
    Ok(tops)
}

#[cfg(test)]
mod tests {
    /// `CARAVAN_UNPACK_BENCH=DIR cargo test --release unpack_bench -- --ignored --nocapture`:
    /// unpack every tarball under DIR and print the time
    #[test]
    #[ignore]
    fn unpack_bench() {
        let Some(dir) = std::env::var_os("CARAVAN_UNPACK_BENCH") else { return };
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.to_string_lossy().ends_with(".tar.gz") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(std::path::Path::new(&dir), &mut files);
        let tmp = std::env::temp_dir().join(format!("caravan-unpack-bench-{}", std::process::id()));
        let mut best = f64::MAX;
        for _ in 0..3 {
            let _ = std::fs::remove_dir_all(&tmp);
            let t = std::time::Instant::now();
            for (i, f) in files.iter().enumerate() {
                let d = tmp.join(i.to_string());
                std::fs::create_dir_all(&d).unwrap();
                super::unpack(f, &d, &crate::settings::Settings::env()).unwrap();
            }
            best = best.min(t.elapsed().as_secs_f64());
        }
        let _ = std::fs::remove_dir_all(&tmp);
        println!("unpacked {} tarballs: best {:.0}ms", files.len(), best * 1000.0);
    }

    /// where names fold case, a file that differs from an earlier one only in case is a
    /// clash; the same spelling again, and directories, aren't
    #[test]
    fn names_that_differ_only_in_case() {
        let mut n = super::Names { folds: true, seen: std::collections::HashMap::new() };
        assert_eq!(n.clash(std::path::Path::new("Foo-1.0/README"), false), None);
        assert_eq!(n.clash(std::path::Path::new("Foo-1.0/README"), false), None, "the same entry again replaces it, as tar does");
        assert!(n.clash(std::path::Path::new("Foo-1.0/Readme"), false).is_some());
        assert!(n.clash(std::path::Path::new("foo-1.0/README"), false).is_some());
        assert_eq!(n.clash(std::path::Path::new("Foo-1.0/LIB"), true), None);
        assert_eq!(n.clash(std::path::Path::new("Foo-1.0/lib/Foo.pm"), false), None);
        let mut n = super::Names { folds: false, seen: std::collections::HashMap::new() };
        assert_eq!(n.clash(std::path::Path::new("a"), false), None);
        assert_eq!(n.clash(std::path::Path::new("A"), false), None);
    }

    /// files written by the writer threads, a read-only file, a symlink, and a hard link
    /// to a file that may still be being written
    #[test]
    fn untar_links_and_modes() {
        let tmp = std::env::temp_dir().join(format!("caravan-untar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let tgz = tmp.join("Foo-1.0.tar.gz");
        {
            let gz = flate2::write::GzEncoder::new(std::fs::File::create(&tgz).unwrap(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            let mut add = |path: &str, ty: tar::EntryType, mode: u32, data: &[u8], link: Option<&str>| {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(ty);
                h.set_mode(mode);
                h.set_mtime(1_000_000_000);
                h.set_size(data.len() as u64);
                if let Some(l) = link {
                    h.set_link_name(l).unwrap();
                }
                b.append_data(&mut h, path, data).unwrap();
            };
            add("Foo-1.0/", tar::EntryType::Directory, 0o755, b"", None);
            for i in 0..200 {
                add(&format!("Foo-1.0/t/{i}.t"), tar::EntryType::Regular, 0o644, format!("test {i}").as_bytes(), None);
            }
            add("Foo-1.0/lib/Foo.pm", tar::EntryType::Regular, 0o444, b"package Foo; 1;", None);
            add("Foo-1.0/bin/foo", tar::EntryType::Regular, 0o755, b"#!perl", None);
            add("Foo-1.0/Foo.pm", tar::EntryType::Symlink, 0o777, b"", Some("lib/Foo.pm"));
            add("Foo-1.0/lib/Bar.pm", tar::EntryType::Link, 0o444, b"", Some("Foo-1.0/lib/Foo.pm"));
            b.into_inner().unwrap().finish().unwrap();
        }
        let out = tmp.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let dir = super::unpack(&tgz, &out, &crate::settings::Settings::env()).unwrap();
        assert_eq!(dir, out.join("Foo-1.0"));
        assert_eq!(std::fs::read_to_string(dir.join("t/199.t")).unwrap(), "test 199");
        assert_eq!(std::fs::read_to_string(dir.join("lib/Bar.pm")).unwrap(), "package Foo; 1;");
        assert_eq!(std::fs::read_link(dir.join("Foo.pm")).unwrap(), std::path::Path::new("lib/Foo.pm"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &str| std::fs::metadata(dir.join(p)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode("lib/Foo.pm"), 0o644, "read-only files get owner rw");
            assert_eq!(mode("bin/foo"), 0o755);
        }
        let mtime = std::fs::metadata(dir.join("t/0.t")).unwrap().modified().unwrap();
        assert_eq!(mtime, std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000));
        // unpacking again over the read-only files works
        super::unpack(&tgz, &out, &crate::settings::Settings::env()).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// a file dated in the future is dated now, small or large (cpanminus #578)
    #[test]
    fn future_mtimes_clamped() {
        let tmp = tmpdir("future");
        let future = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 86400 * 365;
        let mut b = tar::Builder::new(Vec::new());
        for (path, data) in [("Foo-1.0/Makefile.PL", vec![b'#'; 10]), ("Foo-1.0/big.dat", vec![0u8; (super::IN_MEMORY + 1) as usize])] {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_mode(0o644);
            h.set_mtime(future);
            h.set_size(data.len() as u64);
            b.append_data(&mut h, path, &data[..]).unwrap();
        }
        let (dir, _) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&b.into_inner().unwrap()));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        for f in ["Makefile.PL", "big.dat"] {
            assert!(std::fs::metadata(dir.join(f)).unwrap().modified().unwrap() < later, "{f}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    use std::path::{Path, PathBuf};

    /// A tar entry: path, type, contents, link target. Paths and targets are written into
    /// the header as is (tar::Builder refuses `..`), so unsafe ones can be tested.
    type Ent<'a> = (&'a str, tar::EntryType, &'a [u8], Option<&'a str>);

    fn tar_bytes(ents: &[Ent]) -> Vec<u8> {
        let mut b = tar::Builder::new(vec![]);
        for (path, ty, data, link) in ents {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*ty);
            h.set_mode(if ty.is_dir() { 0o755 } else { 0o644 });
            h.set_size(data.len() as u64);
            let g = h.as_gnu_mut().unwrap();
            g.name[..path.len()].copy_from_slice(path.as_bytes());
            if let Some(l) = link {
                g.linkname[..l.len()].copy_from_slice(l.as_bytes());
            }
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn gz(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        std::io::Write::write_all(&mut e, data).unwrap();
        e.finish().unwrap()
    }

    /// a fresh directory for one test
    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("caravan-unpack-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("out")).unwrap();
        d
    }

    fn unpack_bytes(tmp: &Path, name: &str, bytes: &[u8]) -> (PathBuf, Vec<String>) {
        let f = tmp.join(name);
        std::fs::write(&f, bytes).unwrap();
        let dir = super::unpack(&f, &tmp.join("out"), &crate::settings::Settings::env()).unwrap();
        // (a warning names an entry as the OS writes the path: with `\` on Windows)
        let w = super::take_warnings(&dir).into_iter().map(|w| if cfg!(windows) { w.replace('\\', "/") } else { w }).collect();
        (dir, w)
    }

    use tar::EntryType::{Directory as D, Link as H, Regular as F, Symlink as L};

    /// a .tar.gz in two gzip members, split between entries, is unpacked to the end
    #[test]
    fn multi_member_gzip() {
        let tmp = tmpdir("multigz");
        let t = tar_bytes(&[("Foo-1.0/Makefile.PL", F, b"use ExtUtils::MakeMaker;", None), ("Foo-1.0/lib/Foo.pm", F, b"package Foo; 1;", None)]);
        // the first entry is a 512-byte header and one 512-byte block
        let mut bytes = gz(&t[..1024]);
        bytes.extend(gz(&t[1024..]));
        let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &bytes);
        assert_eq!(std::fs::read_to_string(dir.join("lib/Foo.pm")).unwrap(), "package Foo; 1;");
        assert!(w.is_empty(), "{w:?}");
        let top = super::read_top_file(&tmp.join("Foo-1.0.tar.gz"), |n| n == "Makefile.PL").unwrap();
        assert_eq!(top.map(|(n, _)| n).as_deref(), Some("Makefile.PL"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// symlinks whose target stays inside the archive are made, with `..` or through other
    /// links; the others are not, and each is named in a warning
    #[test]
    fn symlinks_inside_kept_escaping_dropped() {
        let tmp = tmpdir("symlinks");
        let t = tar_bytes(&[
            ("Foo-1.0/", D, b"", None),
            ("Foo-1.0/shared/Real.pm", F, b"package Real; 1;", None),
            ("Foo-1.0/lib/Link/Real.pm", L, b"", Some("../../shared/Real.pm")),
            ("Foo-1.0/lib/Same.pm", L, b"", Some("./Link/./Real.pm")),
            ("Foo-1.0/abs", L, b"", Some("/etc/passwd")),
            ("Foo-1.0/up", L, b"", Some("../../..")),
            // a link to the unpack dir itself is inside; one through it, out of it, isn't
            ("Foo-1.0/top", L, b"", Some("..")),
            ("Foo-1.0/via", L, b"", Some("top/..")),
            // written through a symlink: would land wherever the link points
            ("Foo-1.0/top/Foo-1.0/evil", F, b"x", None),
            // a link whose meaning depends on one later in the archive
            ("Foo-1.0/late", L, b"", Some("dir2/../..")),
            ("Foo-1.0/dir2", L, b"", Some("..")),
            ("Foo-1.0/loop1", L, b"", Some("loop2")),
            ("Foo-1.0/loop2", L, b"", Some("loop1")),
            ("Foo-1.0/hard", H, b"", Some("Foo-1.0/shared/Real.pm")),
            ("Foo-1.0/hard-out", H, b"", Some("../outside")),
        ]);
        let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&t));
        assert_eq!(dir, tmp.join("out/Foo-1.0"));
        assert_eq!(std::fs::read_to_string(dir.join("lib/Link/Real.pm")).unwrap(), "package Real; 1;");
        assert_eq!(std::fs::read_to_string(dir.join("lib/Same.pm")).unwrap(), "package Real; 1;");
        assert_eq!(std::fs::read_to_string(dir.join("hard")).unwrap(), "package Real; 1;");
        assert_eq!(std::fs::read_link(dir.join("top")).unwrap(), Path::new(".."));
        assert_eq!(std::fs::read_link(dir.join("dir2")).unwrap(), Path::new(".."));
        for gone in ["abs", "up", "via", "late", "loop1", "loop2", "hard-out"] {
            assert!(std::fs::symlink_metadata(dir.join(gone)).is_err(), "{gone}");
            assert!(w.iter().any(|w| w.contains(&format!("Foo-1.0/{gone} "))), "{gone} warned: {w:?}");
        }
        assert!(!dir.join("Foo-1.0").exists() && !tmp.join("out/Foo-1.0/evil").exists());
        assert!(w.iter().any(|w| w.contains("Foo-1.0/top/Foo-1.0/evil (under a symlink)")), "{w:?}");
        assert!(w.iter().all(|w| w.starts_with("Foo-1.0.tar.gz: not unpacked: ")), "{w:?}");
        assert_eq!(w.len(), 8, "{w:?}");
        // the warnings are taken once
        assert!(super::take_warnings(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// a link that isn't made (a directory has its name) doesn't count when another link is
    /// checked: `out` would go through the directory `d`, not the link `d`, and leave
    #[test]
    fn skipped_link_not_followed() {
        let tmp = tmpdir("skipped-link");
        let t = tar_bytes(&[
            ("Foo-1.0/Makefile.PL", F, b"1;", None),
            ("Foo-1.0/d/keep", F, b"x", None),
            ("Foo-1.0/d", L, b"", Some("a/b/c/d/e/f")),
            ("Foo-1.0/out", L, b"", Some("d/../../../../../..")),
            // the same, with the link checked before the one it goes through
            ("Foo-1.0/out2", L, b"", Some("e/../../../../../..")),
            ("Foo-1.0/e/keep", F, b"x", None),
            ("Foo-1.0/e", L, b"", Some("a/b/c/d/e/f")),
        ]);
        let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&t));
        for gone in ["out", "out2"] {
            assert!(std::fs::symlink_metadata(dir.join(gone)).is_err(), "{gone} made: {w:?}");
            assert!(w.iter().any(|w| w.contains(&format!("Foo-1.0/{gone} (a symlink to"))), "{gone}: {w:?}");
        }
        assert!(dir.join("d/keep").is_file() && dir.join("e/keep").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// on a case-insensitive file system two links whose names differ in case are one file:
    /// the second isn't made, and a link through the name is checked against the first
    #[test]
    fn case_colliding_links() {
        let tmp = tmpdir("case-links");
        std::fs::write(tmp.join("probe"), "").unwrap();
        let insensitive = tmp.join("PROBE").exists();
        let t = tar_bytes(&[
            ("Foo-1.0/Makefile.PL", F, b"1;", None),
            ("Foo-1.0/A", L, b"", Some(".")),
            ("Foo-1.0/a", L, b"", Some("x/y/z")),
            ("Foo-1.0/out", L, b"", Some("a/../../..")),
        ]);
        let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&t));
        if insensitive {
            // Windows says why in other words: the link `A` to a directory is a junction there
            assert!(w.iter().any(|w| w.contains("Foo-1.0/a (a symlink, and another symlink of the same name)") || w.contains("Foo-1.0/a (another file's name but for case")), "{w:?}");
            assert!(std::fs::symlink_metadata(dir.join("out")).is_err(), "out made: {w:?}");
        } else {
            assert_eq!(std::fs::read_link(dir.join("out")).unwrap(), Path::new("a/../../.."));
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// a header claiming more data than the archive holds fails the unpack with an error,
    /// without trying to allocate that much (an allocation failure aborts the process)
    #[test]
    fn huge_size_header() {
        let tmp = tmpdir("huge");
        let mut t = tar_bytes(&[("Foo-1.0/Makefile.PL", F, b"1;", None), ("Foo-1.0/big", F, b"x", None)]);
        // the second header: size 2^62, in GNU's base-256 form
        let h = &mut t[1024..1536];
        h[124..136].copy_from_slice(&[0x80, 0, 0, 0, 0x40, 0, 0, 0, 0, 0, 0, 0]);
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let f = tmp.join("Foo-1.0.tar.gz");
        std::fs::write(&f, gz(&t)).unwrap();
        let e = super::unpack(&f, &tmp.join("out"), &crate::settings::Settings::env()).unwrap_err();
        assert!(format!("{e:#}").contains("Foo-1.0/big"), "{e:#}");
        // a file past the in-memory size is written as it's read
        let big = vec![b'y'; (super::IN_MEMORY + 1) as usize];
        let t = tar_bytes(&[("Bar-1.0/Makefile.PL", F, b"1;", None), ("Bar-1.0/big", F, &big, None)]);
        let (dir, _) = unpack_bytes(&tmp, "Bar-1.0.tar.gz", &gz(&t));
        assert_eq!(std::fs::read(dir.join("big")).unwrap(), big);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// absolute paths and `..` never leave the unpack directory, and are warned about
    #[test]
    fn path_traversal_refused() {
        let tmp = tmpdir("traversal");
        let abs = tmp.join("abs.txt");
        let abs_s = abs.to_string_lossy().into_owned();
        let t = tar_bytes(&[
            ("./", D, b"", None),
            ("Foo-1.0/Makefile.PL", F, b"1;", None),
            ("../evil.txt", F, b"x", None),
            ("Foo-1.0/../../evil2.txt", F, b"x", None),
            (&abs_s, F, b"x", None),
        ]);
        let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&t));
        assert_eq!(dir, tmp.join("out/Foo-1.0"));
        assert!(dir.join("Makefile.PL").exists());
        assert!(!tmp.join("evil.txt").exists() && !tmp.join("evil2.txt").exists() && !abs.exists());
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w.iter().all(|w| w.ends_with("(outside the archive)")), "{w:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// an archive with its files at the top is put in a directory named after it (also
    /// a zip), and that works again over an earlier unpack; with several root
    /// directories and no build files at the top, the first is used, as cpanm does
    #[test]
    fn no_single_root() {
        let tmp = tmpdir("rootless");
        // one of its entries has the name the directory gets
        let t = tar_bytes(&[("Makefile.PL", F, b"1;", None), ("lib/Foo.pm", F, b"package Foo; 1;", None), ("Foo-1.0", F, b"a file named like the dir", None)]);
        let (dir, _) = unpack_bytes(&tmp, "Foo-1.0.tgz", &gz(&t));
        assert_eq!(dir, tmp.join("out/Foo-1.0"));
        assert!(dir.join("Makefile.PL").exists() && dir.join("Foo-1.0").is_file());
        std::fs::remove_dir_all(tmp.join("out")).unwrap();
        let t = tar_bytes(&[("Makefile.PL", F, b"1;", None), ("lib/Foo.pm", F, b"package Foo; 1;", None)]);
        for _ in 0..2 {
            let (dir, w) = unpack_bytes(&tmp, "Foo-1.0.tgz", &gz(&t));
            assert_eq!(dir, tmp.join("out/Foo-1.0"));
            assert_eq!(std::fs::read_to_string(dir.join("lib/Foo.pm")).unwrap(), "package Foo; 1;");
            assert!(dir.join("Makefile.PL").exists());
            assert!(!tmp.join("out/Makefile.PL").exists() && !tmp.join("out/lib").exists());
            assert!(w.is_empty());
        }
        let top = super::read_top_file(&tmp.join("Foo-1.0.tgz"), |n| n == "Makefile.PL").unwrap();
        assert_eq!(top, Some(("Makefile.PL".into(), b"1;".to_vec())));

        let zipf = tmp.join("Bar-2.0.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zipf).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("Build.PL", o).unwrap();
            std::io::Write::write_all(&mut z, b"1;").unwrap();
            z.start_file("lib/Bar.pm", o).unwrap();
            std::io::Write::write_all(&mut z, b"package Bar; 1;").unwrap();
            z.finish().unwrap();
        }
        let dir = super::unpack(&zipf, &tmp.join("out"), &crate::settings::Settings::env()).unwrap();
        assert_eq!(dir, tmp.join("out/Bar-2.0"));
        assert!(dir.join("Build.PL").exists() && dir.join("lib/Bar.pm").exists());

        let t = tar_bytes(&[("Baz-1.0/Makefile.PL", F, b"1;", None), ("README", F, b"", None), ("other/x", F, b"", None)]);
        let (dir, _) = unpack_bytes(&tmp, "Baz-1.0.tar.gz", &gz(&t));
        assert_eq!(dir, tmp.join("out/Baz-1.0"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Foo-1.0/lib/Foo.pm, as `tar cf - | bzip2`
    const TAR_BZ2: &str = "425a683931415926535952f70c7400003f7d90d21000c04003ff0801017aeede8004002008200074211a8069a001a6803d43d41a447a21a00680681a01cfda693e211ac0055c203e0201442e486052026c33772d438d8820b6ac0425b542f25b6320c3258103b189854012959c90c122a947b1a066f3e7b3717dcf903594898f0b4d997a42889808fe2ee48a70a120a5ee18e8";

    /// Foo-1.0/Makefile.PL and Foo-1.0/lib/Foo.pm, in two bzip2 streams (as pbzip2 makes)
    const TAR_BZ2_TWO_STREAMS: &str = "425a68393141592653594b39728f000034ff90d11000c04003ff0801064000636c9e80040000182000742a6c8869a681a1a3201ea3d41a24069a00cd40686807c1d551f2e60006c604222129045060718535d047ad86410c109da734441608839a9157cd5422281b401ec14b00f776d785d197659a0c887d91720b798999e137e2ee48a70a1209672e51e0425a683931415926535952f70c7400003f7d90d21000c04003ff0801017aeede8004002008200074211a8069a001a6803d43d41a447a21a00680681a01cfda693e211ac0055c203e0201442e486052026c33772d438d8820b6ac0425b542f25b6320c3258103b189854012959c90c122a947b1a066f3e7b3717dcf903594898f0b4d997a42889808fe2ee48a70a120a5ee18e8";

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// every name cpanm unpacks, decoded by content: a misnamed archive works too
    #[test]
    fn archive_names() {
        let tmp = tmpdir("names");
        let bz2 = unhex(TAR_BZ2);
        let t = tar_bytes(&[("Foo-1.0/lib/Foo.pm", F, b"package Foo; 1;\n", None)]);
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("Foo-1.0.tar.bz2", bz2.clone()),
            ("Foo-1.0.tbz", bz2.clone()),
            ("Foo-1.0.tbz2", bz2.clone()),
            ("Foo-1.0.TAR.BZ2", bz2.clone()),
            ("Foo-1.0.tar.gz", gz(&t)),
            ("Foo-1.0.tgz", gz(&t)),
            ("Foo-1.0.tar", t.clone()),
            ("Foo-1.0.tar.gz.misnamed", bz2.clone()),
            ("Foo-1.0.tar.bz2", unhex(TAR_BZ2_TWO_STREAMS)),
        ];
        for (name, bytes) in cases {
            let _ = std::fs::remove_dir_all(tmp.join("out"));
            std::fs::create_dir_all(tmp.join("out")).unwrap();
            let (dir, _) = unpack_bytes(&tmp, name, &bytes);
            assert_eq!(std::fs::read_to_string(dir.join("lib/Foo.pm")).unwrap(), "package Foo; 1;\n", "{name}");
            let top = super::read_top_file(&tmp.join(name), |n| n == "lib").unwrap();
            assert!(top.is_none(), "{name}");
        }
        std::fs::write(tmp.join("Foo-1.0.tar.xz"), [0xfd, b'7', b'z', b'X', b'Z', 0, 0, 0]).unwrap();
        let e = super::unpack(&tmp.join("Foo-1.0.tar.xz"), &tmp.join("out"), &crate::settings::Settings::env()).unwrap_err();
        assert!(e.to_string().contains("xz"), "{e}");
        for (name, stem) in [("Foo-1.0.tar.gz", "Foo-1.0"), ("Foo-1.0.TBZ2", "Foo-1.0"), ("Foo-1.0.zip", "Foo-1.0"), ("v1.0.tar.bz2", "v1.0"), ("Foo", "Foo"), (".tgz", ".tgz")] {
            assert_eq!(super::archive_stem(name), stem);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// a path that's in the archive twice is the later entry's, as tar leaves it, whichever
    /// writer thread gets each copy
    #[test]
    fn duplicate_entry_last_wins() {
        let tmp = tmpdir("dup");
        let old = vec![b'o'; 2 << 20];
        let paths: Vec<String> = (0..24).map(|i| format!("Foo-1.0/lib/F{i}.pm")).collect();
        let mut ents: Vec<Ent> = vec![];
        for p in &paths {
            ents.push((p.as_str(), tar::EntryType::Regular, &old[..], None));
            ents.push((p.as_str(), tar::EntryType::Regular, b"new", None));
        }
        let (dir, _) = unpack_bytes(&tmp, "Foo-1.0.tar.gz", &gz(&tar_bytes(&ents)));
        let wrong: Vec<String> = (0..24).map(|i| format!("lib/F{i}.pm")).filter(|f| std::fs::read(dir.join(f)).unwrap() != b"new").collect();
        assert!(wrong.is_empty(), "not the later entry's contents: {wrong:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
