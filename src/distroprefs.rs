//! CPAN.pm distroprefs: per-user YAML recipes for building particular distributions
//! (CPAN.pm's "Configuration for individual distributions").
//!
//! Every `*.yml` under a prefs directory (subdirectories too, but not ones named `.*` or
//! `_*`) is read in sorted order, each YAML document a recipe whose `match` block says
//! which builds it's for; the first document that matches applies, as in CPAN.pm. caravan
//! supports `pl`/`make`/`test`/`install` `args` and `env`, `disabled`, `patches`,
//! `depends`, a `test` `commandline` that only echoes (skip the tests), and prints
//! `comment` and `reminder`. Anything else (`expect`, `eexpect`, other `commandline`s,
//! `cpanconfig`, `goto`, `features`) is reported once and ignored.
//!
//! A build made with a recipe is another build: its artifact key covers the recipe's
//! actions and its patches' contents (`build_key`), so it's used only where the recipe
//! applies, and a plain build never stands in for it.

use crate::cpanfile::ModuleOptions;
use crate::perl::Perl;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The phases a recipe has instructions for, as CPAN.pm names them
pub const PHASES: [&str; 4] = ["pl", "make", "test", "install"];

/// One regex match: `key` (or `not_key`), as `qr{...}`
#[derive(Debug)]
struct Pat {
    re: Regex,
    neg: bool,
}

/// A hash match (perlconfig, env): each name's value against a pattern; `not_NAME` negates
#[derive(Debug, Default)]
struct HashPat(Vec<(String, Regex, bool)>);

impl HashPat {
    fn matches(&self, get: &dyn Fn(&str) -> String) -> bool {
        self.0.iter().all(|(k, re, neg)| re.is_match(&get(k)) != *neg)
    }
}

#[derive(Debug, Default)]
struct Matcher {
    distribution: Vec<Pat>,
    module: Vec<Pat>,
    perl: Vec<Pat>,
    perlconfig: Vec<(HashPat, bool)>,
    env: Vec<(HashPat, bool)>,
}

/// One YAML document of a prefs file
#[derive(Debug)]
pub struct Doc {
    /// `FILE.yml[N]`, FILE relative to its prefs directory, N counted from 0 (as CPAN.pm's
    /// prefs_file_doc)
    pub label: String,
    file: PathBuf,
    root: PathBuf,
    data: Value,
    matcher: Matcher,
}

/// What a build is to be matched by
pub struct Target<'a> {
    /// `AUTHOR/Dist-1.0.tar.gz`
    pub distribution: &'a str,
    /// the dist's modules, here its main module (Dist-Name -> Dist::Name)
    pub modules: &'a [String],
    pub perl: &'a Perl,
}

/// A patch a recipe names, found (or not) on disk
#[derive(Clone, Debug)]
pub struct Patch {
    pub name: String,
    pub path: Option<PathBuf>,
    pub sha256: Option<String>,
}

/// A matched recipe, read into what caravan does with it
#[derive(Debug)]
pub struct Applied {
    pub label: String,
    pub disabled: bool,
    /// pl.args, joined as CPAN.pm joins them for the shell
    pub args: BTreeMap<&'static str, String>,
    pub env: BTreeMap<&'static str, Vec<(String, String)>>,
    pub skip_test: bool,
    pub patches: Vec<Patch>,
    /// (phase, module, version): configure_requires, build_requires and requires as
    /// configure, build and runtime
    pub depends: Vec<(&'static str, String, String)>,
    /// comment and reminder
    pub notes: Vec<String>,
    /// the keys caravan doesn't act on
    pub unsupported: Vec<String>,
    /// sha256 of the actions and the patches' contents: the build's identity
    pub fingerprint: String,
}

impl Applied {
    /// Whether caravan builds the dist differently for it (else it only prints notes or
    /// warns about what caravan ignores)
    pub fn changes_build(&self) -> bool {
        self.disabled || !self.args.is_empty() || !self.env.is_empty() || self.skip_test || !self.patches.is_empty() || !self.depends.is_empty()
    }

    pub fn env_for(&self, phase: &str) -> Vec<(String, String)> {
        self.env.get(phase).cloned().unwrap_or_default()
    }

    pub fn args_for(&self, phase: &str) -> Option<&String> {
        self.args.get(phase).filter(|s| !s.is_empty())
    }

