//! What Unix and Windows do differently, behind one set of names.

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

/// 10 more tries, the first after 10ms and each wait twice the last (about 10s in all)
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

/// Access denied (5), a sharing violation (32) or a lock violation (33)
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn held_open(kind: std::io::ErrorKind, raw: Option<i32>) -> bool {
    kind == std::io::ErrorKind::PermissionDenied || matches!(raw, Some(5 | 32 | 33))
}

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

pub fn windows_path_problem(rel: &Path) -> Option<&'static str> {
    rel.components().find_map(|c| windows_name_problem(&c.as_os_str().to_string_lossy()))
}

pub fn unpack_problem(rel: &Path) -> Option<&'static str> {
    if cfg!(windows) { windows_path_problem(rel) } else { None }
}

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
        let mut n = 0;
        let r = retry(|| { n += 1; if n < 3 { Err(denied()) } else { Ok(n) } }, again, sleep);
        assert_eq!(r.unwrap(), 3);
        assert_eq!(*slept.borrow(), [10, 20]);
        slept.borrow_mut().clear();
        let mut n = 0;
        let r: std::io::Result<()> = retry(|| { n += 1; Err(denied()) }, again, sleep);
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(n, 11);
        assert_eq!(slept.borrow().iter().sum::<u128>(), 10230);
        let mut n = 0;
        let r: std::io::Result<()> = retry(|| { n += 1; Err(std::io::ErrorKind::NotFound.into()) }, again, sleep);
        assert!(r.is_err());
        assert_eq!(n, 1);
        assert!(held_open(std::io::ErrorKind::Other, Some(32)) && held_open(std::io::ErrorKind::Other, Some(33)) && !held_open(std::io::ErrorKind::Other, Some(2)));
    }
}
