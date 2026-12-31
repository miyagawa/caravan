//! Small helpers on paths and the file tree.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The last component's name, "" when there's none
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The files under `dir`, sorted by name in each directory, as File::Find finds them: through
/// symbolic links. A directory whose name `skip` takes is left out.
pub(crate) fn find_files(dir: &Path, skip: &dyn Fn(&OsStr) -> bool) -> Vec<PathBuf> {
    fn walk(dir: &Path, skip: &dyn Fn(&OsStr) -> bool, out: &mut Vec<PathBuf>) {
        for e in sorted_entries(dir) {
            let p = e.path();
            if p.is_dir() {
                if !skip(&e.file_name()) {
                    walk(&p, skip, out);
                }
            } else if p.is_file() {
                out.push(p);
            }
        }
    }
    let mut out = vec![];
    walk(dir, skip, &mut out);
    out
}

/// The files and symbolic links under `dir`, sorted by name in each directory; no link is
/// followed
pub(crate) fn files_and_links(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in sorted_entries(dir) {
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), out),
                // a shared library's versioned names are symlinks (libtidy.58.dylib -> libtidy.5.8.0.dylib)
                Ok(t) if t.is_file() || t.is_symlink() => out.push(e.path()),
                _ => {}
            }
        }
    }
    let mut out = vec![];
    walk(dir, &mut out);
    out
}

fn sorted_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    entries
}

/// A JSON file's value; None when it can't be read or isn't JSON
pub fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}