    pub fn info_json(&self) -> Value {
        serde_json::json!({"file": self.label, "fingerprint": self.fingerprint})
    }
}

/// a lookup's answer, by perl and dist
type Found = Option<Arc<Applied>>;

pub struct Prefs {
    docs: Vec<Arc<Doc>>,
    /// problems reading the files: reported once, by the first build that looks
    load_warnings: Mutex<Vec<String>>,
    /// the YAML files that don't parse (`check`)
    unreadable: Vec<String>,
    /// perlconfig names some document matches on (perl::Perl has only a few of %Config)
    config_keys: Vec<String>,
    cache: Mutex<HashMap<(PathBuf, String), Found>>,
    config: Mutex<HashMap<PathBuf, Arc<HashMap<String, String>>>>,
    warned: Mutex<HashSet<String>>,
}

/// The prefs directories: `project`'s committed `vendor/prefs` first (so its recipes win),
/// then `more` (the main CLI's `Ctx::distroprefs`: CARAVAN_DISTROPREFS, else caravan.toml's
/// `install.distroprefs`), else the directories CARAVAN_DISTROPREFS lists (a colon list;
/// per-user recipes such as `~/.cpan/prefs` are read only when named there). None of them
/// when `off`: `disable` has distroprefs (or all: cpanm doesn't read them). Only project
/// commands name a project: `caravan lib`, cpanm, cpm, scripts' and tools' environments read
/// CARAVAN_DISTROPREFS alone.
fn dirs(project: Option<&Path>, more: Option<&[PathBuf]>, off: bool) -> Vec<PathBuf> {
    if off {
        return vec![];
    }
    let mut v: Vec<PathBuf> = project.map(|p| p.join("vendor/prefs")).into_iter().collect();
    match more {
        Some(more) => v.extend(more.iter().cloned()),
        None => v.extend(std::env::var_os("CARAVAN_DISTROPREFS").map(|e| split(&e)).unwrap_or_default()),
    }
    v.into_iter().filter(|d| d.is_dir()).collect()
}

/// CARAVAN_DISTROPREFS's directories
pub fn split(list: &std::ffi::OsStr) -> Vec<PathBuf> {
    std::env::split_paths(list).filter(|p| !p.as_os_str().is_empty()).collect()
}

/// The prefs for builds of `project` (None: not a project's), with `dirs`' `more`, under the
/// install's `settings` (its `disable`), loaded on first use
pub fn for_project(project: Option<&Path>, more: Option<&[PathBuf]>, settings: &crate::settings::Settings) -> &'static Prefs {
    type Key = (Option<PathBuf>, Option<Vec<PathBuf>>, bool);
    static P: OnceLock<Mutex<HashMap<Key, &'static Prefs>>> = OnceLock::new();
    let off = settings.disabled("distroprefs");
    let mut m = P.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    m.entry((project.map(Path::to_path_buf), more.map(<[PathBuf]>::to_vec), off)).or_insert_with(|| Box::leak(Box::new(Prefs::load(&dirs(project, more, off)))))
}

fn pref_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if p.is_dir() {
            if !name.starts_with('.') && !name.starts_with('_') {
                pref_files(root, &p, out);
            }
        } else if [".yml", ".dd", ".st"].iter().any(|x| name.ends_with(x)) && p.is_file() {
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().into_owned();
            out.push((rel, p));
        }
    }
}

