//! caravan.toml: a project's committed defaults for the main CLI's options, next to its
//! cpanfile, so a team shares them without wrapper scripts or environment variables.
//!
//! ```toml
//! [install]
//! cooldown = "3d"
//! cooldown-exempt = ["My::Internal"]
//! features = ["postgres"]
//! distroprefs = ["etc/prefs"]
//! disable = ["make-j"]
//! show-logs = true
//! configure-timeout = 300
//! build-timeout = 3600
//! test-timeout = 1800
//! retries = 2
//! index-max-age = "1h"
//! pure-perl = true
//! lock-test-deps = true
//!
//! [perl]
//! download = false
//!
//! [exec]
//! keep-perl5lib = true
//!
//! [[audit.ignore]]
//! id = "CPANSA-Foo-2024-01"
//! reason = "patched in our Foo 1.201"
//! until = "2027-06-30"
//!
//! [[index]]
//! name = "corp"
//! url = "https://pan.corp/"
//! # default = true   replaces public CPAN; explicit = true: only for [sources]
//!
//! [sources]
//! "Corp::Util" = { index = "corp" }
//! ```
//!
//! Only these keys: any other is an error naming the file and line, so a typo never turns a
//! policy off. What would weaken integrity or the audit (`no-integrity`, turning the audit
//! off, `force`) and hooks or commands are refused; `[[audit.ignore]]` acknowledges one
//! advisory by id, with a reason (required) and an optional `until` date, and has no
//! variable or flag. `[[index]]` and `[sources]` are the project's package indexes
//! and the modules pinned to one (`crate::indexes`): an index URL can't carry a
//! login (~/.netrc has it), a query or a fragment. Each key has a CARAVAN_ variable (`ENV`), and
//! the command line wins over it where a flag exists, which wins over the file; each setting
//! is taken on its own, and a higher layer's list replaces the file's. A `cooldown-exempt`
//! entry is one module or dist name: one with a comma or whitespace is an error. Only the
//! main CLI's commands in the project read it, and only the caravan.toml next to its cpanfile
//! (no parent directories); a caravan.toml alone doesn't make a project. `distroprefs` paths
//! are relative to its directory. The compatibility front ends (cpanm, cpm, carton,
//! carmel), scripts' and tools' environments ignore it, and CARAVAN_FEATURES with it.

use std::path::{Path, PathBuf};
use toml::de::{DeTable, DeValue};
use toml::Spanned;

pub const NAME: &str = "caravan.toml";

/// A value and the line of caravan.toml that sets it
#[derive(Clone, Debug, PartialEq)]
pub struct Setting<T> {
    pub value: T,
    pub line: usize,
}

/// What a project's caravan.toml sets
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub path: PathBuf,
    /// as written: checked (`cooldown::parse`) only when it's the cooldown in effect, so a
    /// higher layer (--cooldown, CARAVAN_COOLDOWN) can override a bad one
    pub cooldown: Option<Setting<String>>,
    pub cooldown_exempt: Option<Setting<Vec<String>>>,
    pub features: Option<Setting<Vec<String>>>,
    /// absolute: relative to caravan.toml's directory
    pub distroprefs: Option<Setting<Vec<PathBuf>>>,
    pub disable: Option<Setting<Vec<String>>>,
    pub enable: Option<Setting<Vec<String>>>,
    pub show_logs: Option<Setting<bool>>,
    /// seconds a configure, build or test step may go without output (0: no limit)
    pub configure_timeout: Option<Setting<u64>>,
    pub build_timeout: Option<Setting<u64>>,
    pub test_timeout: Option<Setting<u64>>,
    /// how many more times a download that failed in a way that can pass is tried
    pub retries: Option<Setting<u32>>,
    /// seconds a package index's cached copy is used without asking its server
    pub index_max_age: Option<Setting<u64>>,
    /// install pure-Perl builds (PUREPERL_ONLY=1 / --pureperl-only)
    pub pure_perl: Option<Setting<bool>>,
    /// installs pin the dependencies' test requirements in cpanfile.snapshot
    pub lock_test_deps: Option<Setting<bool>>,
    /// public CPAN's archives must have PAUSE's signature (`pause`)
    pub verify_pause_signatures: Option<Setting<bool>>,
    pub perl_download: Option<Setting<bool>>,
    pub keep_perl5lib: Option<Setting<bool>>,
    /// `[[audit.ignore]]`: the advisories the project acknowledges, in file order
    pub audit_ignore: Vec<AuditIgnore>,
    /// `[[index]]`: the project's package indexes, in file order
    pub indexes: Vec<IndexEntry>,
    /// `[sources]`: modules pinned to one of them, in file order
    pub sources: Vec<SourceEntry>,
}

/// An `[[index]]` entry
#[derive(Clone, Debug, PartialEq)]
pub struct IndexEntry {
    pub name: String,
    /// as written; a path, absolute against caravan.toml's directory, is a file: URL
    pub url: String,
    /// replaces public CPAN
    pub default: bool,
    /// asked only for the modules `[sources]` pins to it
    pub explicit: bool,
    /// the entry's line (its first key's)
    pub line: usize,
}

/// A `[sources]` entry: `"Corp::Util" = { index = "corp" }`
#[derive(Clone, Debug, PartialEq)]
pub struct SourceEntry {
    pub module: String,
    pub index: String,
    pub line: usize,
}

/// An `[[audit.ignore]]` entry: one advisory id the audit doesn't report, and why
#[derive(Clone, Debug, PartialEq)]
pub struct AuditIgnore {
    pub id: String,
    pub reason: String,
    /// "YYYY-MM-DD": from this date on (UTC) the advisory reports again
    pub until: Option<String>,
    /// the entry's line (its `id`'s)
    pub line: usize,
}

