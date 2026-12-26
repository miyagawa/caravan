//! bead.toml (PER-144): a project's committed defaults for bead's own options, next to its
//! cpanfile, so a team shares them without wrapper scripts or environment variables.
//!
//! ```toml
//! [install]
//! cooldown = "3d"
//! cooldown-exempt = ["My::Internal"]
//! features = ["postgres"]
//! test = true
//! ```
//!
//! Only these keys: any other is an error naming the file and line, so a typo never turns a
//! policy off. What would weaken integrity or the audit (`no-integrity`, audit settings,
//! `force`) and hooks or commands are refused. The command line wins over the file, and so
//! does the environment for the cooldown keys (BEAD_COOLDOWN, BEAD_COOLDOWN_EXEMPT), the only
//! ones it sets (`test` and `features` have none: --test, --no-test, --feature and
//! --no-features on the command line override them); a higher layer's list replaces the
//! file's. A `cooldown-exempt` entry is one module or dist name: one with a comma or
//! whitespace is an error. Only the native commands of
//! the project read it, and only the bead.toml next to its cpanfile (no parent directories);
//! a bead.toml alone doesn't make a project. Paths in it, when a key takes one, are relative
//! to its directory. The compatibility front ends (cpanm, cpm, carton, carmel) ignore it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use toml::de::{DeTable, DeValue};
use toml::Spanned;

pub const NAME: &str = "bead.toml";

/// A value and the line of bead.toml that sets it
#[derive(Clone, Debug, PartialEq)]
pub struct Setting<T> {
    pub value: T,
    pub line: usize,
}

/// What a project's bead.toml sets
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub path: PathBuf,
    /// as written: checked (`cooldown::parse`) only when it's the cooldown in effect, so a
    /// higher layer (--cooldown, BEAD_COOLDOWN) can override a bad one
    pub cooldown: Option<Setting<String>>,
    pub cooldown_exempt: Option<Setting<Vec<String>>>,
    pub features: Option<Setting<Vec<String>>>,
    pub test: Option<Setting<bool>>,
}

impl Config {
    /// `path:line`, for messages and traces
    pub fn at(&self, line: usize) -> String {
        format!("{}:{line}", self.path.display())
    }

    /// The cooldown half of the policy (cooldown.rs combines it with the higher layers)
    pub fn cooldown_policy(&self) -> crate::cooldown::FilePolicy {
        crate::cooldown::FilePolicy {
            secs: self.cooldown.as_ref().map(|s| (crate::cooldown::parse(&s.value), self.at(s.line))),
            exempt: self.cooldown_exempt.as_ref().map(|s| (s.value.clone(), self.at(s.line))),
        }
    }
}

const KEYS: &str = "install.cooldown, install.cooldown-exempt, install.features, install.test";

/// Why a key that isn't taken isn't: refused ones say so, and settings that have a home
/// elsewhere say where
fn not_taken(table: Option<&str>, key: &str) -> String {
    let name = match table {
        Some(t) => format!("{t}.{key}"),
        None => key.to_string(),
    };
    let hint = format!("; bead.toml takes {KEYS}");
    match (table, key) {
        (_, "no-integrity" | "integrity" | "no-verify") => "bead.toml can't turn off integrity checks".to_string(),
        (_, "force") => "bead.toml can't make failed tests install (use -f on the command line)".to_string(),
        (Some("audit"), _) | (None, "audit" | "no-audit") => "bead.toml can't change or suppress the audit".to_string(),
        (_, "hooks" | "hook" | "commands" | "command" | "scripts" | "script" | "run" | "exec") => "bead.toml runs no hooks or commands".to_string(),
        (_, "mirror" | "mirrors") => format!("unknown key `{name}`: the cpanfile's `mirror` sets the project's mirror{hint}"),
        (_, "perl") => format!("unknown key `{name}`: .perl-version pins the perl, and the cpanfile's `requires 'perl'` sets the minimum{hint}"),
        (_, "prefs" | "distroprefs") => format!("unknown key `{name}`: vendor/prefs holds the project's distroprefs{hint}"),
        _ => format!("unknown key `{name}`{hint}"),
    }
}

/// 1-based line of a byte offset
fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

fn kind(v: &DeValue) -> &'static str {
    match v {
        DeValue::String(_) => "a string",
        DeValue::Integer(_) => "an integer",
        DeValue::Float(_) => "a number",
        DeValue::Boolean(_) => "a boolean",
        DeValue::Datetime(_) => "a date",
        DeValue::Array(_) => "an array",
        DeValue::Table(_) => "a table",
    }
}

/// A list of names: `["A", "B"]`
fn strings(v: &DeValue) -> Option<Vec<String>> {
    let DeValue::Array(a) = v else { return None };
    a.iter().map(|x| if let DeValue::String(s) = x.get_ref() { Some(s.to_string()) } else { None }).collect()
}