/// `qr{...}` in Rust's regex: the syntax CPAN prefs use (anchors, classes, `(?i)`, `(?x)`)
/// is the same; `\Z` becomes its equivalent
fn pattern(s: &str) -> Result<Regex, String> {
    Regex::new(&s.replace("\\Z", "(?:\\n?\\z)")).map_err(|e| format!("bad pattern qr{{{s}}}: {}", e.to_string().lines().last().unwrap_or("")))
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

fn hash_pat(v: &Value) -> Result<HashPat, String> {
    let Some(m) = v.as_object() else { return Err("expected a hash".into()) };
    let mut out = HashPat::default();
    for (k, v) in m {
        let (name, neg) = match k.strip_prefix("not_") {
            Some(n) => (n.to_string(), true),
            None => (k.clone(), false),
        };
        out.0.push((name, pattern(&scalar(v).unwrap_or_default())?, neg));
    }
    Ok(out)
}

fn matcher(m: &serde_json::Map<String, Value>) -> Result<Matcher, String> {
    let mut out = Matcher::default();
    let mut any = false;
    for (k, v) in m {
        let (name, neg) = match k.strip_prefix("not_") {
            Some(n) => (n, true),
            None => (k.as_str(), false),
        };
        match name {
            "distribution" | "module" | "perl" => {
                let p = Pat { re: pattern(&scalar(v).unwrap_or_default())?, neg };
                match name {
                    "distribution" => out.distribution.push(p),
                    "module" => out.module.push(p),
                    _ => out.perl.push(p),
                }
            }
            "perlconfig" => out.perlconfig.push((hash_pat(v)?, neg)),
            "env" => out.env.push((hash_pat(v)?, neg)),
            _ => continue,
        }
        any = true;
    }
    if !any {
        return Err("its match has none of distribution, module, perl, perlconfig, env".into());
    }
    Ok(out)
}

impl Prefs {
    /// Each document read into what caravan does with it, whatever it matches
    #[cfg(fuzzing)]
    pub(crate) fn apply_all(&self) -> Vec<Applied> {
        self.docs.iter().map(|d| applied(d)).collect()
    }

    pub fn load(dirs: &[PathBuf]) -> Prefs {
        let mut docs = vec![];
        let mut warnings = vec![];
        let mut unreadable = vec![];
        let mut keys = HashSet::new();
        for root in dirs {
            let mut files = vec![];
            pref_files(root, root, &mut files);
            files.sort();
            for (rel, path) in files {
                // CPAN.pm also reads Data::Dumper (.dd, run as Perl code) and Storable (.st)
                if !rel.ends_with(".yml") {
                    warnings.push(format!("caravan reads only YAML distroprefs; skipping {}", path.display()));
                    continue;
                }
                let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| crate::meta::yaml_documents(&t).map_err(|e| e.to_string()));
                let values = match parsed {
                    Ok(v) => v,
                    Err(e) => {
                        warnings.push(format!("Error reading distroprefs file {}, skipping: {e}", path.display()));
                        unreadable.push(format!("distroprefs file {} can't be read: {e}", path.display()));
                        continue;
                    }
                };
                for (i, data) in values.into_iter().enumerate() {
                    let label = format!("{rel}[{i}]");
                    // a document without a match never applies (as in CPAN.pm)
                    let Some(m) = data.get("match").and_then(Value::as_object) else { continue };
                    let matcher = match matcher(m) {
                        Ok(x) => x,
                        Err(e) => {
                            warnings.push(format!("distroprefs {label} ({}) is skipped: {e}", path.display()));
                            continue;
                        }
                    };
                    for (h, _) in &matcher.perlconfig {
                        keys.extend(h.0.iter().map(|(k, _, _)| k.clone()));
                    }
                    docs.push(Arc::new(Doc { label, file: path.clone(), root: root.clone(), data, matcher }));
                }
            }
        }
        let mut config_keys: Vec<String> = keys.into_iter().collect();
        config_keys.sort();
        Prefs { docs, load_warnings: Mutex::new(warnings), unreadable, config_keys, cache: Default::default(), config: Default::default(), warned: Default::default() }
    }

    /// Err when a file doesn't parse: a project command stops there rather than build
    /// without the recipes in it (CPAN.pm, and caravan's other commands, warn and skip it)
    pub fn check(&self) -> Result<(), String> {
        match self.unreadable.as_slice() {
            [] => Ok(()),
            errs => Err(format!("{}\nFix it, or move it out of the prefs directory.", errs.join("\n"))),
        }
    }

    /// Reading the files went wrong: what to say, the first time it's asked
    pub fn take_load_warnings(&self) -> Vec<String> {
        std::mem::take(&mut *self.load_warnings.lock().unwrap())
    }

    /// true the first time `msg` is passed: what's said once per run
    pub fn once(&self, msg: &str) -> bool {
        self.warned.lock().unwrap().insert(msg.to_string())
    }

    /// %Config of `perl` for the names documents match on
    fn perl_config(&self, perl: &Perl) -> Arc<HashMap<String, String>> {
        let mut cache = self.config.lock().unwrap();
        if let Some(c) = cache.get(&perl.path) {
            return c.clone();
        }
        let mut c: HashMap<String, String> = perl.config.clone();
        let missing: Vec<&String> = self.config_keys.iter().filter(|k| !c.contains_key(*k)).collect();
        if !missing.is_empty() {
            let script = r#"use Config; print "$_=", (defined $Config{$_} ? $Config{$_} : ''), "\0" for @ARGV"#;
            if let Ok(out) = std::process::Command::new(&perl.path).arg("-e").arg(script).args(&missing).stderr(std::process::Stdio::null()).output() {
                for f in String::from_utf8_lossy(&out.stdout).split('\0') {
                    if let Some((k, v)) = f.split_once('=') {
                        c.insert(k.to_string(), v.to_string());
                    }
                }
            }
        }
        let c = Arc::new(c);
        cache.insert(perl.path.clone(), c.clone());
        c
    }

    fn doc_matches(&self, d: &Doc, t: &Target) -> bool {
        let m = &d.matcher;
        let scalar_ok = |pats: &[Pat], s: &str| pats.iter().all(|p| p.re.is_match(s) != p.neg);
        if !m.env.iter().all(|(h, neg)| h.matches(&|k| std::env::var(k).unwrap_or_default()) != *neg) {
            return false;
        }
        if !scalar_ok(&m.distribution, t.distribution) {
            return false;
        }
        if !scalar_ok(&m.perl, &t.perl.path.to_string_lossy()) {
            return false;
        }
        if !m.perlconfig.is_empty() {
            let c = self.perl_config(t.perl);
            if !m.perlconfig.iter().all(|(h, neg)| h.matches(&|k| c.get(k).cloned().unwrap_or_default()) != *neg) {
                return false;
            }
        }
        m.module.iter().all(|p| t.modules.iter().any(|x| p.re.is_match(x)) != p.neg)
    }

    /// The first document that matches, read into what to do
    pub fn find(&self, t: &Target) -> Option<Arc<Applied>> {
        if self.docs.is_empty() {
            return None;
        }
        let key = (t.perl.path.clone(), format!("{}\0{}", t.distribution, t.modules.join(",")));
        if let Some(a) = self.cache.lock().unwrap().get(&key) {
            return a.clone();
        }
        let found = self.docs.iter().find(|d| self.doc_matches(d, t)).map(|d| Arc::new(applied(d)));
        self.cache.lock().unwrap().insert(key, found.clone());
        found
    }

    /// The prefs for a CPAN release, by its PAUSE path: none for one that isn't on CPAN
    pub fn for_pathname(&self, pathname: Option<&str>, perl: &Perl) -> Option<Arc<Applied>> {
        let p = pathname.filter(|p| !p.is_empty())?;
        if self.docs.is_empty() {
            return None;
        }
        let info = crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(p));
        if info.cpanid.is_empty() {
            return None;
        }
        let distribution = format!("{}/{}", info.cpanid, info.filename);
        let modules: Vec<String> = if info.dist.is_empty() { vec![] } else { vec![crate::module_name::from_dist(&info.dist)] };
        self.find(&Target { distribution: &distribution, modules: &modules, perl })
    }
}

/// Is `v` true as Perl reads it
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !(s.is_empty() || s == "0"),
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

/// A commandline that does nothing but say so (`echo skip`, `true`, `:`, `exit 0`)
fn is_noop_commandline(c: &str) -> bool {
    let c = c.trim();
    let first = c.split_whitespace().next().unwrap_or("");
    matches!(first, "echo" | "true" | ":") || c == "exit 0" || c.is_empty()
}

fn patch_candidates(d: &Doc, name: &str) -> Vec<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return vec![p.to_path_buf()];
    }
    let mut dirs = vec![];
    if let Some(dir) = d.file.parent() {
        dirs.push(dir.to_path_buf());
    }
    dirs.push(d.root.clone());
    if let Some(parent) = d.root.parent() {
        dirs.push(parent.join("patches"));
    }
    let mut seen = HashSet::new();
    dirs.into_iter().filter(|x| seen.insert(x.clone())).map(|x| x.join(name)).collect()
}

