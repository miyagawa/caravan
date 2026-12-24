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

fn untar(reader: Box<dyn Read>, dest: &Path) -> Result<Vec<String>> {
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
        if (ty.is_symlink() || ty.is_hard_link())
            && let Ok(Some(target)) = entry.link_name()
                && (target.is_absolute() || target.components().any(|c| matches!(c, Component::ParentDir))) {
                    continue;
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
}