/// The first `cooldown-exempt` entry that can't be a name (a comma, a space, or empty):
/// its byte offset and text
fn bad_exempt(v: &DeValue) -> Option<(usize, String)> {
    let DeValue::Array(a) = v else { return None };
    a.iter().find_map(|x| match x.get_ref() {
        DeValue::String(s) if s.is_empty() || s.contains(|c: char| c == ',' || c.is_whitespace()) => Some((x.span().start, s.to_string())),
        _ => None,
    })
}

/// Parse bead.toml's text; errors are `path:line: message`, one per line
pub fn parse(path: &Path, text: &str) -> Result<Config, String> {
    let at = |line: usize| format!("{}:{line}", path.display());
    let root = DeTable::parse(text).map_err(|e| {
        let line = e.span().map(|s| line_of(text, s.start)).unwrap_or(1);
        format!("{}: {}", at(line), e.message().trim_end())
    })?;
    let mut c = Config { path: path.to_path_buf(), ..Config::default() };
    let mut errors: Vec<(usize, String)> = vec![];
    let line = |s: &Spanned<DeValue>| line_of(text, s.span().start);
    for (k, v) in root.get_ref().iter() {
        let kline = line_of(text, k.span().start);
        let key = k.get_ref().as_ref();
        let t = match v.get_ref() {
            DeValue::Table(t) if key == "install" => t,
            other if key == "install" => {
                errors.push((kline, format!("install must be a table ([install]), not {}", kind(other))));
                continue;
            }
            _ => {
                errors.push((kline, not_taken(None, key)));
                continue;
            }
        };
        for (k, v) in t.iter() {
            let kline = line_of(text, k.span().start);
            let key = k.get_ref().as_ref();
            let val = v.get_ref();
            let bad = |want: &str| (line(v), format!("install.{key} must be {want}, not {}", kind(val)));
            match key {
                "cooldown" => match val {
                    DeValue::String(s) => c.cooldown = Some(Setting { value: s.to_string(), line: line(v) }),
                    _ => errors.push(bad("a duration such as \"3d\" or \"12h\"")),
                },
                "cooldown-exempt" | "features" => match strings(val) {
                    // one exact name per entry: "A,B" or " Foo " would exempt nothing
                    Some(_) if key == "cooldown-exempt" && let Some(bad) = bad_exempt(val) => {
                        let (eline, entry) = bad;
                        errors.push((line_of(text, eline), format!("install.cooldown-exempt entry {entry:?}: give one module or dist name per entry, with no commas or spaces, as in [\"Foo\", \"Bar\"]")));
                    }
                    Some(mut list) => {
                        // features are a set: once each, sorted, so what an install records
                        // from them compares equal to them on the next run
                        if key == "features" {
                            list.sort();
                            list.dedup();
                        }
                        let s = Some(Setting { value: list, line: kline });
                        if key == "features" { c.features = s } else { c.cooldown_exempt = s }
                    }
                    None => errors.push(bad("a list of names, such as [\"Foo\", \"Bar\"]")),
                },
                "test" => match val {
                    DeValue::Boolean(b) => c.test = Some(Setting { value: *b, line: kline }),
                    _ => errors.push(bad("true or false")),
                },
                _ => errors.push((kline, not_taken(Some("install"), key))),
            }
        }
    }
    if errors.is_empty() {
        return Ok(c);
    }
    errors.sort();
    Err(errors.into_iter().map(|(l, e)| format!("{}: {e}", at(l))).collect::<Vec<_>>().join("\n"))
}