fn applied(d: &Doc) -> Applied {
    let data = d.data.as_object().cloned().unwrap_or_default();
    let mut a = Applied {
        label: d.label.clone(),
        disabled: truthy(data.get("disabled")),
        args: BTreeMap::new(),
        env: BTreeMap::new(),
        skip_test: false,
        patches: vec![],
        depends: vec![],
        notes: vec![],
        unsupported: vec![],
        fingerprint: String::new(),
    };
    for (k, v) in &data {
        match k.as_str() {
            "match" | "disabled" => {}
            "comment" | "reminder" => a.notes.extend(scalar(v).filter(|s| !s.trim().is_empty())),
            "pl" | "make" | "test" | "install" => {
                let phase = PHASES.iter().copied().find(|p| p == k).unwrap();
                let Some(m) = v.as_object() else { continue };
                for (pk, pv) in m {
                    match pk.as_str() {
                        "args" => {
                            let args: Vec<String> = match pv {
                                Value::Array(xs) => xs.iter().filter_map(scalar).collect(),
                                other => scalar(other).into_iter().collect(),
                            };
                            if !args.is_empty() {
                                // CPAN.pm's safe_quote: an argument with whitespace and no
                                // quote of its own stays one word for the shell
                                let quote = |s: &String| if s.contains(char::is_whitespace) && !s.contains(['\'', '"']) { format!("'{s}'") } else { s.clone() };
                                a.args.insert(phase, args.iter().map(quote).collect::<Vec<_>>().join(" "));
                            }
                        }
                        "env" => {
                            if let Some(e) = pv.as_object() {
                                a.env.insert(phase, e.iter().map(|(k, v)| (k.clone(), scalar(v).unwrap_or_default())).collect());
                            }
                        }
                        "commandline" if phase == "test" && scalar(pv).is_some_and(|c| is_noop_commandline(&c)) => a.skip_test = true,
                        "expect" | "eexpect" if pv.as_array().is_some_and(|x| x.is_empty()) || pv.as_object().is_some_and(|x| x.is_empty()) => {}
                        other => a.unsupported.push(format!("{k}.{other}")),
                    }
                }
            }
            "patches" => {
                for name in v.as_array().map(|xs| xs.iter().filter_map(scalar).collect::<Vec<_>>()).unwrap_or_default() {
                    let path = patch_candidates(d, &name).into_iter().find(|p| p.is_file());
                    let sha256 = path.as_ref().and_then(|p| crate::perls::sha256_file(p).ok());
                    a.patches.push(Patch { name, path, sha256 });
                }
            }
            "depends" => {
                let Some(m) = v.as_object() else { continue };
                for (rel, phase) in [("configure_requires", "configure"), ("build_requires", "build"), ("requires", "runtime")] {
                    if let Some(mods) = m.get(rel).and_then(Value::as_object) {
                        for (module, ver) in mods {
                            a.depends.push((phase, module.clone(), scalar(ver).unwrap_or_else(|| "0".into())));
                        }
                    }
                }
                for other in m.keys().filter(|k| !["configure_requires", "build_requires", "requires"].contains(&k.as_str())) {
                    a.unsupported.push(format!("depends.{other}"));
                }
            }
            other => a.unsupported.push(other.to_string()),
        }
    }
    // the build's identity: what caravan does with the document (not its match, its notes or
    // what caravan ignores), and what each patch says. A document caravan does nothing with
    // leaves the build as it is.
    if a.changes_build() {
        let patches: Vec<Value> = a.patches.iter().map(|p| p.sha256.clone().map(Value::from).unwrap_or_else(|| format!("missing:{}", p.name).into())).collect();
        let json = serde_json::json!({"disabled": a.disabled, "args": a.args, "env": a.env, "skip_test": a.skip_test, "patches": patches, "depends": a.depends}).to_string();
        a.fingerprint = sha_hex(json.as_bytes(), 32);
    }
    a
}

fn sha_hex(b: &[u8], n: usize) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().take(n).map(|x| format!("{x:02x}")).collect()
}

/// The artifact key of a build: the cpanfile's build options' key, or with a recipe, one
/// that covers both. None for a plain build.
pub fn build_key(cf: Option<&ModuleOptions>, pref: Option<&Applied>) -> Option<String> {
    let Some(p) = pref.filter(|p| p.changes_build()) else { return cf.and_then(ModuleOptions::build_key) };
    let (configure_args, env) = match cf {
        Some(o) => (o.configure_args.clone(), o.env.clone()),
        None => (None, BTreeMap::new()),
    };
    let json = serde_json::json!({"configure_args": configure_args, "env": env, "distroprefs": p.fingerprint}).to_string();
    Some(sha_hex(json.as_bytes(), 5))
}

/// The bytes of a patch file, gunzipped or bunzipped by its name
fn read_patch(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let raw = std::fs::read(path)?;
    let name = path.to_string_lossy();
    let mut out = vec![];
    if name.ends_with(".gz") {
        flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out)?;
    } else if name.ends_with(".bz2") {
        bzip2_rs::DecoderReader::new(&raw[..]).read_to_end(&mut out)?;
    } else {
        out = raw;
    }
    Ok(out)
}

/// `-p0` when every file the patch names exists as written (from `dir`), else `-p1`
/// (CPAN::Distribution::_patch_p_parameter). The names are on a unified diff's `+++`
/// lines and a context diff's `***` lines; a context hunk's own `*** 1,3 ****` header
/// names no file.
pub fn strip_level(patch: &[u8], dir: &Path) -> &'static str {
    let text = String::from_utf8_lossy(patch);
    let (mut files, mut p0) = (0, 0);
    for l in text.lines() {
        let rest = if let Some(r) = l.strip_prefix("+++") {
            r
        } else if let Some(r) = l.strip_prefix("***") {
            if is_context_hunk_header(r) {
                continue;
            }
            r
        } else {
            continue;
        };
        if !rest.starts_with([' ', '\t']) {
            continue;
        }
        let Some(f) = rest.split_whitespace().next() else { continue };
        files += 1;
        if dir.join(f).is_file() {
            p0 += 1;
        }
    }
    if files > 0 && files == p0 { "-p0" } else { "-p1" }
}

