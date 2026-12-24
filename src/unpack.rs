//! Archive extraction (tar.gz, tar.bz2, tar, zip) in pure Rust, with path sanitizing.

use anyhow::{anyhow, bail, Context, Result};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};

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

/// Unpack `file` into `dest_dir`; returns the top-level directory created (as cpanm does,
/// the archive must have one root directory, or the files are put in one named after it).
pub fn unpack(file: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let name = file.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
    let lower = name.to_ascii_lowercase();
    let roots = if lower.ends_with(".zip") {
        unzip(file, dest_dir)?
    } else {
        let f = BufReader::new(File::open(file).with_context(|| format!("opening {}", file.display()))?);
        let reader: Box<dyn Read> = if lower.ends_with(".gz") || lower.ends_with(".tgz") {
            Box::new(flate2::read::GzDecoder::new(f))
        } else if lower.ends_with(".bz2") || lower.ends_with(".tbz") {
            Box::new(bzip2_rs::DecoderReader::new(f))
        } else {
            Box::new(f)
        };
        untar(reader, dest_dir)?
    };
    match roots.len() {
        1 => Ok(dest_dir.join(&roots[0])),
        0 => Err(anyhow!("Failed to unpack {name}: no directory")),
        _ => {
            // multiple top-level entries: move them under a dir named after the archive
            bail!("Bad archive: {name} (no single root directory)")
        }
    }
}

/// The contents of the first file directly under the archive's root directory whose name
/// `want` accepts (bead diff reads Changes this way, without unpacking).
pub fn read_top_file(file: &Path, want: impl Fn(&str) -> bool) -> Result<Option<(String, Vec<u8>)>> {
    let lower = file.to_string_lossy().to_ascii_lowercase();
    let top = |p: &Path| -> Option<String> {
        let rel = safe_rel(p)?;
        let parts: Vec<_> = rel.components().collect();
        (parts.len() == 2).then(|| parts[1].as_os_str().to_string_lossy().into_owned()).filter(|n| want(n))
    };
    if lower.ends_with(".zip") {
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
    let f = BufReader::new(File::open(file).with_context(|| format!("opening {}", file.display()))?);
    let reader: Box<dyn Read> = if lower.ends_with(".gz") || lower.ends_with(".tgz") {
        Box::new(flate2::read::GzDecoder::new(f))
    } else if lower.ends_with(".bz2") || lower.ends_with(".tbz") {
        Box::new(bzip2_rs::DecoderReader::new(f))
    } else {
        Box::new(f)
    };
    let mut ar = tar::Archive::new(reader);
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // as before: the header's mode, plus owner rw so builds can change the file
        f.set_permissions(std::fs::Permissions::from_mode((j.mode & 0o777) | 0o600))?;
    }
    let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(j.mtime));
    Ok(())
}

/// Regular files are written by a few threads (creating files is ~85% of unpacking:
/// Moose's 1,135 entries decompress in 12ms and took 89ms to extract, 33ms this way);
/// this thread decompresses, makes directories, symlinks, and hard links (after the
/// files). The engine runs two unpacks at once: with all of a cold install's tarballs
/// unpacking together (and 4 writers each), Dist::Zilla took 6.5s instead of 3.9s.
fn untar(reader: Box<dyn Read>, dest: &Path) -> Result<Vec<String>> {
    let writers = if crate::disabled("par-unpack") { 0 } else { 4 };
    let (tx, rx) = std::sync::mpsc::sync_channel::<FileJob>(64);
    let rx = std::sync::Mutex::new(rx);
    let err: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
    let mut links: Vec<(PathBuf, PathBuf)> = vec![];
    let roots = std::thread::scope(|s| -> Result<Vec<String>> {
        for _ in 0..writers {
            s.spawn(|| {
                loop {
                    let job = { rx.lock().unwrap().recv() };
                    let Ok(job) = job else { break };
                    if let Err(e) = write_file(&job) {
                        err.lock().unwrap().get_or_insert(anyhow!("extracting {}: {e}", job.out.display()));
                    }
                }
            });
        }
        let r = untar_entries(reader, dest, if writers > 0 { Some(&tx) } else { None }, &mut links);
        drop(tx);
        r
    })?;
    if let Some(e) = err.into_inner().unwrap() {
        return Err(e);
    }
    for (target, out) in links {
        let _ = std::fs::remove_file(&out);
        std::fs::hard_link(dest.join(&target), &out).or_else(|_| std::fs::copy(dest.join(&target), &out).map(|_| ())).with_context(|| format!("linking {}", out.display()))?;
    }
    Ok(roots)
}