impl Config {
    /// `path:line`, for messages and traces
    pub fn at(&self, line: usize) -> String {
        format!("{}:{line}", self.path.display())
    }

    /// A setting's value and where it is, as `pick` takes a layer
    pub fn layer<T: Clone>(&self, s: &Option<Setting<T>>) -> Option<(T, String)> {
        s.as_ref().map(|s| (s.value.clone(), self.at(s.line)))
    }

    /// The cooldown half of the policy (cooldown.rs combines it with the higher layers)
    pub fn cooldown_policy(&self) -> crate::cooldown::FilePolicy {
        crate::cooldown::FilePolicy {
            secs: self.cooldown.as_ref().map(|s| (crate::cooldown::parse(&s.value), self.at(s.line))),
            exempt: self.cooldown_exempt.as_ref().map(|s| (s.value.clone(), self.at(s.line))),
        }
    }
}

/// Each table and its keys, and the CARAVAN_ variable each key has
pub const ENV: &[(&str, &[(&str, &str)])] = &[
    (
        "install",
        &[
            ("cooldown", "CARAVAN_COOLDOWN"),
            ("cooldown-exempt", "CARAVAN_COOLDOWN_EXEMPT"),
            ("features", "CARAVAN_FEATURES"),
            ("distroprefs", "CARAVAN_DISTROPREFS"),
            ("disable", "CARAVAN_DISABLE"),
            ("enable", "CARAVAN_ENABLE"),
            ("show-logs", "CARAVAN_SHOW_LOGS"),
            ("configure-timeout", "CARAVAN_CONFIGURE_TIMEOUT"),
            ("build-timeout", "CARAVAN_BUILD_TIMEOUT"),
            ("test-timeout", "CARAVAN_TEST_TIMEOUT"),
            ("retries", "CARAVAN_RETRIES"),
            ("index-max-age", "CARAVAN_INDEX_MAX_AGE"),
            ("pure-perl", "CARAVAN_PURE_PERL"),
            ("lock-test-deps", "CARAVAN_LOCK_TEST_DEPS"),
            ("verify-pause-signatures", "CARAVAN_VERIFY_PAUSE_SIGNATURES"),
        ],
    ),
    ("perl", &[("download", "CARAVAN_NO_PERL_DOWNLOAD")]),
    ("exec", &[("keep-perl5lib", "CARAVAN_KEEP_PERL5LIB")]),
];

/// The keys an `[[audit.ignore]]` entry takes
pub(crate) const IGNORE_KEYS: &[&str] = &["id", "reason", "until"];

/// The keys an `[[index]]` entry takes
pub(crate) const INDEX_KEYS: &[&str] = &["name", "url", "default", "explicit"];