/// After the leading `***`: ` 1,3 ****` or ` 5 ****`
fn is_context_hunk_header(rest: &str) -> bool {
    let Some(range) = rest.strip_prefix(' ').and_then(|r| r.trim_end().strip_suffix("****")).map(str::trim_end) else { return false };
    let mut parts = range.splitn(2, ',');
    parts.all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// How long one `patch` may run before it's killed and the build fails
const PATCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Apply the recipe's patches in `dir`, in order, with `patch -N -t [--fuzz=3] -pN` as
/// CPAN.pm does (and GNU patch's `--binary` on Windows, where it would otherwise read the
/// patch as text and refuse one whose lines end in LF), except that it never asks: `-t` (GNU and BSD alike) answers patch's
/// questions (a file it can't find, a patch that looks reversed) with "skip", stdin is
/// /dev/null, and a patch that runs past [`PATCH_TIMEOUT`] is killed. `log` gets each
/// command and its output. Err says which patch failed and why.
pub fn apply_patches(a: &Applied, dir: &Path, log: &dyn Fn(&str)) -> Result<(), String> {
    use std::io::Read;
    if a.patches.is_empty() {
        return Ok(());
    }
    let Some(bin) = crate::perl::which("patch") else {
        return Err("no `patch` program in PATH".into());
    };
    static GNU: OnceLock<bool> = OnceLock::new();
    let gnu = *GNU.get_or_init(|| {
        std::process::Command::new(&bin).arg("--version").stdin(std::process::Stdio::null()).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with("patch ") && l[6..].starts_with(|c: char| c.is_ascii_digit())))
    });
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    for p in &a.patches {
        let Some(path) = &p.path else {
            return Err(format!("Could not find patch '{}'", p.name));
        };
        let body = read_patch(path).map_err(|e| format!("reading patch {}: {e}", path.display()))?;
        // the patch (gunzipped, maybe) goes in a file, so stdin can be /dev/null
        let input = std::env::temp_dir().join(format!("caravan-patch-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&input, &body).map_err(|e| format!("writing {}: {e}", input.display()))?;
        struct Remove<'a>(&'a Path);
        impl Drop for Remove<'_> {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0);
            }
        }
        let _remove = Remove(&input);
        let mut args = vec!["-N".to_string(), "-t".to_string()];
        if gnu {
            args.push("--fuzz=3".into());
            // a patch and the file it changes are bytes, their line ends as they are
            if crate::platform::TEXT_MODE_FILES {
                args.push("--binary".into());
            }
        }
        args.push(strip_level(&body, dir).into());
        log(&format!("Applying patch {}\n  {} {}\n", path.display(), bin.display(), args.join(" ")));
        let mut child = std::process::Command::new(&bin)
            .args(&args)
            .arg("-i")
            .arg(&input)
            .current_dir(dir)
            .env("PATCH_GET", "0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("running {}: {e}", bin.display()))?;
        let drain = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = vec![];
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut s);
                }
                s
            })
        };
        let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
        let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
        let deadline = std::time::Instant::now() + PATCH_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Err(e) => return Err(format!("running {}: {e}", bin.display())),
            }
        };
        log(&String::from_utf8_lossy(&out.join().unwrap_or_default()));
        log(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
        match status {
            None => return Err(format!("Could not apply patch '{}': {} was still running after {} seconds and was stopped", path.display(), bin.display(), PATCH_TIMEOUT.as_secs())),
            Some(st) if !st.success() => return Err(format!("Could not apply patch '{}'", path.display())),
            Some(_) => {}
        }
    }
    Ok(())
}