/// The bead.toml next to the project's cpanfile, in `dir`; None when there's none
pub fn load(dir: &Path) -> Result<Option<Config>, String> {
    let path = dir.join(NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&path, &text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

static LOADED: OnceLock<Option<Config>> = OnceLock::new();

/// The project's bead.toml, for a native command (`enter_project`); its cooldown goes to
/// cooldown.rs at once, before anything resolves
pub fn set(c: Option<Config>) {
    if let Some(c) = &c {
        crate::trace::mark(|| format!("read {}", c.path.display()));
        crate::cooldown::set_file(c.cooldown_policy());
    }
    let _ = LOADED.set(c);
}

/// The project's bead.toml; None outside a native command in a project, or without one
pub fn get() -> Option<&'static Config> {
    LOADED.get().and_then(Option::as_ref)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Result<Config, String> {
        parse(Path::new("/p/bead.toml"), text)
    }

    #[test]
    fn the_keys() {
        let c = p("# policy\n[install]\ncooldown = \"3d\"\ncooldown-exempt = [\"My::Internal\"]\nfeatures = [\"postgres\", \"x\"]\ntest = true\n").unwrap();
        assert_eq!(c.cooldown, Some(Setting { value: "3d".into(), line: 3 }));
        assert_eq!(c.cooldown_policy().secs, Some((Ok(3 * 86400), "/p/bead.toml:3".into())));
        assert_eq!(c.cooldown_exempt.unwrap().value, vec!["My::Internal"]);
        assert_eq!(c.features, Some(Setting { value: vec!["postgres".into(), "x".into()], line: 5 }));
        assert_eq!(c.test, Some(Setting { value: true, line: 6 }));
        assert_eq!(p("").unwrap(), Config { path: "/p/bead.toml".into(), ..Config::default() });
        // dotted keys are the same keys
        assert!(!p("install.test = false\n").unwrap().test.unwrap().value);
        assert_eq!(p("[install]\nfeatures = []\n").unwrap().features.unwrap().value, Vec::<String>::new());
        // a set: once each, sorted (an install's record of them then matches)
        assert_eq!(p("[install]\nfeatures = [\"rt\", \"pg\", \"rt\"]\n").unwrap().features.unwrap().value, vec!["pg", "rt"]);
    }

    #[test]
    fn unknown_and_refused_keys() {
        let e = p("[install]\ntest = true\njobs = 4\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:3: unknown key `install.jobs`; bead.toml takes install.cooldown,"), "{e}");
        let e = p("[install]\nno-integrity = true\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:2: bead.toml can't turn off integrity checks"), "{e}");
        let e = p("\n[install]\nforce = true\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:3: bead.toml can't make failed tests install"), "{e}");
        let e = p("[audit]\nignore = [\"CVE-1\"]\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:1: bead.toml can't change or suppress the audit"), "{e}");
        let e = p("[install]\ntest = true\n[hooks]\npre-install = \"rm -rf /\"\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:3: bead.toml runs no hooks or commands"), "{e}");
        let e = p("[install]\nmirror = \"http://x\"\n").unwrap_err();
        assert!(e.contains(":2: unknown key `install.mirror`: the cpanfile's `mirror`"), "{e}");
        let e = p("install = 3\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:1: install must be a table"), "{e}");
        let e = p("cooldown = \"3d\"\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:1: unknown key `cooldown`"), "{e}");
        // every error, in line order
        let e = p("[install]\nzzz = 1\naaa = 2\n").unwrap_err();
        assert_eq!(e.lines().map(|l| l.split(": ").next().unwrap()).collect::<Vec<_>>(), ["/p/bead.toml:2", "/p/bead.toml:3"]);
    }

    #[test]
    fn bad_values() {
        let e = p("[install]\ntest = \"yes\"\n").unwrap_err();
        assert_eq!(e, "/p/bead.toml:2: install.test must be true or false, not a string");
        let e = p("[install]\nfeatures = \"pg\"\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:2: install.features must be a list of names"), "{e}");
        // an exemption is one exact name: a list in one string, or spaces, would match nothing
        let e = p("[install]\ncooldown-exempt = [\n  \"Foo\",\n  \"A,B\",\n]\n").unwrap_err();
        assert_eq!(e, "/p/bead.toml:4: install.cooldown-exempt entry \"A,B\": give one module or dist name per entry, with no commas or spaces, as in [\"Foo\", \"Bar\"]");
        let e = p("[install]\ncooldown-exempt = [\" Foo \"]\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:2: install.cooldown-exempt entry \" Foo \": "), "{e}");
        assert!(p("[install]\ncooldown-exempt = [\"\"]\n").is_err());
        assert_eq!(p("[install]\ncooldown-exempt = [\"Plack\", \"Plack-Middleware-Foo\", \"My::Internal\"]\n").unwrap().cooldown_exempt.unwrap().value.len(), 3);
        let e = p("[install]\ncooldown-exempt = [1]\n").unwrap_err();
        assert!(e.contains("install.cooldown-exempt must be a list of names"), "{e}");
        // a bad duration is an error once it's the cooldown in effect (cooldown::check), not
        // when a higher layer overrides it
        let c = p("[install]\ncooldown = \"8d\"\n").unwrap();
        assert_eq!(c.cooldown_policy().secs, Some((Err("cooldown '8d' is too long: the most is 7d".into()), "/p/bead.toml:2".into())));
        let e = p("[install]\ncooldown = 3\n").unwrap_err();
        assert!(e.contains("must be a duration"), "{e}");
        // TOML syntax errors carry the line too
        let e = p("[install]\ntest = \n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:2: "), "{e}");
        let e = p("[install]\ntest = true\ntest = false\n").unwrap_err();
        assert!(e.starts_with("/p/bead.toml:3: "), "{e}");
    }
}
