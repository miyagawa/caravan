//! Where caravan keeps its files: CARAVAN_HOME, CARAVAN_CACHE_DIR and CARAVAN_LOG_DIR.

use crate::{platform, NAME};
use std::path::PathBuf;

fn home_dir() -> PathBuf {
    PathBuf::from(platform::home().unwrap_or_else(|| ".".into()))
}

/// CARAVAN_HOME, CARAVAN_CACHE_DIR and CARAVAN_LOG_DIR made absolute against the directory caravan was started in
/// (caravan and its builds change directory, and the builds get them too), and an empty one
/// taken for unset
pub(crate) fn absolute_home_vars() {
    let cwd = std::env::current_dir().ok();
    for k in ["CARAVAN_HOME", "CARAVAN_CACHE_DIR", "CARAVAN_LOG_DIR"] {
        let Some(v) = std::env::var_os(k) else { continue };
        let fixed = home_var_value(&v, cwd.as_deref());
        if fixed.as_deref() == Some(v.as_os_str()) {
            continue;
        }
        // SAFETY: called first in main, before any thread starts
        unsafe {
            match fixed {
                Some(f) => std::env::set_var(k, f),
                None => std::env::remove_var(k),
            }
        }
    }
}

/// What a CARAVAN_HOME-like variable set to `v` means: None for empty, else an absolute path
fn home_var_value(v: &std::ffi::OsStr, cwd: Option<&std::path::Path>) -> Option<std::ffi::OsString> {
    if v.is_empty() {
        return None;
    }
    let p = std::path::Path::new(v);
    Some(match cwd {
        Some(c) if p.is_relative() => c.join(p).into_os_string(),
        _ => v.to_os_string(),
    })
}

pub(crate) fn caravan_home() -> PathBuf {
    std::env::var_os("CARAVAN_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(format!(".{NAME}")))
}

/// CARAVAN_LOG_DIR: where the runs' logs go instead of their work directories, each run's in
/// a directory of its own
pub(crate) fn log_dir() -> Option<PathBuf> {
    std::env::var_os("CARAVAN_LOG_DIR").map(PathBuf::from)
}

pub(crate) fn cache_dir() -> PathBuf {
    std::env::var_os("CARAVAN_CACHE_DIR").map(PathBuf::from).unwrap_or_else(|| caravan_home().join("cache"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn home_vars_absolute_and_empty_unset() {
        use std::ffi::OsStr;
        let cwd = std::path::Path::new("/start");
        assert_eq!(super::home_var_value(OsStr::new(""), Some(cwd)), None);
        assert_eq!(super::home_var_value(OsStr::new("relhome"), Some(cwd)).unwrap(), cwd.join("relhome"));
        assert_eq!(super::home_var_value(OsStr::new("./a/../b"), Some(cwd)).unwrap(), cwd.join("./a/../b"));
        assert_eq!(super::home_var_value(OsStr::new("/abs/home"), Some(cwd)).unwrap(), "/abs/home");
        #[cfg(unix)]
        assert_eq!(super::home_var_value(OsStr::new("./a/../b"), Some(cwd)).unwrap(), "/start/./a/../b");
    }
}