/// Add a recipe's `depends` to the MYMETA a configure wrote (MYMETA.json, from
/// MYMETA.yml if that's all there is), so every later reader of the build's requirements
/// (its dependencies, the artifact, the snapshot) sees them. A version in the recipe
/// replaces the dist's own for that module. Configure-phase ones were installed before
/// the configure already, but they go in too: the snapshot records them from here.
pub fn add_depends(a: &Applied, dir: &Path) -> std::io::Result<bool> {
    if a.depends.is_empty() {
        return Ok(false);
    }
    let json = dir.join("MYMETA.json");
    let mut v: Value = if json.is_file() {
        serde_json::from_str(&std::fs::read_to_string(&json)?).map_err(std::io::Error::other)?
    } else if dir.join("MYMETA.yml").is_file() {
        crate::meta::yaml_to_json(&std::fs::read_to_string(dir.join("MYMETA.yml"))?).map_err(std::io::Error::other)?
    } else {
        return Ok(false);
    };
    let v2 = v.get("meta-spec").and_then(|m| m.get("version")).and_then(scalar).is_some_and(|s| s.parse::<f64>().is_ok_and(|n| n >= 2.0));
    let Some(obj) = v.as_object_mut() else { return Ok(false) };
    for (phase, module, ver) in &a.depends {
        let slot = if v2 {
            obj.entry("prereqs").or_insert_with(|| serde_json::json!({})).as_object_mut().and_then(|p| p.entry(*phase).or_insert_with(|| serde_json::json!({})).as_object_mut()).and_then(|p| p.entry("requires").or_insert_with(|| serde_json::json!({})).as_object_mut())
        } else {
            let key = match *phase {
                "configure" => "configure_requires",
                "build" => "build_requires",
                _ => "requires",
            };
            obj.entry(key).or_insert_with(|| serde_json::json!({})).as_object_mut()
        };
        if let Some(m) = slot {
            m.insert(module.clone(), ver.clone().into());
        }
    }
    std::fs::write(&json, v.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn perl() -> Perl {
        let mut config = HashMap::new();
        config.insert("archname".to_string(), "darwin-2level".to_string());
        config.insert("cc".to_string(), "clang".to_string());
        Perl { path: PathBuf::from("/opt/perl/bin/perl"), version: "5.040000".into(), archname: "darwin-2level".into(), config, inc: vec![] }
    }

    fn prefs_with(files: &[(&str, &str)]) -> (tempdir::Dir, Prefs) {
        let d = tempdir::Dir::new();
        for (name, body) in files {
            let p = d.0.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let prefs = Prefs::load(std::slice::from_ref(&d.0));
        (d, prefs)
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Dir {
                static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let p = std::env::temp_dir().join(format!("caravan-prefs-test-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Dir(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn label(p: &Prefs, path: &str) -> Option<String> {
        p.for_pathname(Some(path), &perl()).map(|a| a.label.clone())
    }

    #[test]
    fn matches_distribution_module_and_negations() {
        let (_d, p) = prefs_with(&[(
            "a.yml",
            "---\nmatch:\n  distribution: '^KSTEPHENS/Data-Match-0.06.tar.gz'\n  module: 'Data::Match'\npl:\n  args: [X=1]\n---\nmatch:\n  distribution: '^ANDK/'\n  not_distribution: '\\.zip$'\n",
        )]);
        assert_eq!(label(&p, "K/KS/KSTEPHENS/Data-Match-0.06.tar.gz").as_deref(), Some("a.yml[0]"));
        assert_eq!(label(&p, "KSTEPHENS/Data-Match-0.05.tar.gz"), None);
        assert_eq!(label(&p, "A/AN/ANDK/CPAN-2.0.tar.gz").as_deref(), Some("a.yml[1]"));
        assert_eq!(label(&p, "A/AN/ANDK/CPAN-2.0.zip"), None);
        // module is the dist's main module
        let (_d, p) = prefs_with(&[("m.yml", "---\nmatch:\n  module: '^Foo::Bar$'\n---\nmatch:\n  not_module: 'Foo'\n")]);
        assert_eq!(label(&p, "X/XY/XYZ/Foo-Bar-1.tar.gz").as_deref(), Some("m.yml[0]"));
        assert_eq!(label(&p, "X/XY/XYZ/Foo-Baz-1.tar.gz"), None);
        assert_eq!(label(&p, "X/XY/XYZ/Quux-1.tar.gz").as_deref(), Some("m.yml[1]"));
        // not on CPAN: no prefs
        assert!(p.for_pathname(None, &perl()).is_none());
    }

    #[test]
    fn perl_perlconfig_and_env() {
        let (_d, p) = prefs_with(&[(
            "p.yml",
            "---\nmatch:\n  distribution: 'One-'\n  perlconfig:\n    archname: 'linux'\n---\nmatch:\n  distribution: 'One-'\n  perlconfig:\n    archname: darwin\n    not_cc: gcc\n  perl: '^/opt/'\n---\nmatch:\n  distribution: 'Two-'\n  env:\n    CARAVAN_PREFS_TEST_UNSET: '.'\n---\nmatch:\n  distribution: 'Two-'\n  env:\n    not_CARAVAN_PREFS_TEST_UNSET: '.'\n---\nmatch:\n  distribution: 'Three-'\n  not_perlconfig:\n    cc: clang\n",
        )]);
        assert_eq!(label(&p, "A/AB/ABC/One-1.tar.gz").as_deref(), Some("p.yml[1]"));
        assert_eq!(label(&p, "A/AB/ABC/Two-1.tar.gz").as_deref(), Some("p.yml[3]"));
        assert_eq!(label(&p, "A/AB/ABC/Three-1.tar.gz"), None);
    }

    #[test]
    fn first_match_wins_across_sorted_files() {
        let (_d, p) = prefs_with(&[
            ("b.yml", "---\nmatch:\n  distribution: 'Foo-'\npl:\n  args: [B]\n"),
            ("a.yml", "---\ncomment: no match block\n---\nmatch:\n  distribution: 'Foo-'\npl:\n  args: [A, A2]\n"),
            ("_hidden/c.yml", "---\nmatch:\n  distribution: 'Foo-'\n"),
            ("bad.yml", "---\nmatch: [unclosed\n"),
            ("re.yml", "---\nmatch:\n  distribution: '(?<=x)Foo'\n"),
        ]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        assert_eq!(a.label, "a.yml[1]");
        assert_eq!(a.args_for("pl").map(String::as_str), Some("A A2"));
        let w = p.take_load_warnings();
        assert!(w.iter().any(|w| w.contains("bad.yml")), "{w:?}");
        let e = p.check().unwrap_err();
        assert!(e.starts_with("distroprefs file ") && e.contains("bad.yml can't be read: YAML: ") && !e.contains("re.yml"), "{e}");
        assert!(w.iter().any(|w| w.contains("re.yml[0]")), "{w:?}");
    }

    /// an arg with whitespace and no quote of its own is quoted for the shell, as CPAN.pm's
    /// safe_quote does, so it stays one argument; one that's quoted already is left alone
    #[test]
    fn args_with_whitespace_are_quoted() {
        let (_d, p) = prefs_with(&[("x.yml", "---\nmatch:\n  distribution: 'Foo-'\npl:\n  args:\n    - 'OPTIMIZE=-O2 -g'\n    - \"LIBS='-L/x -ly'\"\n    - PLAIN=1\n")]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        assert_eq!(a.args_for("pl").map(String::as_str), Some("'OPTIMIZE=-O2 -g' LIBS='-L/x -ly' PLAIN=1"));
    }

    #[test]
    fn reads_actions() {
        let (_d, p) = prefs_with(&[(
            "x.yml",
            "---\ncomment: needs a lib\nmatch:\n  distribution: 'Foo-'\ndisabled: 0\npl:\n  args: ['--with=x']\n  env:\n    A: '1'\n  expect: []\nmake:\n  args: [all]\ntest:\n  commandline: 'echo SKIPPING tests'\ninstall:\n  expect: ['really?', \"y\\n\"]\ndepends:\n  configure_requires:\n    LWP: 5.8\n  requires:\n    Spiffy: 0.30\ncpanconfig:\n  make: gmake\n---\nmatch:\n  distribution: 'Bar-'\ndisabled: 1\n",
        )]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        assert!(!a.disabled && a.skip_test);
        assert_eq!(a.env_for("pl"), vec![("A".to_string(), "1".to_string())]);
        assert_eq!(a.args_for("make").map(String::as_str), Some("all"));
        assert_eq!(a.depends, vec![("configure", "LWP".to_string(), "5.8".to_string()), ("runtime", "Spiffy".to_string(), "0.30".to_string())]);
        assert_eq!(a.notes, ["needs a lib"]);
        assert_eq!(a.unsupported, ["cpanconfig", "install.expect"]);
        assert!(p.for_pathname(Some("A/AB/ABC/Bar-1.tar.gz"), &perl()).unwrap().disabled);
    }

    #[test]
    fn build_keys() {
        let (_d, p) = prefs_with(&[("x.yml", "---\nmatch:\n  distribution: 'Foo-'\ncomment: one\npl:\n  args: [A]\n---\nmatch:\n  distribution: 'Bar-'\ncomment: two\npl:\n  args: [A]\n---\nmatch:\n  distribution: 'Baz-'\npl:\n  args: [B]\n---\nmatch:\n  distribution: 'Qux-'\npl:\n  expect: [question, answer]\n")]);
        let get = |d: &str| p.for_pathname(Some(&format!("A/AB/ABC/{d}-1.tar.gz")), &perl()).unwrap();
        // the same actions are the same build, whatever the match or comment
        assert_eq!(build_key(None, Some(&get("Foo"))), build_key(None, Some(&get("Bar"))));
        assert_ne!(build_key(None, Some(&get("Foo"))), build_key(None, Some(&get("Baz"))));
        assert_eq!(build_key(None, None), None);
        // only what caravan ignores: the plain build
        assert!(!get("Qux").changes_build());
        assert_eq!(build_key(None, Some(&get("Qux"))), None);
        let o = ModuleOptions { configure_args: Some("X".into()), ..Default::default() };
        assert_eq!(build_key(Some(&o), None), o.build_key());
        assert_ne!(build_key(Some(&o), Some(&get("Foo"))), build_key(None, Some(&get("Foo"))));
    }

    #[test]
    fn patches_p0_p1_and_gz() {
        let (d, _) = prefs_with(&[]);
        let src = d.0.join("Foo-1");
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::write(src.join("lib/Foo.pm"), "package Foo;\nour $X = 1;\n1;\n").unwrap();
        std::fs::write(src.join("README"), "old\n").unwrap();
        let p0 = "--- lib/Foo.pm.orig\n+++ lib/Foo.pm\n@@ -1,3 +1,3 @@\n package Foo;\n-our $X = 1;\n+our $X = 2;\n 1;\n";
        let p1 = "--- Foo-1.orig/README\n+++ Foo-1/README\n@@ -1 +1 @@\n-old\n+new\n";
        assert_eq!(strip_level(p0.as_bytes(), &src), "-p0");
        assert_eq!(strip_level(p1.as_bytes(), &src), "-p1");
        let prefs = d.0.join("prefs");
        std::fs::create_dir_all(d.0.join("patches")).unwrap();
        std::fs::create_dir_all(&prefs).unwrap();
        std::fs::write(d.0.join("patches/p0.patch"), p0).unwrap();
        {
            use std::io::Write;
            let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(prefs.join("p1.patch.gz")).unwrap(), flate2::Compression::default());
            gz.write_all(p1.as_bytes()).unwrap();
            gz.finish().unwrap();
        }
        std::fs::write(prefs.join("f.yml"), "---\nmatch:\n  distribution: 'Foo-'\npatches: [p0.patch, p1.patch.gz]\n---\nmatch:\n  distribution: 'Bar-'\npatches: [nope.patch]\n").unwrap();
        let p = Prefs::load(&[prefs]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        assert!(a.patches.iter().all(|x| x.sha256.is_some()), "{:?}", a.patches);
        let log = Mutex::new(String::new());
        let r = apply_patches(&a, &src, &|s| log.lock().unwrap().push_str(s));
        assert_eq!(r, Ok(()), "{}", log.lock().unwrap());
        assert!(std::fs::read_to_string(src.join("lib/Foo.pm")).unwrap().contains("$X = 2"));
        assert_eq!(std::fs::read_to_string(src.join("README")).unwrap(), "new\n");
        // applied already: patch -N refuses, and that's a failure
        assert!(apply_patches(&a, &src, &|_| {}).is_err());
        let b = p.for_pathname(Some("A/AB/ABC/Bar-1.tar.gz"), &perl()).unwrap();
        assert_eq!(apply_patches(&b, &src, &|_| {}).unwrap_err(), "Could not find patch 'nope.patch'");
    }

    #[test]
    fn strip_levels_unified_and_context() {
        let (d, _) = prefs_with(&[]);
        let src = d.0.join("Foo-1");
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::write(src.join("lib/Foo.pm"), "package Foo;\nour $X = 1;\n1;\n").unwrap();
        let unified_p0 = "--- lib/Foo.pm.orig\t2026-01-01\n+++ lib/Foo.pm\t2026-01-02\n@@ -1,3 +1,3 @@\n package Foo;\n-our $X = 1;\n+our $X = 2;\n 1;\n";
        let unified_p1 = "--- a/lib/Foo.pm\n+++ b/lib/Foo.pm\n@@ -1,3 +1,3 @@\n package Foo;\n-our $X = 1;\n+our $X = 2;\n 1;\n";
        let context = |old: &str, new: &str| format!("*** {old}\t2026-01-01 00:00:00\n--- {new}\t2026-01-01 00:00:01\n***************\n*** 1,3 ****\n  package Foo;\n! our $X = 1;\n  1;\n--- 1,3 ----\n  package Foo;\n! our $X = 2;\n  1;\n***************\n*** 7 ****\n--- 7 ----\n");
        assert_eq!(strip_level(unified_p0.as_bytes(), &src), "-p0");
        assert_eq!(strip_level(unified_p1.as_bytes(), &src), "-p1");
        assert_eq!(strip_level(context("lib/Foo.pm", "lib/Foo.pm").as_bytes(), &src), "-p0");
        assert_eq!(strip_level(context("Foo-1.orig/lib/Foo.pm", "Foo-1/lib/Foo.pm").as_bytes(), &src), "-p1");
        // a patch that names no file
        assert_eq!(strip_level(b"*** 1,3 ****\n", &src), "-p1");
        assert!(is_context_hunk_header(" 1,3 ****") && is_context_hunk_header(" 12 ****"));
        assert!(!is_context_hunk_header(" lib/Foo.pm\t2026") && !is_context_hunk_header(" 1,3") && !is_context_hunk_header(" ,3 ****"));
    }

    #[test]
    fn patches_never_wait_for_an_answer() {
        let (d, _) = prefs_with(&[]);
        let src = d.0.join("Foo-1");
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::write(src.join("lib/Foo.pm"), "package Foo;\nour $X = 1;\n1;\n").unwrap();
        let prefs = d.0.join("prefs");
        std::fs::create_dir_all(&prefs).unwrap();
        // a context diff at -p0, and one for a file the dist doesn't have (patch would ask
        // "File to patch:")
        std::fs::write(prefs.join("ctx.patch"), "*** lib/Foo.pm\t2026-01-01 00:00:00\n--- lib/Foo.pm\t2026-01-01 00:00:01\n***************\n*** 1,3 ****\n  package Foo;\n! our $X = 1;\n  1;\n--- 1,3 ----\n  package Foo;\n! our $X = 2;\n  1;\n").unwrap();
        std::fs::write(prefs.join("gone.patch"), "--- lib/Gone.pm\n+++ lib/Gone.pm\n@@ -1 +1 @@\n-a\n+b\n").unwrap();
        std::fs::write(prefs.join("f.yml"), "---\nmatch:\n  distribution: 'Foo-'\npatches: [ctx.patch]\n---\nmatch:\n  distribution: 'Bar-'\npatches: [gone.patch]\n").unwrap();
        let p = Prefs::load(&[prefs]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        let log = Mutex::new(String::new());
        let r = apply_patches(&a, &src, &|s| log.lock().unwrap().push_str(s));
        assert_eq!(r, Ok(()), "{}", log.lock().unwrap());
        assert!(std::fs::read_to_string(src.join("lib/Foo.pm")).unwrap().contains("$X = 2"));
        let b = p.for_pathname(Some("A/AB/ABC/Bar-1.tar.gz"), &perl()).unwrap();
        let t = std::time::Instant::now();
        assert!(apply_patches(&b, &src, &|_| {}).unwrap_err().starts_with("Could not apply patch"));
        assert!(t.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn configure_only_depends_go_into_mymeta() {
        let (d, p) = prefs_with(&[("x.yml", "---\nmatch:\n  distribution: 'Foo-'\ndepends:\n  configure_requires:\n    Module::Build: 0.4\n---\nmatch:\n  distribution: 'Bar-'\npl:\n  args: [X]\n")]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        std::fs::write(d.0.join("MYMETA.json"), r#"{"name":"Foo","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Carp":"0"}}}}"#).unwrap();
        assert!(add_depends(&a, &d.0).unwrap());
        let m = crate::meta::Meta::load(&d.0.join("MYMETA.json")).unwrap();
        assert_eq!(m.prereqs.get("configure", "requires").unwrap().get("Module::Build").map(String::as_str), Some("0.4"));
        // no depends: MYMETA as the configure wrote it
        let b = p.for_pathname(Some("A/AB/ABC/Bar-1.tar.gz"), &perl()).unwrap();
        assert!(!add_depends(&b, &d.0).unwrap());
    }

    #[test]
    fn depends_go_into_mymeta() {
        let (d, p) = prefs_with(&[("x.yml", "---\nmatch:\n  distribution: 'Foo-'\ndepends:\n  build_requires:\n    Test::More: 0.98\n  requires:\n    Spiffy: 0.30\n")]);
        let a = p.for_pathname(Some("A/AB/ABC/Foo-1.tar.gz"), &perl()).unwrap();
        std::fs::write(d.0.join("MYMETA.json"), r#"{"name":"Foo","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Carp":"0"}}}}"#).unwrap();
        assert!(add_depends(&a, &d.0).unwrap());
        let m = crate::meta::Meta::load(&d.0.join("MYMETA.json")).unwrap();
        let r = m.prereqs.get("runtime", "requires").unwrap();
        assert_eq!(r.get("Spiffy").map(String::as_str), Some("0.30"));
        assert!(r.contains_key("Carp"));
        assert_eq!(m.prereqs.get("build", "requires").unwrap().get("Test::More").map(String::as_str), Some("0.98"));
        // a v1 MYMETA.yml
        std::fs::remove_file(d.0.join("MYMETA.json")).unwrap();
        std::fs::write(d.0.join("MYMETA.yml"), "---\nname: Foo\nversion: 1\nrequires:\n  Carp: 0\n").unwrap();
        assert!(add_depends(&a, &d.0).unwrap());
        let m = crate::meta::Meta::load(&d.0.join("MYMETA.json")).unwrap();
        assert!(m.prereqs.get("runtime", "requires").unwrap().contains_key("Spiffy"));
    }
}
