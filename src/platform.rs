//! What Unix and Windows do differently, behind one set of names: locks, process groups
//! and the interrupt handler, exec, links, modes, the PATH separator. The rest of caravan
//! calls these and has no `cfg(unix)` or `cfg(windows)` of its own. `unix.rs` is what
//! caravan has always done; `windows.rs` is the nearest Windows has to each.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

use std::path::Path;
use std::time::Duration;

/// Try `op` again while `again` says its error may pass: 10 more times, `sleep`ing 10ms
/// first and twice as long each time (about 10s in all)
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn retry<T>(mut op: impl FnMut() -> std::io::Result<T>, again: impl Fn(&std::io::Error) -> bool, sleep: impl Fn(Duration)) -> std::io::Result<T> {
    let mut wait = Duration::from_millis(10);
    for _ in 0..10 {
        match op() {
            Err(e) if again(&e) => {
                sleep(wait);
                wait *= 2;
            }
            done => return done,
        }
    }
    op()
}

/// Whether a Windows error is what a file held open by another process gives: access
/// denied (5), a sharing violation (32) or a lock violation (33)
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn held_open(kind: std::io::ErrorKind, raw: Option<i32>) -> bool {
    kind == std::io::ErrorKind::PermissionDenied || matches!(raw, Some(5 | 32 | 33))
}

/// Why Windows can't have a file or directory of this name (one path component), if it
/// can't: a character it reserves, a device's name (with any extension), or a trailing
/// dot or space, which it drops
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    if name.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20) {
        return Some("a character Windows doesn't allow in a file name");
    }
    if name.ends_with(['.', ' ']) && name != "." && name != ".." {
        return Some("a name ending in a dot or a space");
    }
    // a device whatever follows the first dot: CON, con.txt, NUL.tar.gz ("COM¹" too)
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|d| matches!(d, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        return Some("a Windows device's name");
    }
    None
}

/// `windows_name_problem` for the first component of a relative path that has one
pub fn windows_path_problem(rel: &Path) -> Option<&'static str> {
    rel.components().find_map(|c| windows_name_problem(&c.as_os_str().to_string_lossy()))
}

/// Why an archive's entry can't be unpacked at `rel` on this system, if it can't
pub fn unpack_problem(rel: &Path) -> Option<&'static str> {
    if cfg!(windows) { windows_path_problem(rel) } else { None }
}

/// The key two paths share when they're one file on a filesystem that folds case
pub fn folded(rel: &Path) -> String {
    rel.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_names() {
        for ok in ["Foo.pm", "README", ".gitignore", "a b", "console", "com", "COM10", "lpt0x", "nul_", "a.con", "...x", "Makefile.PL", "ｃｏｎ", "日本語.txt", "auxiliary.h"] {
            assert_eq!(windows_name_problem(ok), None, "{ok}");
        }
        for (bad, why) in [
            ("a:b", "character"),
            ("what?.t", "character"),
            ("glob*", "character"),
            ("a\\b", "character"),
            ("\"q\"", "character"),
            ("a|b", "character"),
            ("<x>", "character"),
            ("tab\there", "character"),
            ("trailing.", "ending"),
            ("trailing ", "ending"),
            ("CON", "device"),
            ("con", "device"),
            ("nul.txt", "device"),
            ("Aux.tar.gz", "device"),
            ("COM1", "device"),
            ("lpt9.log", "device"),
            ("PRN", "device"),
            ("COM\u{b2}", "device"),
            ("conin$", "device"),
        ] {
            assert!(windows_name_problem(bad).is_some_and(|p| p.contains(why)), "{bad}: {:?}", windows_name_problem(bad));
        }
    }

    #[test]
    fn windows_paths() {
        assert_eq!(windows_path_problem(Path::new("Foo-1.0/lib/Foo.pm")), None);
        assert!(windows_path_problem(Path::new("Foo-1.0/t/aux.t")).is_some());
        assert!(windows_path_problem(Path::new("Foo-1.0/lib/Foo::Bar.pod")).is_some());
        assert!(windows_path_problem(Path::new("Foo-1.0/nul/x")).is_some());
        assert_eq!(folded(Path::new("Foo-1.0/README")), folded(Path::new("foo-1.0/Readme")));
    }

    #[test]
    fn retries_then_gives_up_or_succeeds() {
        let slept = std::cell::RefCell::new(vec![]);
        let sleep = |d: Duration| slept.borrow_mut().push(d.as_millis());
        let denied = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let again = |e: &std::io::Error| held_open(e.kind(), e.raw_os_error());
        // passes on the third try
        let mut n = 0;
        let r = retry(|| { n += 1; if n < 3 { Err(denied()) } else { Ok(n) } }, again, sleep);
        assert_eq!(r.unwrap(), 3);
        assert_eq!(*slept.borrow(), [10, 20]);
        // never passes: 11 tries, about 10s of waiting, the last error returned
        slept.borrow_mut().clear();
        let mut n = 0;
        let r: std::io::Result<()> = retry(|| { n += 1; Err(denied()) }, again, sleep);
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(n, 11);
        assert_eq!(slept.borrow().iter().sum::<u128>(), 10230);
        // another error isn't retried
        let mut n = 0;
        let r: std::io::Result<()> = retry(|| { n += 1; Err(std::io::ErrorKind::NotFound.into()) }, again, sleep);
        assert!(r.is_err());
        assert_eq!(n, 1);
        assert!(held_open(std::io::ErrorKind::Other, Some(32)) && held_open(std::io::ErrorKind::Other, Some(33)) && !held_open(std::io::ErrorKind::Other, Some(2)));
    }
}