fn untar_entries(reader: Box<dyn Read>, dest: &Path, tx: Option<&std::sync::mpsc::SyncSender<FileJob>>, links: &mut Vec<(PathBuf, PathBuf)>) -> Result<Vec<String>> {
    let mut ar = tar::Archive::new(reader);
    ar.set_preserve_permissions(true);
    ar.set_overwrite(true);
    let mut roots: Vec<String> = vec![];
    // directories made so far: a create_dir_all per entry is a stat per path component (PER-59)
    let mut made: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for entry in ar.entries()? {
        let mut entry = entry?;
        let ty = entry.header().entry_type();
        if ty.is_pax_global_extensions() || ty.is_pax_local_extensions() || ty.is_gnu_longname() {
            continue;
        }
        let path = entry.path()?.into_owned();
        let Some(rel) = safe_rel(&path) else { continue };
        // skip macOS resource forks like ._Foo and PaxHeader dirs
        if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with("._")) || rel.starts_with("PaxHeader") {
            continue;
        }
        let mut link_target = None;
        if ty.is_symlink() || ty.is_hard_link() {
            match entry.link_name() {
                Ok(Some(target)) if target.is_absolute() || target.components().any(|c| matches!(c, Component::ParentDir)) => continue,
                Ok(Some(target)) => link_target = Some(target.into_owned()),
                _ => {}
            }
        }
        let root = rel.components().next().unwrap().as_os_str().to_string_lossy().into_owned();
        let is_root_file = rel.components().count() == 1 && !ty.is_dir();
        if !is_root_file && !roots.contains(&root) {
            roots.push(root);
        }
        let out = dest.join(&rel);
        if let Some(parent) = out.parent()
            && !made.contains(parent)
        {
            std::fs::create_dir_all(parent)?;
            made.insert(parent.to_path_buf());
        }
        if ty.is_hard_link()
            && let Some(t) = link_target
            && safe_rel(&t).is_some()
        {
            // its target may still be with a writer thread
            links.push((t, out));
            continue;
        }
        if let Some(tx) = tx
            && ty.is_file()
        {
            let mut data = Vec::with_capacity(entry.header().size().unwrap_or(0) as usize);
            entry.read_to_end(&mut data).with_context(|| format!("extracting {}", rel.display()))?;
            let mode = entry.header().mode().unwrap_or(0o644);
            let mtime = entry.header().mtime().unwrap_or(0);
            if tx.send(FileJob { out, data, mode, mtime }).is_err() {
                bail!("extracting {}: writer stopped", rel.display());
            }
            continue;
        }
        entry.unpack(&out).with_context(|| format!("extracting {}", rel.display()))?;
        if ty.is_dir() {
            made.insert(out.clone());
        }
        // make sure files are writable/readable by us (some tarballs have 0444 dirs): the
        // header has the mode unpack set, so only those need a chmod, not an lstat each
        #[cfg(unix)]
        if !ty.is_symlink() && !ty.is_hard_link() {
            use std::os::unix::fs::PermissionsExt;
            let mode = entry.header().mode().unwrap_or(0o644) & 0o7777;
            let want = mode | if ty.is_dir() { 0o700 } else { 0o600 };
            if want != mode {
                let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(want));
            }
        }
    }
    Ok(roots)
}

fn unzip(file: &Path, dest: &Path) -> Result<Vec<String>> {
    let f = File::open(file)?;
    let mut z = zip::ZipArchive::new(f)?;
    let mut roots: Vec<String> = vec![];
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let Some(rel) = e.enclosed_name() else { continue };
        let Some(rel) = safe_rel(&rel) else { continue };
        if rel.starts_with("__MACOSX") {
            continue;
        }
        let root = rel.components().next().unwrap().as_os_str().to_string_lossy().into_owned();
        let is_root_file = rel.components().count() == 1 && !e.is_dir();
        if !is_root_file && !roots.contains(&root) {
            roots.push(root);
        }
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
        #[cfg(unix)]
        if let Some(mode) = e.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode((mode & 0o777) | 0o600));
        }
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    /// `BEAD_UNPACK_BENCH=DIR cargo test --release unpack_bench -- --ignored --nocapture`:
    /// unpack every tarball under DIR and print the time (PER-59)
    #[test]
    #[ignore]
    fn unpack_bench() {
        let Some(dir) = std::env::var_os("BEAD_UNPACK_BENCH") else { return };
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
        let tmp = std::env::temp_dir().join(format!("bead-unpack-bench-{}", std::process::id()));
        let mut best = f64::MAX;
        for _ in 0..3 {
            let _ = std::fs::remove_dir_all(&tmp);
            let t = std::time::Instant::now();
            for (i, f) in files.iter().enumerate() {
                let d = tmp.join(i.to_string());
                std::fs::create_dir_all(&d).unwrap();
                super::unpack(f, &d).unwrap();
            }
            best = best.min(t.elapsed().as_secs_f64());
        }
        let _ = std::fs::remove_dir_all(&tmp);
        println!("unpacked {} tarballs: best {:.0}ms", files.len(), best * 1000.0);
    }

    /// files written by the writer threads, a read-only file, a symlink, and a hard link
    /// to a file that may still be being written
    #[test]
    fn untar_links_and_modes() {
        let tmp = std::env::temp_dir().join(format!("bead-untar-test-{}", std::process::id()));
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
        let dir = super::unpack(&tgz, &out).unwrap();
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
        super::unpack(&tgz, &out).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