/// What a table takes, for an unknown key's message
fn takes(table: Option<&str>) -> String {
    match table.and_then(|t| ENV.iter().find(|(n, _)| *n == t)) {
        Some((t, keys)) => format!("; [{t}] takes {}", keys.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")),
        None if table == Some("audit") => "; [audit] takes ignore ([[audit.ignore]] entries)".to_string(),
        None => format!("; caravan.toml takes {}, [[audit.ignore]], [[index]], [sources]", ENV.iter().map(|(t, _)| format!("[{t}]")).collect::<Vec<_>>().join(", ")),
    }
}

/// Why a key that isn't taken isn't: refused ones say so, and settings that have a home
/// elsewhere say where
fn not_taken(table: Option<&str>, key: &str) -> String {
    let name = match table {
        Some(t) => format!("{t}.{key}"),
        None => key.to_string(),
    };
    let hint = takes(table);
    match (table, key) {
        (_, "no-integrity" | "integrity" | "no-verify") => "caravan.toml can't turn off integrity checks".to_string(),
        (_, "force") => "caravan.toml can't make failed tests install".to_string(),
        (Some("install"), "test") => "install.test is gone: caravan install doesn't test dependencies; caravan test-deps does, and lock-test-deps = true pins what their tests need".to_string(),
        (Some("audit"), "disable" | "off" | "skip" | "enable" | "enabled" | "fail-on") | (None, "no-audit") => {
            "caravan.toml can't turn off the audit: [[audit.ignore]] acknowledges one advisory, with a reason".to_string()
        }
        (_, "hooks" | "hook" | "commands" | "command" | "scripts" | "script" | "run" | "exec") => "caravan.toml runs no hooks or commands".to_string(),
        (Some("install"), "mirror-only") => "install.mirror-only is gone: make the mirror the default index, an [[index]] with default = true, which replaces public CPAN".to_string(),
        (_, "mirror" | "mirrors") => format!("unknown key `{name}`: [[index]] entries (or the cpanfile's `mirror` lines) set the project's package indexes{hint}"),
        (_, "perl") | (Some("perl"), "version" | "pin") => format!("unknown key `{name}`: .perl-version pins the perl, and the cpanfile's `requires 'perl'` sets the minimum{hint}"),
        (_, "prefs" | "distroprefs") => format!("unknown key `{name}`: vendor/prefs holds the project's distroprefs, and install.distroprefs names more directories{hint}"),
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

/// A calendar date as "YYYY-MM-DD", from a TOML date (`2027-06-30`) or a string
fn date(v: &DeValue) -> Option<String> {
    let s = match v {
        DeValue::Datetime(d) if d.time.is_none() && d.offset.is_none() => d.date?.to_string(),
        DeValue::String(s) => s.to_string(),
        _ => return None,
    };
    is_date(&s).then_some(s)
}

/// A calendar date written as "YYYY-MM-DD"
pub(crate) fn is_date(s: &str) -> bool {
    is_date_opt(s).is_some()
}

fn is_date_opt(s: &str) -> Option<()> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !s.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d): (u32, u32, u32) = (s[..4].parse().ok()?, s[5..7].parse().ok()?, s[8..].parse().ok()?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (1..=days).contains(&d).then_some(())
}

/// `[audit]`: `ignore`, a list of `[[audit.ignore]]` entries, each an advisory id and a
/// reason, with an optional `until` date; an id twice is an error
fn audit_table(text: &str, t: &DeTable, out: &mut Vec<AuditIgnore>, errors: &mut Vec<(usize, String)>) {
    for (k, v) in t.iter() {
        let kline = line_of(text, k.span().start);
        let key = k.get_ref().as_ref();
        if key != "ignore" {
            errors.push((kline, not_taken(Some("audit"), key)));
            continue;
        }
        let entries = match v.get_ref() {
            DeValue::Array(a) if a.iter().all(|e| matches!(e.get_ref(), DeValue::Table(_))) => a,
            other => {
                errors.push((kline, format!("audit.ignore must be a list of [[audit.ignore]] tables, each with an id and a reason, not {}", kind(other))));
                continue;
            }
        };
        for e in entries.iter() {
            let DeValue::Table(e) = e.get_ref() else { continue };
            let mut line = line_of(text, e.iter().next().map_or(v.span().start, |(k, _)| k.span().start));
            let (mut id, mut reason, mut until) = (None, None, None);
            let mut bad = vec![];
            for (k, v) in e.iter() {
                let l = line_of(text, k.span().start);
                let val = v.get_ref();
                match k.get_ref().as_ref() {
                    "id" => match val {
                        DeValue::String(s) if !s.trim().is_empty() && !s.contains(char::is_whitespace) => {
                            id = Some(s.to_string());
                            line = l;
                        }
                        _ => bad.push((l, format!("audit.ignore id must be an advisory id such as \"CPANSA-Foo-2024-01\", not {}", if let DeValue::String(s) = val { format!("{:?}", s.as_ref()) } else { kind(val).to_string() }))),
                    },
                    "reason" => match val {
                        DeValue::String(s) => reason = Some((l, s.trim().to_string())),
                        _ => bad.push((l, format!("audit.ignore reason must be a string, not {}", kind(val)))),
                    },
                    "until" => match date(val) {
                        Some(d) => until = Some(d),
                        None => bad.push((l, format!("audit.ignore until must be a date such as 2027-06-30, not {}", if let DeValue::String(s) = val { format!("{:?}", s.as_ref()) } else { kind(val).to_string() }))),
                    },
                    other => bad.push((l, format!("unknown key `audit.ignore.{other}`; [[audit.ignore]] takes {}", IGNORE_KEYS.join(", ")))),
                }
            }
            let name = id.as_deref().map_or(String::new(), |i| format!(" {i}"));
            if id.is_none() && !bad.iter().any(|(_, m): &(usize, String)| m.starts_with("audit.ignore id ")) {
                bad.push((line, "audit.ignore entry has no id: give the advisory's id, such as id = \"CPANSA-Foo-2024-01\"".to_string()));
            }
            match &reason {
                Some((_, r)) if !r.is_empty() => {}
                Some((l, _)) => bad.push((*l, format!("audit.ignore entry{name}: reason is empty: say why the advisory doesn't apply"))),
                None => bad.push((line, format!("audit.ignore entry{name} has no reason: say why the advisory doesn't apply, as reason = \"...\""))),
            }
            if let Some(i) = &id
                && let Some(first) = out.iter().find(|x| x.id == *i)
            {
                bad.push((line, format!("audit.ignore entry {i}: already acknowledged on line {}", first.line)));
            }
            if bad.is_empty() {
                out.push(AuditIgnore { id: id.unwrap_or_default(), reason: reason.map(|(_, r)| r).unwrap_or_default(), until, line });
            } else {
                errors.extend(bad);
            }
        }
    }
}

/// `[[index]]`: each a name and a url, `default = true` (one at most) or `explicit = true`;
/// a name twice is an error, and so is a url with a login, a query or a fragment
fn index_entries(text: &str, dir: &Path, at: usize, entries: &[Spanned<DeValue>], out: &mut Vec<IndexEntry>, errors: &mut Vec<(usize, String)>) {
    for e in entries {
        let DeValue::Table(e) = e.get_ref() else { continue };
        // its first key's line (the table iterates its keys sorted)
        let line = line_of(text, e.iter().map(|(k, _)| k.span().start).min().unwrap_or(at));
        let (mut name, mut url, mut default, mut explicit) = (None, None, false, false);
        let mut bad = vec![];
        for (k, v) in e.iter() {
            let l = line_of(text, k.span().start);
            let val = v.get_ref();
            match (k.get_ref().as_ref(), val) {
                ("name", DeValue::String(s)) if !s.trim().is_empty() && !s.contains(char::is_whitespace) => name = Some(s.to_string()),
                ("name", _) => bad.push((l, format!("index name must be a name such as \"corp\", with no spaces, not {}", if let DeValue::String(s) = val { format!("{:?}", s.as_ref()) } else { kind(val).to_string() }))),
                ("url", DeValue::String(s)) if !s.trim().is_empty() => match crate::indexes::bad_toml_url(s) {
                    Some(why) => bad.push((l, format!("index url {}: it {why}", crate::log::redact_uri(s)))),
                    // a directory: next to caravan.toml, as distroprefs are
                    None if !s.contains("://") && !s.starts_with("file:") => url = Some(crate::http::file_url(&dir.join(s.to_string()))),
                    None if crate::http::file_url_path(s).is_some_and(|p| p.as_ref().is_ok_and(|p| p.is_relative())) => url = Some(crate::http::file_url(&dir.join(crate::http::file_url_path(s).unwrap().unwrap()))),
                    None => url = Some(s.to_string()),
                },
                ("url", _) => bad.push((l, format!("index url must be a URL or a directory, not {}", kind(val)))),
                ("default", DeValue::Boolean(b)) => default = *b,
                ("explicit", DeValue::Boolean(b)) => explicit = *b,
                (key @ ("default" | "explicit"), _) => bad.push((l, format!("index {key} must be true or false, not {}", kind(val)))),
                (other, _) => bad.push((l, format!("unknown key `index.{other}`; [[index]] takes {}", INDEX_KEYS.join(", ")))),
            }
        }
        let shown = name.as_deref().map_or(String::new(), |n| format!(" {n}"));
        if name.is_none() && !bad.iter().any(|(_, m): &(usize, String)| m.starts_with("index name ")) {
            bad.push((line, "index entry has no name: give it one, such as name = \"corp\" ([sources] and messages use it)".to_string()));
        }
        if url.is_none() && !bad.iter().any(|(_, m): &(usize, String)| m.starts_with("index url ")) {
            bad.push((line, format!("index entry{shown} has no url: give the index's base URL, such as url = \"https://pan.corp/\"")));
        }
        if default && explicit {
            bad.push((line, format!("index entry{shown} is both default and explicit: the default index is asked for every module")));
        }
        if let Some(n) = &name
            && let Some(first) = out.iter().find(|x| x.name == *n)
        {
            bad.push((line, format!("index entry {n}: the name is already the index on line {}", first.line)));
        }
        if default && let Some(first) = out.iter().find(|x| x.default) {
            bad.push((line, format!("index entry{shown}: {} on line {} is the default index already; one replaces public CPAN", first.name, first.line)));
        }
        if bad.is_empty() {
            out.push(IndexEntry { name: name.unwrap_or_default(), url: url.unwrap_or_default(), default, explicit, line });
        } else {
            errors.extend(bad);
        }
    }
}

/// `[sources]`: a module and the index it comes from alone, `"Corp::Util" = { index = "corp" }`
fn sources_table(text: &str, t: &DeTable, out: &mut Vec<SourceEntry>, errors: &mut Vec<(usize, String)>) {
    for (k, v) in t.iter() {
        let line = line_of(text, k.span().start);
        let module = k.get_ref().to_string();
        let index = match v.get_ref() {
            DeValue::Table(e) => {
                let mut index = None;
                for (k2, v2) in e.iter() {
                    match (k2.get_ref().as_ref(), v2.get_ref()) {
                        ("index", DeValue::String(s)) => index = Some(s.to_string()),
                        ("index", other) => errors.push((line_of(text, k2.span().start), format!("sources: {module}'s index must be an [[index]] name, not {}", kind(other)))),
                        (other, _) => errors.push((line_of(text, k2.span().start), format!("unknown key `sources.{module}.{other}`; a [sources] entry takes index"))),
                    }
                }
                index
            }
            other => {
                errors.push((line, format!("sources: {module} must be a table naming its index, as {{ index = \"corp\" }}, not {}", kind(other))));
                continue;
            }
        };
        match index {
            Some(index) => out.push(SourceEntry { module, index, line }),
            None if !errors.iter().any(|(l, _)| *l == line) => errors.push((line, format!("sources: {module} names no index: give it one, as {{ index = \"corp\" }}"))),
            None => {}
        }
    }
}

/// Parse caravan.toml's text; errors are `path:line: message`, one per line
pub fn parse(path: &Path, text: &str) -> Result<Config, String> {
    let at = |line: usize| format!("{}:{line}", path.display());
    let root = DeTable::parse(text).map_err(|e| {
        let line = e.span().map(|s| line_of(text, s.start)).unwrap_or(1);
        format!("{}: {}", at(line), e.message().trim_end())
    })?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut c = Config { path: path.to_path_buf(), ..Config::default() };
    let mut errors: Vec<(usize, String)> = vec![];
    let line = |s: &Spanned<DeValue>| line_of(text, s.span().start);
    for (k, v) in root.get_ref().iter() {
        let kline = line_of(text, k.span().start);
        let table = k.get_ref().as_ref();
        if table == "audit" {
            match v.get_ref() {
                DeValue::Table(t) => audit_table(text, t, &mut c.audit_ignore, &mut errors),
                other => errors.push((kline, format!("audit must be a table ([[audit.ignore]] entries), not {}", kind(other)))),
            }
            continue;
        }
        if table == "index" {
            match v.get_ref() {
                DeValue::Array(a) if a.iter().all(|e| matches!(e.get_ref(), DeValue::Table(_))) => index_entries(text, dir, v.span().start, a, &mut c.indexes, &mut errors),
                other => errors.push((kline, format!("index must be a list of [[index]] tables, each with a name and a url, not {}", kind(other)))),
            }
            continue;
        }
        if table == "sources" {
            match v.get_ref() {
                DeValue::Table(t) => sources_table(text, t, &mut c.sources, &mut errors),
                other => errors.push((kline, format!("sources must be a table ([sources], as \"Corp::Util\" = {{ index = \"corp\" }}), not {}", kind(other)))),
            }
            continue;
        }
        let known = ENV.iter().any(|(t, _)| *t == table);
        let t = match v.get_ref() {
            DeValue::Table(t) if known => t,
            other if known => {
                let why = match table {
                    "perl" => ": .perl-version pins the perl",
                    "exec" => ": caravan.toml runs no hooks or commands",
                    _ => "",
                };
                errors.push((kline, format!("{table} must be a table ([{table}]), not {}{why}", kind(other))));
                continue;
            }
            _ => {
                errors.push((kline, not_taken(None, table)));
                continue;
            }
        };
        for (k, v) in t.iter() {
            let kline = line_of(text, k.span().start);
            let key = k.get_ref().as_ref();
            let val = v.get_ref();
            let bad = |want: &str| (line(v), format!("{table}.{key} must be {want}, not {}", kind(val)));
            let flag = |slot: &mut Option<Setting<bool>>, errors: &mut Vec<(usize, String)>| match val {
                DeValue::Boolean(b) => *slot = Some(Setting { value: *b, line: kline }),
                _ => errors.push(bad("true or false")),
            };
            match (table, key) {
                ("install", "cooldown") => match val {
                    DeValue::String(s) => c.cooldown = Some(Setting { value: s.to_string(), line: line(v) }),
                    _ => errors.push(bad("a duration such as \"3d\" or \"12h\"")),
                },
                ("install", "cooldown-exempt" | "features" | "disable" | "enable") => match strings(val) {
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
                        match key {
                            "features" => c.features = s,
                            "disable" => c.disable = s,
                            "enable" => c.enable = s,
                            _ => c.cooldown_exempt = s,
                        }
                    }
                    None => errors.push(bad("a list of names, such as [\"Foo\", \"Bar\"]")),
                },
                ("install", "distroprefs") => match strings(val) {
                    Some(list) => c.distroprefs = Some(Setting { value: list.iter().map(|p| dir.join(p)).collect(), line: kline }),
                    None => errors.push(bad("a list of directories, such as [\"etc/prefs\"]")),
                },
                ("install", "show-logs") => flag(&mut c.show_logs, &mut errors),
                ("install", "pure-perl") => flag(&mut c.pure_perl, &mut errors),
                ("install", "lock-test-deps") => flag(&mut c.lock_test_deps, &mut errors),
                ("install", "verify-pause-signatures") => flag(&mut c.verify_pause_signatures, &mut errors),
                ("install", "configure-timeout" | "build-timeout" | "test-timeout") => match val {
                    DeValue::Integer(i) if let Ok(n) = u64::from_str_radix(i.as_str(), i.radix()) => {
                        let s = Some(Setting { value: n, line: kline });
                        match key {
                            "configure-timeout" => c.configure_timeout = s,
                            "build-timeout" => c.build_timeout = s,
                            _ => c.test_timeout = s,
                        }
                    }
                    _ => errors.push(bad("a number of seconds (0: no limit)")),
                },
                ("install", "retries") => match val {
                    DeValue::Integer(i) if let Ok(n) = u32::from_str_radix(i.as_str(), i.radix()) => c.retries = Some(Setting { value: n, line: kline }),
                    _ => errors.push(bad("a number of retries (0: none)")),
                },
                ("install", "index-max-age") => match val {
                    DeValue::Integer(i) if let Ok(n) = u64::from_str_radix(i.as_str(), i.radix()) => c.index_max_age = Some(Setting { value: n, line: kline }),
                    DeValue::String(s) if let Ok(n) = parse_age(s) => c.index_max_age = Some(Setting { value: n, line: kline }),
                    _ => errors.push(bad("a time such as \"1h\" or \"30m\", or a number of seconds (0: check on every run)")),
                },
                ("perl", "download") => flag(&mut c.perl_download, &mut errors),
                ("exec", "keep-perl5lib") => flag(&mut c.keep_perl5lib, &mut errors),
                _ => errors.push((kline, not_taken(Some(table), key))),
            }
        }
    }
    // a [sources] entry names an [[index]] of this file
    for src in &c.sources {
        if !c.indexes.iter().any(|i| i.name == src.index) {
            let names: Vec<&str> = c.indexes.iter().map(|i| i.name.as_str()).collect();
            let have = if names.is_empty() { "there's no [[index]]".to_string() } else { format!("the [[index]] names are {}", names.join(", ")) };
            errors.push((src.line, format!("sources: {} names the index {:?}, which isn't an [[index]] here ({have})", src.module, src.index)));
        }
    }
    if errors.is_empty() {
        return Ok(c);
    }
    errors.sort();
    Err(errors.into_iter().map(|(l, e)| format!("{}: {e}", at(l))).collect::<Vec<_>>().join("\n"))
}

/// The caravan.toml next to the project's cpanfile, in `dir`; None when there's none
pub fn load(dir: &Path) -> Result<Option<Config>, String> {
    let path = dir.join(NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&path, &text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// A CARAVAN_ switch: unset or empty says nothing, `0` is off, anything else on
pub fn env_bool(var: &str) -> Option<bool> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(|v| v != "0")
}

/// A CARAVAN_ list of names, comma-separated: set but empty is an empty list, which clears
/// caravan.toml's
pub fn env_list(var: &str) -> Option<Vec<String>> {
    std::env::var(var).ok().map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
}

/// A CARAVAN_ number of seconds: unset or empty says nothing; anything but a whole number is
/// an error
pub fn env_secs(var: &str) -> Result<Option<u64>, String> {
    match std::env::var(var) {
        Ok(v) if !v.trim().is_empty() => v.trim().parse().map(Some).map_err(|_| format!("{var} must be a number of seconds (0: no limit), not {v:?}")),
        _ => Ok(None),
    }
}

/// An age: `90s`, `30m`, `1h`, `2d`; a bare number is seconds
pub fn parse_age(s: &str) -> Result<u64, ()> {
    let s = s.trim();
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let mult = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return Err(()),
    };
    n.parse::<u64>().map(|n| n.saturating_mul(mult)).map_err(|_| ())
}

/// A setting's value from the highest layer that has one (the command line, the
/// environment, caravan.toml), else `default`; CARAVAN_TRACE says which, when `trace` (the main
/// CLI's project commands: the front ends' settings aren't caravan.toml's)
pub fn pick<T>(key: &str, trace: bool, layers: impl IntoIterator<Item = Option<(T, String)>>, default: T, show: impl Fn(&T) -> String) -> T {
    let (v, from) = layers.into_iter().flatten().next().unwrap_or((default, "default".to_string()));
    if trace {
        crate::trace::mark(|| format!("setting {key} = {} ({from})", show(&v)));
    }
    v
}

/// `[a, b]`, as a list setting is traced
pub fn show_list<T: AsRef<std::ffi::OsStr>>(l: &[T]) -> String {
    format!("[{}]", l.iter().map(|s| s.as_ref().to_string_lossy().into_owned()).collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Result<Config, String> {
        parse(Path::new("/p/caravan.toml"), text)
    }

    #[test]
    fn the_keys() {
        let c = p("# policy\n[install]\ncooldown = \"3d\"\ncooldown-exempt = [\"My::Internal\"]\nfeatures = [\"postgres\", \"x\"]\nshow-logs = true\n").unwrap();
        assert_eq!(c.cooldown, Some(Setting { value: "3d".into(), line: 3 }));
        assert_eq!(c.cooldown_policy().secs, Some((Ok(3 * 86400), "/p/caravan.toml:3".into())));
        assert_eq!(c.cooldown_exempt.unwrap().value, vec!["My::Internal"]);
        assert_eq!(c.features, Some(Setting { value: vec!["postgres".into(), "x".into()], line: 5 }));
        assert_eq!(c.show_logs, Some(Setting { value: true, line: 6 }));
        assert_eq!(p("").unwrap(), Config { path: "/p/caravan.toml".into(), ..Config::default() });
        // dotted keys are the same keys
        assert!(!p("install.show-logs = false\n").unwrap().show_logs.unwrap().value);
        assert_eq!(p("[install]\nfeatures = []\n").unwrap().features.unwrap().value, Vec::<String>::new());
        // a set: once each, sorted (an install's record of them then matches)
        assert_eq!(p("[install]\nfeatures = [\"rt\", \"pg\", \"rt\"]\n").unwrap().features.unwrap().value, vec!["pg", "rt"]);
    }

    #[test]
    fn pure_perl_keys() {
        let c = p("[install]\npure-perl = true\nlock-test-deps = true\n").unwrap();
        assert_eq!(c.pure_perl, Some(Setting { value: true, line: 2 }));
        assert_eq!(c.lock_test_deps, Some(Setting { value: true, line: 3 }));
        let e = p("[install]\nlock-test-deps = 1\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: install.lock-test-deps must be true or false, not an integer");
        let e = p("[install]\npure-perl = \"yes\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: install.pure-perl must be true or false, not a string");
    }

    #[test]
    fn the_other_keys() {
        let c = p("[install]\npure-perl = true\ndistroprefs = [\"etc/prefs\", \"/abs\"]\ndisable = [\"make-j\"]\nshow-logs = false\n[perl]\ndownload = false\n[exec]\nkeep-perl5lib = true\n").unwrap();
        // relative to caravan.toml's directory
        assert_eq!(c.distroprefs.clone().unwrap().value, vec![PathBuf::from("/p/etc/prefs"), PathBuf::from("/abs")]);
        assert_eq!(c.disable.clone().unwrap().value, vec!["make-j"]);
        assert_eq!(c.show_logs, Some(Setting { value: false, line: 5 }));
        assert_eq!(c.perl_download, Some(Setting { value: false, line: 7 }));
        assert_eq!(c.keep_perl5lib.as_ref().map(|s| s.value), Some(true));
        assert_eq!(c.layer(&c.keep_perl5lib), Some((true, "/p/caravan.toml:9".into())));
        let e = p("[perl]\ndownload = \"no\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: perl.download must be true or false, not a string");
        let e = p("[install]\ndistroprefs = \"etc/prefs\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: install.distroprefs must be a list of directories"), "{e}");
        // every key has its variable
        assert_eq!(ENV.iter().map(|(_, k)| k.len()).sum::<usize>(), 17);
        assert_eq!(p("[install]\nverify-pause-signatures = true\n").unwrap().verify_pause_signatures, Some(Setting { value: true, line: 2 }));
        let c = p("[install]\nconfigure-timeout = 600\nbuild-timeout = 0\ntest-timeout = 7_200\n").unwrap();
        assert_eq!(c.configure_timeout, Some(Setting { value: 600, line: 2 }));
        assert_eq!(c.build_timeout.map(|s| s.value), Some(0));
        assert_eq!(c.test_timeout.map(|s| s.value), Some(7200));
        for bad in ["\"10m\"", "-1", "1.5", "true"] {
            let e = p(&format!("[install]\ntest-timeout = {bad}\n")).unwrap_err();
            assert!(e.starts_with("/p/caravan.toml:2: install.test-timeout must be a number of seconds"), "{bad}: {e}");
        }
        assert_eq!(p("[install]\nretries = 5\n").unwrap().retries, Some(Setting { value: 5, line: 2 }));
        for bad in ["\"3\"", "-1", "1.5"] {
            let e = p(&format!("[install]\nretries = {bad}\n")).unwrap_err();
            assert!(e.starts_with("/p/caravan.toml:2: install.retries must be a number of retries (0: none)"), "{bad}: {e}");
        }
        for (given, secs) in [("\"1h\"", 3600), ("\"30m\"", 1800), ("\"2d\"", 172800), ("\"90s\"", 90), ("\"0\"", 0), ("0", 0), ("600", 600)] {
            assert_eq!(p(&format!("[install]\nindex-max-age = {given}\n")).unwrap().index_max_age.map(|s| s.value), Some(secs), "{given}");
        }
        for bad in ["\"1w\"", "\"soon\"", "\"\"", "-1", "1.5", "true"] {
            let e = p(&format!("[install]\nindex-max-age = {bad}\n")).unwrap_err();
            assert!(e.starts_with("/p/caravan.toml:2: install.index-max-age must be a time such as \"1h\""), "{bad}: {e}");
        }
    }

    #[test]
    fn pick_takes_the_highest_layer() {
        let l = |v: u8, f: &str| Some((v, f.to_string()));
        assert_eq!(pick("k", false, [None, l(2, "env"), l(3, "file")], 0, u8::to_string), 2);
        assert_eq!(pick("k", false, [l(1, "cli"), l(2, "env"), l(3, "file")], 0, u8::to_string), 1);
        assert_eq!(pick("k", false, [None, None, None], 9, u8::to_string), 9);
    }

    #[test]
    fn unknown_and_refused_keys() {
        let e = p("[install]\npure-perl = true\njobs = 4\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:3: unknown key `install.jobs`; [install] takes cooldown, cooldown-exempt, features, distroprefs, disable, enable, show-logs, configure-timeout, build-timeout, test-timeout, retries, index-max-age, pure-perl, lock-test-deps, verify-pause-signatures");
        let e = p("[perl]\nversion = \"5.40\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: unknown key `perl.version`: .perl-version pins the perl"), "{e}");
        assert!(e.ends_with("; [perl] takes download"), "{e}");
        let e = p("perl = \"5.40\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:1: perl must be a table ([perl]), not a string: .perl-version pins the perl");
        let e = p("exec = \"make\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:1: exec must be a table ([exec]), not a string: caravan.toml runs no hooks or commands");
        let e = p("[exec]\ncommand = \"make\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: caravan.toml runs no hooks or commands"), "{e}");
        let e = p("[exec]\nkeep-perl5lib = true\nnope = 1\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:3: unknown key `exec.nope`; [exec] takes keep-perl5lib");
        let e = p("[build]\njobs = 4\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:1: unknown key `build`; caravan.toml takes [install], [perl], [exec], [[audit.ignore]], [[index]], [sources]");
        let e = p("[install]\nprefs = [\"x\"]\n").unwrap_err();
        assert!(e.contains("unknown key `install.prefs`: vendor/prefs holds the project's distroprefs, and install.distroprefs names more directories"), "{e}");
        let e = p("[install]\nno-integrity = true\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: caravan.toml can't turn off integrity checks"), "{e}");
        let e = p("\n[install]\nforce = true\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:3: caravan.toml can't make failed tests install"), "{e}");
        let e = p("[audit]\nignore = [\"CVE-1\"]\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: audit.ignore must be a list of [[audit.ignore]] tables"), "{e}");
        let e = p("[audit]\ndisable = true\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: caravan.toml can't turn off the audit"), "{e}");
        let e = p("no-audit = true\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:1: caravan.toml can't turn off the audit"), "{e}");
        let e = p("[install]\npure-perl = true\n[hooks]\npre-install = \"rm -rf /\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:3: caravan.toml runs no hooks or commands"), "{e}");
        let e = p("[install]\nmirror = \"http://x\"\n").unwrap_err();
        assert!(e.contains(":2: unknown key `install.mirror`: [[index]] entries"), "{e}");
        // gone, and what replaces it
        let e = p("[install]\nmirror-only = true\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: install.mirror-only is gone: make the mirror the default index, an [[index]] with default = true, which replaces public CPAN");
        let e = p("install = 3\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:1: install must be a table"), "{e}");
        let e = p("cooldown = \"3d\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:1: unknown key `cooldown`"), "{e}");
        // every error, in line order
        let e = p("[install]\nzzz = 1\naaa = 2\n").unwrap_err();
        assert_eq!(e.lines().map(|l| l.split(": ").next().unwrap()).collect::<Vec<_>>(), ["/p/caravan.toml:2", "/p/caravan.toml:3"]);
    }

    #[test]
    fn audit_ignore() {
        let c = p("[install]\npure-perl = true\n\n[[audit.ignore]]\nid = \"CPANSA-Foo-2024-01\"\nreason = \"patched in our Foo 1.201\"\nuntil = \"2027-06-30\"\n\n[[audit.ignore]]\nreason = \" not used \"\nid = \"CVE-2025-1\"\nuntil = 2028-02-29\n").unwrap();
        assert_eq!(
            c.audit_ignore,
            vec![
                AuditIgnore { id: "CPANSA-Foo-2024-01".into(), reason: "patched in our Foo 1.201".into(), until: Some("2027-06-30".into()), line: 5 },
                AuditIgnore { id: "CVE-2025-1".into(), reason: "not used".into(), until: Some("2028-02-29".into()), line: 11 },
            ]
        );
        assert_eq!(p("[[audit.ignore]]\nid = \"X\"\nreason = \"r\"\n").unwrap().audit_ignore[0].until, None);
        let e = p("[[audit.ignore]]\nid = \"X\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: audit.ignore entry X has no reason: say why the advisory doesn't apply, as reason = \"...\"");
        let e = p("[[audit.ignore]]\nid = \"X\"\nreason = \"  \"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:3: audit.ignore entry X: reason is empty: say why the advisory doesn't apply");
        let e = p("[[audit.ignore]]\nreason = \"r\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: audit.ignore entry has no id"), "{e}");
        let e = p("[[audit.ignore]]\nid = \"X\"\nreason = \"r\"\nexpires = \"2027-01-01\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:4: unknown key `audit.ignore.expires`; [[audit.ignore]] takes id, reason, until");
        for bad in ["\"2027-02-30\"", "\"2027-6-30\"", "\"tomorrow\"", "2027-06-30T00:00:00Z", "20270630"] {
            let e = p(&format!("[[audit.ignore]]\nid = \"X\"\nreason = \"r\"\nuntil = {bad}\n")).unwrap_err();
            assert!(e.starts_with("/p/caravan.toml:4: audit.ignore until must be a date such as 2027-06-30, not "), "{bad}: {e}");
        }
        let e = p("[[audit.ignore]]\nid = \"X\"\nreason = \"r\"\n[[audit.ignore]]\nid = \"X\"\nreason = \"again\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:5: audit.ignore entry X: already acknowledged on line 2");
        let e = p("[[audit.ignore]]\nid = \"\"\nreason = \"r\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: audit.ignore id must be an advisory id"), "{e}");
        let e = p("[audit]\nfoo = 1\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: unknown key `audit.foo`; [audit] takes ignore ([[audit.ignore]] entries)");
        let e = p("audit = 1\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:1: audit must be a table"), "{e}");
    }

    #[test]
    fn indexes_and_sources() {
        let c = p("[[index]]\nname = \"corp\"\nurl = \"https://pan.corp/\"\n\n[[index]]\nname = \"proxy\"\nurl = \"https://cpan.corp/\"\ndefault = true\n\n[[index]]\nname = \"local\"\nurl = \"darkpan\"\nexplicit = true\n\n[sources]\n\"Corp::Util\" = { index = \"local\" }\n").unwrap();
        assert_eq!(
            c.indexes,
            vec![
                IndexEntry { name: "corp".into(), url: "https://pan.corp/".into(), default: false, explicit: false, line: 2 },
                IndexEntry { name: "proxy".into(), url: "https://cpan.corp/".into(), default: true, explicit: false, line: 6 },
                IndexEntry { name: "local".into(), url: "file:///p/darkpan".into(), default: false, explicit: true, line: 11 },
            ]
        );
        assert_eq!(c.sources, vec![SourceEntry { module: "Corp::Util".into(), index: "local".into(), line: 16 }]);
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://a/\"\ndefault = true\n[[index]]\nname = \"a\"\nurl = \"https://b/\"\ndefault = true\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:6: index entry a: a on line 2 is the default index already; one replaces public CPAN\n/p/caravan.toml:6: index entry a: the name is already the index on line 2");
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://alice:s3cret@a/\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:3: index url https://alice:*****@a/: it has a login in it: caravan.toml is shared, so put the login in ~/.netrc"), "{e}");
        assert!(!e.contains("s3cret"));
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://a/?token=x\"\n").unwrap_err();
        assert!(e.contains(":3: index url https://a/?token=*****: it has a query"), "{e}");
        assert!(!e.contains("token=x"), "the query's value isn't shown");
        let e = p("[[index]]\nurl = \"https://a/\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: index entry has no name"), "{e}");
        let e = p("[[index]]\nname = \"a\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: index entry a has no url"), "{e}");
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://a/\"\ndefault = true\nexplicit = true\n").unwrap_err();
        assert!(e.contains("both default and explicit"), "{e}");
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://a/\"\npriority = 1\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:4: unknown key `index.priority`; [[index]] takes name, url, default, explicit");
        let e = p("[[index]]\nname = \"a\"\nurl = \"https://a/\"\n[sources]\n\"Foo\" = { index = \"b\" }\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:5: sources: Foo names the index \"b\", which isn't an [[index]] here (the [[index]] names are a)");
        let e = p("[sources]\nFoo = \"corp\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: sources: Foo must be a table naming its index"), "{e}");
        let e = p("index = \"https://a/\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:1: index must be a list of [[index]] tables"), "{e}");
    }

    #[test]
    fn bad_values() {
        let e = p("[install]\npure-perl = \"yes\"\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:2: install.pure-perl must be true or false, not a string");
        let e = p("[install]\nfeatures = \"pg\"\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: install.features must be a list of names"), "{e}");
        // an exemption is one exact name: a list in one string, or spaces, would match nothing
        let e = p("[install]\ncooldown-exempt = [\n  \"Foo\",\n  \"A,B\",\n]\n").unwrap_err();
        assert_eq!(e, "/p/caravan.toml:4: install.cooldown-exempt entry \"A,B\": give one module or dist name per entry, with no commas or spaces, as in [\"Foo\", \"Bar\"]");
        let e = p("[install]\ncooldown-exempt = [\" Foo \"]\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: install.cooldown-exempt entry \" Foo \": "), "{e}");
        assert!(p("[install]\ncooldown-exempt = [\"\"]\n").is_err());
        assert_eq!(p("[install]\ncooldown-exempt = [\"Plack\", \"Plack-Middleware-Foo\", \"My::Internal\"]\n").unwrap().cooldown_exempt.unwrap().value.len(), 3);
        let e = p("[install]\ncooldown-exempt = [1]\n").unwrap_err();
        assert!(e.contains("install.cooldown-exempt must be a list of names"), "{e}");
        // a bad duration is an error once it's the cooldown in effect (`Settings::check`), not
        // when a higher layer overrides it
        let c = p("[install]\ncooldown = \"8d\"\n").unwrap();
        assert_eq!(c.cooldown_policy().secs, Some((Err("cooldown '8d' can't be more than 7d".into()), "/p/caravan.toml:2".into())));
        let e = p("[install]\ncooldown = 3\n").unwrap_err();
        assert!(e.contains("must be a duration"), "{e}");
        // TOML syntax errors carry the line too
        let e = p("[install]\npure-perl = \n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:2: "), "{e}");
        let e = p("[install]\npure-perl = true\npure-perl = false\n").unwrap_err();
        assert!(e.starts_with("/p/caravan.toml:3: "), "{e}");
    }
}
