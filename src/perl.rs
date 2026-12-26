//! The target perl: its %Config, @INC and version, and a long-running helper process that
//! answers "is module X installed, and at what version?" with Module::Metadata (core),
//! exactly as cpanm does.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct Perl {
    pub path: PathBuf,
    /// $] e.g. "5.034001"
    pub version: String,
    pub archname: String,
    pub config: HashMap<String, String>,
    pub inc: Vec<String>,
}

const CONFIG_KEYS: &[&str] = &[
    "archname", "version", "path_sep", "installsitelib", "installsitebin", "installsitearch",
    "installsitescript", "archlibexp", "privlibexp", "vendorarch", "vendorlibexp", "sitelibexp",
    "sitearchexp", "installbin", "installscript", "installman1dir", "installman3dir", "installsiteman1dir", "installsiteman3dir", "make", "perlpath", "startperl", "osname", "man1ext", "man3ext", "cc",
    // the rest of the install directories, for `make install` into the site library
    "installprivlib", "installarchlib", "installvendorlib", "installvendorarch", "installvendorbin", "installvendorscript", "installvendorman1dir", "installvendorman3dir",
];

/// The oldest target perl any command runs with. Before 5.12 @INC put core ahead of site, so
/// upgraded dual-life modules were installed into the core directory, which bead can't hide
/// the way it hides site: what counts as core there depends on the machine.
pub const MIN_PERL: &str = "5.012";
/// The oldest perl that's supported (tested in CI); from MIN_PERL to here is expected to work
pub const SUPPORTED_PERL: &str = "5.024";

/// `$]` as people write it: 5.008009 -> 5.8.9
pub fn dotted(v: &str) -> String {
    let (major, frac) = v.split_once('.').unwrap_or((v, ""));
    let frac = format!("{frac:0<6}");
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    format!("{}.{}.{}", major, n(&frac[0..3]), n(&frac[3..6]))
}

/// Is `version` (a `$]` like 5.008009) older than `min` (5.012)?
pub fn older_than(version: &str, min: &str) -> bool {
    let v = |s: &str| crate::version::Version::parse(s).unwrap_or_else(crate::version::Version::zero);
    v(version) < v(min)
}

/// What the configuration probe printed to stderr, for the error when it fails: a perl's
/// own message (`Can't locate Foo.pm in @INC` from PERL5OPT, say) helps; a program that
/// isn't perl (a shell given `-e SCRIPT`) mostly echoes the script back, which doesn't help
fn probe_stderr(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() || stderr.contains("use Config; print") {
        return ": is it a perl?".into();
    }
    let mut shown: Vec<&str> = lines.iter().take(3).copied().collect();
    if lines.len() > 3 {
        shown.push("...");
    }
    format!(":\n  {}", shown.join("\n  "))
}

impl Perl {
    /// Refuse a perl older than MIN_PERL, for every command that chose it as its target
    pub fn check_minimum(self) -> Result<Perl> {
        if older_than(&self.version, MIN_PERL) {
            bail!(
                "perl {} ({}) is too old for bead: it needs perl {} or newer ({} or newer is supported)",
                dotted(&self.version),
                self.path.display(),
                dotted(MIN_PERL).trim_end_matches(".0"),
                dotted(SUPPORTED_PERL).trim_end_matches(".0")
            );
        }
        Ok(self)
    }

    pub fn find(explicit: Option<&str>) -> Result<Perl> {
        Self::find_in(explicit, None)
    }

    /// `find`, for the project `ctx` (its .perl-version, its cpanfile's `requires 'perl'`)
    pub fn find_in(explicit: Option<&str>, ctx: Option<&crate::context::Ctx>) -> Result<Perl> {
        crate::trace::mark(|| "detecting perl".into());
        let _t = TraceDone("perl detected");
        let in_path = || which("perl").ok_or_else(|| anyhow!("perl not found in PATH"));
        let auto = crate::perls::AUTO_INSTALL.load(std::sync::atomic::Ordering::Relaxed);
        // what chose the perl, when a project command must check it against the cpanfile's
        // `requires 'perl'` (the cpanm interface doesn't: cpanm never did)
        let chosen = match explicit {
            Some(p) => Some((p.to_string(), crate::perls::Chooser::Option)),
            None => crate::perls::pinned(ctx).map(|(v, file)| (v, crate::perls::Chooser::of_pin(file))),
        }
        .filter(|_| auto);
        if let Some((spec, chooser)) = &chosen {
            crate::perls::check_chosen_spec(ctx, spec, chooser)?;
        }
        // --perl takes a path or a version; native front ends honor the .perl-version pin
        let path = match explicit {
            Some(p) => match crate::perls::resolve(p)? {
                Some(p) => p,
                None => in_path()?,
            },
            None => match crate::perls::pinned(ctx).filter(|_| auto) {
                Some((v, file)) => {
                    let p = crate::perls::resolve(&v).with_context(|| match &file {
                        Some(f) => format!("the perl pinned in {}", f.display()),
                        None => format!("BEAD_PERL={v}"),
                    })?;
                    match p {
                        Some(p) => p,
                        None => in_path()?,
                    }
                }
                None => in_path()?,
            },
        };
        // no pin: a cpanfile `requires 'perl'` the PATH perl doesn't meet picks another perl
        let path = if explicit.is_none() && auto && crate::perls::pinned(ctx).is_none() {
            let p = resolve_plenv_shim(&path).unwrap_or(path);
            let other = match Perl::detect_cached(&p) {
                Ok(perl) => crate::perls::for_cpanfile(ctx, &p, &perl.version)?,
                Err(_) => None,
            };
            other.unwrap_or(p)
        } else {
            path
        };
        // a plenv shim is a shell script that costs ~50ms per run: resolve it as plenv would
        let path = resolve_plenv_shim(&path).unwrap_or(path);
        // still a plenv shim: .perl-version names a perl plenv doesn't have, so the shim
        // fails here; when it's one bead installed (bead init --perl 5.44), the cpanm/cpm/
        // carton/carmel front ends run on that one
        let path = match crate::perls::pinned(ctx) {
            Some((v, Some(file))) if explicit.is_none() && is_plenv_shim(&path) && v != "system" => match crate::perls::find_installed(&v) {
                Some(f) => {
                    crate::trace::mark(|| format!("plenv has no {v} ({}): using bead's", file.display()));
                    f.perl
                }
                None => path,
            },
            _ => path,
        };
        crate::trace::mark(|| format!("perl is {}", path.display()));
        let perl = Perl::detect_cached(&path)?.check_minimum()?;
        if let Some((_, chooser)) = &chosen {
            crate::perls::check_chosen(ctx, &path, &perl.version, chooser)?;
        }
        Ok(perl)
    }

    /// The perl for work outside a project (`bead lib`, `bead cpm install -g`): --perl, then
    /// $BEAD_PERL, then the perl on PATH. Never the .perl-version pin or a perl a cpanfile's
    /// `requires 'perl'` selects, as `find` takes for project commands. A plenv shim on PATH
    /// is still resolved by plenv's rules, which read a .perl-version of their own.
    pub fn find_unpinned(explicit: Option<&str>) -> Result<Perl> {
        let env = std::env::var("BEAD_PERL").ok().filter(|v| !v.is_empty());
        let resolved = match (explicit, &env) {
            (Some(p), _) => crate::perls::resolve(p)?,
            (None, Some(v)) => crate::perls::resolve(v).with_context(|| format!("BEAD_PERL={v}"))?,
            (None, None) => None,
        };
        let path = match resolved {
            Some(p) => p,
            None => which("perl").ok_or_else(|| anyhow!("perl not found in PATH"))?,
        };
        let path = resolve_plenv_shim(&path).unwrap_or(path);
        Perl::detect_cached(&path)?.check_minimum()
    }

    /// `detect`, cached in <cache>/perl/ by the binary's path, size and mtime and the
    /// environment that changes @INC. The perl it ran ($^X) is checked too: a wrapper script
    /// or a symlink keeps its own stat when the perl it runs is replaced or retargeted.
    pub fn detect_cached(path: &Path) -> Result<Perl> {
        Perl::detect_cached_in(path, &crate::cache_dir())
    }

    fn detect_cached_in(path: &Path, cache: &Path) -> Result<Perl> {
        let key = (|| {
            let stat = file_stat(path)?;
            let target = std::fs::canonicalize(path).ok();
            let env = ["PERL5LIB", "PERLLIB", "PERL5OPT", "PERL_USE_UNSAFE_INC"].map(|v| std::env::var(v).unwrap_or_default()).join("\x01");
            let mut h = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&(path, target, stat, env, CONFIG_KEYS), &mut h);
            Some(format!("{:016x}", std::hash::Hasher::finish(&h)))
        })();
        let file = key.map(|k| cache.join("perl").join(format!("{k}.json")));
        if let Some(f) = &file
            && let Ok(text) = std::fs::read_to_string(f)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(p) = Perl::from_json(&v)
            && v["stat"].as_str().is_some_and(|s| file_stat(&p.path).is_some_and(|now| now == s))
        {
            return Ok(p);
        }
        let p = Perl::detect(path)?;
        if let Some(f) = &file
            && let Some(dir) = f.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            let mut v = p.to_json();
            if let Some(s) = file_stat(&p.path) {
                v["stat"] = s.into();
            }
            let _ = crate::atomic::write_atomic(f, v.to_string(), false);
        }
        Ok(p)
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "path": self.path, "version": self.version, "archname": self.archname, "config": self.config, "inc": self.inc })
    }

    fn from_json(v: &serde_json::Value) -> Option<Perl> {
        let s = |k: &str| v[k].as_str().map(String::from);
        let path = PathBuf::from(s("path")?);
        // the binary it resolved to must still be there
        if !path.is_file() {
            return None;
        }
        Some(Perl {
            path,
            version: s("version")?,
            archname: s("archname")?,
            config: v["config"].as_object()?.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
            inc: v["inc"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        })
    }

    pub fn detect(path: &Path) -> Result<Perl> {
        let script = format!(
            r#"use Config; print "\$]=$]\0"; print "$_=", (defined $Config{{$_}} ? $Config{{$_}} : ''), "\0" for qw({}); print "INC=", join("\x01", grep !ref, @INC), "\0"; print "X=", $^X, "\0";"#,
            CONFIG_KEYS.join(" ")
        );
        crate::trace::PERL_SPAWNS.add(1);
        let out = Command::new(path)
            .arg("-e")
            .arg(&script)
            .stderr(Stdio::piped())
            .output()
            .with_context(|| format!("running {}", path.display()))?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            bail!("{} failed to report its configuration{}", path.display(), probe_stderr(&stderr));
        }
        // a perl's warnings (a locale it can't set, say) still reach the user
        eprint!("{stderr}");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !text.split('\0').any(|f| f.starts_with("$]=")) {
            bail!("{} failed to report its configuration: is it a perl?", path.display());
        }
        let mut config = HashMap::new();
        let mut version = String::new();
        let mut inc = vec![];
        let mut real = path.to_path_buf();
        for field in text.split('\0') {
            if let Some((k, v)) = field.split_once('=') {
                match k {
                    "$]" => version = v.to_string(),
                    "INC" => inc = v.split('\x01').filter(|s| !s.is_empty() && *s != ".").map(String::from).collect(),
                    "X" => real = PathBuf::from(v),
                    _ => {
                        config.insert(k.to_string(), v.to_string());
                    }
                }
            }
        }
        // Resolve plenv/perlbrew shims to the real binary so that `perl` in PATH for
        // subprocesses is the same perl.
        let path = if real.is_absolute() { real } else { path.to_path_buf() };
        Ok(Perl { archname: config.get("archname").cloned().unwrap_or_default(), path, version, config, inc })
    }

    pub fn cfg(&self, key: &str) -> &str {
        self.config.get(key).map(|s| s.as_str()).unwrap_or("")
    }

    pub fn make(&self) -> String {
        let m = self.cfg("make");
        if m.is_empty() { "make".into() } else { m.into() }
    }
}

/// A file's size and mtime (following symlinks), as a cache key
fn file_stat(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}:{mtime}", m.len()))
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(m) = p.metadata()
                    && m.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
            }
            return Some(p);
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub version: Option<String>, // None = undef
    pub file: String,
    pub from_perl_lib: bool,
    /// Module::CoreList version for this perl: Some(Some(v)) core with version,
    /// Some(None) core with undef version, None not core.
    pub core_version: Option<Option<String>>,
    pub deprecated: bool,
}

const HELPER: &str = r#"
use strict;
$| = 1;
require Module::Metadata;
require Config;
my $has_corelist = eval { require Module::CoreList; 1 };
while (my $line = <STDIN>) {
    chomp $line;
    my($mod, $libdirs, @inc) = split /\t/, $line;
    my @perl_lib = split /\x01/, $libdirs;
    my $meta = eval { Module::Metadata->new_from_module($mod, inc => \@inc) };
    unless ($meta) { print "NOTFOUND\n"; next }
    my $v = eval { $meta->version };
    $v = defined $v ? "$v" : "\x02";
    my $file = $meta->filename;
    my $from_perl = (grep { length $_ && index($file, $_) == 0 } @perl_lib) ? 1 : 0;
    my($core, $dep) = ("\x03", 0);
    if ($has_corelist && exists $Module::CoreList::version{$]+0}) {
        if (exists $Module::CoreList::version{$]+0}{$mod}) {
            my $c = $Module::CoreList::version{$]+0}{$mod};
            $core = defined $c ? $c : "\x02";
        }
        $dep = eval { Module::CoreList::is_deprecated($mod) } ? 1 : 0;
    }
    print join("\t", "FOUND", $v, $file, $from_perl, $core, $dep), "\n";
}
"#;

struct HelperProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Module::CoreList's facts about one perl, cached per perl (they never change).
#[derive(Debug, Default)]
pub struct CoreList {
    /// false when this perl's Module::CoreList doesn't know it
    pub known: bool,
    /// module -> version (None = undef)
    pub versions: HashMap<String, Option<String>>,
    pub deprecated: std::collections::HashSet<String>,
    /// the perl version it's for, as $] ("5.036000")
    pub perl_version: String,
}

// the core modules of this perl, or of the perl version given as an argument (normalized
// as cpm's --target-perl does: 5.36 means v5.36.0, 5.008000 is 5.008). With a `+` after it
// (a cpanfile's `requires 'perl'`, read as CPAN::Meta reads it: 5.36 is 5.360), the modules core
// in that perl, this one and every stable perl in between or after it that Module::CoreList
// knows, each at its lowest version among them.
const CORELIST: &str = r#"
my $v = $]+0;
my $range;
if (@ARGV) {
    require version;
    my $t = shift;
    $range = $t =~ s/\+$//;
    $t = "v$t" if !$range && $t =~ /^5\.[1-9]\d*$/;
    $v = eval { version->parse($t)->numify + 0 };
    print("KNOWN\t0\n"), exit unless defined $v;
}
my $ok = eval { require Module::CoreList; exists $Module::CoreList::version{$v} };
print "KNOWN\t", ($ok ? 1 : 0), "\n";
print "VERSION\t", sprintf("%.6f", $v), "\n";
exit unless $ok;
my $h = $Module::CoreList::version{$v};
if ($range) {
    my $self = $]+0;
    my %floor = %$h;
    for my $pv (keys %Module::CoreList::version) {
        my $minor = int(($pv - 5) * 1000 + 0.5);
        next unless $pv == $self or ($pv > $v and $minor % 2 == 0);
        my $o = $Module::CoreList::version{$pv};
        for my $m (keys %floor) {
            if (!exists $o->{$m}) { delete $floor{$m}; next }
            next unless defined $floor{$m};
            if (!defined $o->{$m}) { $floor{$m} = undef; next }
            $floor{$m} = $o->{$m} if eval { version->parse($o->{$m}) < version->parse($floor{$m}) };
        }
    }
    $h = \%floor;
}
for my $m (keys %$h) {
    my $d = eval { Module::CoreList::is_deprecated($m, $v) } ? 1 : 0;
    print join("\t", $m, (defined $h->{$m} ? $h->{$m} : "\x02"), $d), "\n";
}
"#;

impl CoreList {
    pub fn load(perl: &Perl) -> CoreList {
        CoreList::load_for(perl, None)
    }

    /// The core list of another perl version, from this perl's Module::CoreList (cpm's
    /// --target-perl), or with a `+` after it of that perl and every later one (see CORELIST);
    /// `known` is false when Module::CoreList doesn't have it
    pub fn load_for(perl: &Perl, target: Option<&str>) -> CoreList {
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&(&perl.path, &perl.version, &perl.archname, target), &mut h);
        let file = crate::cache_dir().join("perl").join(format!("corelist4-{:016x}.tsv", std::hash::Hasher::finish(&h)));
        let text = match std::fs::read_to_string(&file) {
            Ok(t) if t.starts_with("KNOWN\t") => t,
            _ => {
                crate::trace::PERL_SPAWNS.add(1);
                crate::trace::mark(|| "reading Module::CoreList".into());
                let out = Command::new(&perl.path).arg("-e").arg(CORELIST).args(target).env_remove("PERL5LIB").output();
                let t = match out {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                    _ => return CoreList::default(),
                };
                if let Some(dir) = file.parent()
                    && std::fs::create_dir_all(dir).is_ok()
                {
                    let _ = crate::atomic::write_atomic(&file, &t, false);
                }
                t
            }
        };
        let mut c = CoreList::default();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["KNOWN", k] => c.known = *k == "1",
                ["VERSION", v] => c.perl_version = v.to_string(),
                [m, v, d] => {
                    c.versions.insert(m.to_string(), if *v == "\x02" { None } else { Some(v.to_string()) });
                    if *d == "1" {
                        c.deprecated.insert(m.to_string());
                    }
                }
                _ => {}
            }
        }
        c
    }
}

/// What core gives for a module: the one core rule (PER-35), which the engine's "is it
/// installed" checks (`Engine::check_module`, `unsatisfied_deps`) and the project resolver
/// (`App::core`, `Resolver::should_handle`) both go by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreCount {
    /// core has it, at this version (None = undef)
    Version(Option<String>),
    /// core has it, at this version, but Module::CoreList marks it deprecated: it leaves core
    /// in a later perl, so it counts as missing and is installed from CPAN (and pinned in a
    /// project's snapshot, so that perl still has it)
    Deprecated(Option<String>),
    /// not core in the perl (or perls) that count
    Absent,
}

impl CoreCount {
    /// The version core satisfies requirements with, when it does
    pub fn satisfying(self) -> Option<Option<String>> {
        match self {
            CoreCount::Version(v) => Some(v),
            CoreCount::Deprecated(_) | CoreCount::Absent => None,
        }
    }
}

impl CoreList {
    /// The rule for a module this list names
    pub fn count(&self, module: &str) -> CoreCount {
        match self.versions.get(module) {
            None => CoreCount::Absent,
            Some(v) if self.deprecated.contains(module) => CoreCount::Deprecated(v.clone()),
            Some(v) => CoreCount::Version(v.clone()),
        }
    }

    /// The modules core satisfies requirements with, and their versions ("" for undef): the
    /// project resolver's view of this list
    pub fn satisfying(&self) -> HashMap<String, String> {
        self.versions.keys().filter_map(|m| Some((m.clone(), self.count(m).satisfying()?.unwrap_or_default()))).collect()
    }
}

/// The one core rule for a module found in perl's own lib (`found.from_perl_lib`): what it
/// counts as. `list`, when given, decides the version (--target-perl's perl, or a project's
/// `requires 'perl'` floor, PER-47); else, `self_contained`, this perl's Module::CoreList
/// version (a fresh perl of this version has it: what the project resolver counts); else the
/// version installed there (cpanm). Deprecated is Module::CoreList's word for this perl.
pub fn core_count(module: &str, found: &Installed, list: Option<&CoreList>, self_contained: bool) -> CoreCount {
    let version = match list {
        Some(l) => match l.count(module) {
            CoreCount::Absent => return CoreCount::Absent,
            CoreCount::Version(v) | CoreCount::Deprecated(v) => v,
        },
        None if self_contained => match &found.core_version {
            None => return CoreCount::Absent,
            Some(v) => v.clone(),
        },
        None => found.version.clone(),
    };
    if found.deprecated || list.is_some_and(|l| l.deprecated.contains(module)) {
        CoreCount::Deprecated(version)
    } else {
        CoreCount::Version(version)
    }
}

/// Looks up installed modules: in Rust (stat the file in @INC, read its $VERSION), with a
/// perl helper (Module::Metadata) for the versions only perl can evaluate, started on
/// first need. BEAD_CHECKER_VERIFY=FILE asks the helper too and appends disagreements to FILE.
pub struct ModuleChecker {
    perl: Perl,
    proc: Mutex<Option<HelperProc>>,
    core: std::sync::OnceLock<CoreList>,
    verify: bool,
}

impl ModuleChecker {
    pub fn spawn(perl: &Perl) -> Result<ModuleChecker> {
        Ok(ModuleChecker { perl: perl.clone(), proc: Mutex::new(None), core: std::sync::OnceLock::new(), verify: std::env::var_os("BEAD_CHECKER_VERIFY").is_some() })
    }

    /// Is the module core in this perl?
    pub fn is_core(&self, module: &str) -> bool {
        self.core().versions.contains_key(module)
    }

    fn core(&self) -> &CoreList {
        self.core.get_or_init(|| CoreList::load(&self.perl))
    }

    pub fn find(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Result<Option<Installed>> {
        crate::trace::HELPER_QUERIES.add(1);
        let fast = self.find_native(module, inc, perl_lib);
        match fast {
            Some(r) if !self.verify => Ok(r),
            Some(r) => {
                let slow = self.find_perl(module, inc, perl_lib)?;
                let key = |x: &Option<Installed>| x.as_ref().map(|i| (i.version.clone(), i.file.clone(), i.from_perl_lib, i.core_version.clone(), i.deprecated));
                if key(&r) != key(&slow)
                    && let Some(f) = std::env::var_os("BEAD_CHECKER_VERIFY")
                    && let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(f)
                {
                    let _ = writeln!(out, "{module}\trust {:?}\tperl {:?}", key(&r), key(&slow));
                }
                Ok(slow)
            }
            None => self.find_perl(module, inc, perl_lib),
        }
    }

    /// None when only perl can answer (a dynamic $VERSION).
    fn find_native(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Option<Option<Installed>> {
        let rel = format!("{}.pm", module.replace("::", "/"));
        let Some(file) = inc.iter().filter(|d| !d.is_empty()).map(|d| format!("{}/{}", d.trim_end_matches('/'), rel)).find(|f| Path::new(f).is_file()) else {
            return Some(None);
        };
        let version = match crate::pmfile::static_version(Path::new(&file), module) {
            crate::pmfile::StaticVersion::Found(v) => v,
            crate::pmfile::StaticVersion::Dynamic => return None,
        };
        let core = self.core();
        Some(Some(Installed {
            version,
            from_perl_lib: perl_lib.iter().any(|d| !d.is_empty() && file.starts_with(d.as_str())),
            core_version: if core.known { core.versions.get(module).cloned() } else { None },
            deprecated: core.deprecated.contains(module),
            file,
        }))
    }

    fn find_perl(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Result<Option<Installed>> {
        let line = format!("{}\t{}\t{}\n", module, perl_lib.join("\x01"), inc.join("\t"));
        let mut guard = self.proc.lock().unwrap();
        // a helper that died (killed, or a module's load took it down) answers nothing:
        // start a new one and ask again, once
        let mut resp = None;
        for attempt in 0..2 {
            if guard.is_none() {
                crate::trace::mark(|| format!("{module} needs perl to read its version"));
                *guard = Some(HelperProc::spawn(&self.perl)?);
            }
            match guard.as_mut().unwrap().ask(&line) {
                Some(r) => {
                    resp = Some(r);
                    break;
                }
                None => {
                    if let Some(mut dead) = guard.take() {
                        let _ = dead.child.kill();
                        let _ = dead.child.wait();
                    }
                    if attempt == 0 {
                        crate::trace::mark(|| "module helper died; respawning".into());
                    }
                }
            }
        }
        let Some(resp) = resp else {
            bail!("the perl module helper ({}) stopped answering while looking up {module}", self.perl.path.display());
        };
        let resp = resp.trim_end_matches('\n');
        if resp == "NOTFOUND" {
            return Ok(None);
        }
        let f: Vec<&str> = resp.split('\t').collect();
        if f.len() < 6 {
            return Ok(None);
        }
        let ver = |s: &str| if s == "\x02" { None } else { Some(s.to_string()) };
        Ok(Some(Installed {
            version: ver(f[1]),
            file: f[2].to_string(),
            from_perl_lib: f[3] == "1",
            core_version: if f[4] == "\x03" { None } else { Some(ver(f[4])) },
            deprecated: f[5] == "1",
        }))
    }
}

impl HelperProc {
    fn spawn(perl: &Perl) -> Result<HelperProc> {
        crate::trace::PERL_SPAWNS.add(1);
        crate::trace::mark(|| "module helper spawned".into());
        let mut child = Command::new(&perl.path)
            .arg("-e")
            .arg(HELPER)
            .env_remove("PERL5LIB")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("starting the perl module helper")?;
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Ok(HelperProc { child, stdin, stdout })
    }

    /// One query's answer line; None when the helper is gone (a write error or EOF)
    fn ask(&mut self, line: &str) -> Option<String> {
        self.stdin.write_all(line.as_bytes()).ok()?;
        self.stdin.flush().ok()?;
        let mut resp = String::new();
        match self.stdout.read_line(&mut resp) {
            Ok(n) if n > 0 && resp.ends_with('\n') => Some(resp),
            _ => None,
        }
    }
}

/// Traces when dropped (end of a scope).
struct TraceDone(&'static str);

impl Drop for TraceDone {
    fn drop(&mut self) {
        crate::trace::mark(|| self.0.to_string());
    }
}

/// If `path` is a plenv shim, the perl it would run (plenv-version-name's rules:
/// PLENV_VERSION, then .perl-version / .plenv-version from PLENV_DIR or the current
/// directory upward, then $PLENV_ROOT/{version,global,default}). None for "system", for
/// a version that isn't installed, or when it's not a shim; the caller then runs the shim.
pub(crate) fn is_plenv_shim(path: &Path) -> bool {
    path.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "shims") && path.parent().and_then(Path::parent).is_some_and(|r| r.join("versions").is_dir())
}

pub fn resolve_plenv_shim(path: &Path) -> Option<PathBuf> {
    let shims = path.parent()?;
    if shims.file_name()? != "shims" {
        return None;
    }
    let root = std::env::var_os("PLENV_ROOT").map(PathBuf::from).unwrap_or_else(|| shims.parent().unwrap().to_path_buf());
    if shims.parent()? != root || !root.join("versions").is_dir() {
        return None;
    }
    let read = |f: &Path| -> Option<String> {
        let text = std::fs::read_to_string(f).ok()?;
        text.split_whitespace().next().map(String::from)
    };
    let local = |start: &Path| -> Option<PathBuf> {
        start.ancestors().find_map(|d| {
            [".perl-version", ".plenv-version"].iter().map(|n| d.join(n)).find(|f| f.exists())
        })
    };
    let version = match std::env::var("PLENV_VERSION") {
        Ok(v) if !v.is_empty() => v,
        _ => {
            let dir = std::env::var_os("PLENV_DIR").map(PathBuf::from);
            let cwd = std::env::current_dir().ok()?;
            let file = dir
                .as_deref()
                .and_then(local)
                .or_else(|| local(&cwd))
                .or_else(|| ["version", "global", "default"].iter().map(|n| root.join(n)).find(|f| f.exists()))?;
            read(&file)?
        }
    };
    if version == "system" {
        return None;
    }
    let name = path.file_name()?;
    [version.as_str(), version.trim_start_matches("perl-")].iter().map(|v| root.join("versions").join(v).join("bin").join(name)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_refuses_what_isnt_perl() {
        // a shell given `-e SCRIPT` echoes the script in its error: not shown
        let e = Perl::detect(Path::new("/bin/sh")).unwrap_err().to_string();
        assert_eq!(e, "/bin/sh failed to report its configuration: is it a perl?");
        // succeeds but prints no configuration
        let e = Perl::detect(Path::new("/bin/echo")).unwrap_err().to_string();
        assert_eq!(e, "/bin/echo failed to report its configuration: is it a perl?");
    }

    #[test]
    #[cfg(unix)]
    fn detect_cached_sees_a_wrappers_target_change() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bead-perl-wrapper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real-perl");
        let wrapper = dir.join("perl");
        let fake = |v: &str| {
            // a "perl" that reports its configuration as `detect` reads it, and itself as $^X
            let script = format!("#!/bin/sh\nprintf '$]={v}\\0archname=x\\0INC=\\0X=%s\\0' \"$0\"\n");
            std::fs::write(&target, script).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        fake("5.036000");
        std::fs::write(&wrapper, format!("#!/bin/sh\nexec {} \"$@\"\n", target.display())).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cache = dir.join("cache");
        let p = Perl::detect_cached_in(&wrapper, &cache).unwrap();
        assert_eq!((p.version.as_str(), p.path.as_path()), ("5.036000", target.as_path()));
        // replaced behind the wrapper, which keeps its own stat
        fake("5.040000000");
        assert_eq!(Perl::detect_cached_in(&wrapper, &cache).unwrap().version, "5.040000000");
        // and cached again
        assert_eq!(Perl::detect_cached_in(&wrapper, &cache).unwrap().version, "5.040000000");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corelist_deprecation_is_the_target_perls() {
        // Switch is core and deprecated in 5.12, and gone from the perl running the script:
        // is_deprecated asked about the running perl would say no
        let out = Command::new("perl").arg("-e").arg(CORELIST).arg("5.012").env_remove("PERL5LIB").output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.starts_with("KNOWN\t1") {
            return;
        }
        let line = text.lines().find(|l| l.starts_with("Switch\t")).expect("Switch is core in 5.12");
        assert!(line.ends_with("\t1"), "{line:?}");
        let line = text.lines().find(|l| l.starts_with("strict\t")).unwrap();
        assert!(line.ends_with("\t0"), "{line:?}");
    }

    #[test]
    fn a_dead_helper_is_respawned() {
        let perl = Perl::detect(Path::new("perl")).unwrap();
        let checker = ModuleChecker::spawn(&perl).unwrap();
        let inc = perl.inc.clone();
        let first = checker.find_perl("strict", &inc, &[]).unwrap().expect("strict is installed");
        {
            let mut g = checker.proc.lock().unwrap();
            let p = g.as_mut().unwrap();
            p.child.kill().unwrap();
            p.child.wait().unwrap();
        }
        let again = checker.find_perl("strict", &inc, &[]).unwrap().expect("asked a new helper");
        assert_eq!((first.version, first.file), (again.version, again.file));
        assert!(checker.find_perl("Bead::No::Such::Module", &inc, &[]).unwrap().is_none());
    }

    #[test]
    fn probe_stderr_keeps_a_perls_message() {
        assert_eq!(probe_stderr("Can't locate Nope.pm in @INC\nBEGIN failed--compilation aborted.\n"), ":\n  Can't locate Nope.pm in @INC\n  BEGIN failed--compilation aborted.");
        assert_eq!(probe_stderr("a\nb\n\nc\nd\n"), ":\n  a\n  b\n  c\n  ...");
        assert_eq!(probe_stderr(""), ": is it a perl?");
    }

    #[test]
    fn minimum_perl() {
        assert_eq!(dotted("5.008009"), "5.8.9");
        assert_eq!(dotted("5.012"), "5.12.0");
        assert!(older_than("5.008009", MIN_PERL));
        assert!(older_than("5.010001", MIN_PERL));
        assert!(!older_than("5.012000", MIN_PERL));
        assert!(!older_than("5.012005", MIN_PERL));
        assert!(older_than("5.022004", SUPPORTED_PERL));
        assert!(!older_than("5.024000", SUPPORTED_PERL));
        let p = |v: &str| Perl { path: "/p/perl".into(), version: v.into(), archname: String::new(), config: HashMap::new(), inc: vec![] };
        let e = p("5.008009").check_minimum().unwrap_err().to_string();
        assert_eq!(e, "perl 5.8.9 (/p/perl) is too old for bead: it needs perl 5.12 or newer (5.24 or newer is supported)");
        assert!(p("5.012005").check_minimum().is_ok());
    }

    fn found(version: Option<&str>, core_version: Option<Option<&str>>, deprecated: bool) -> Installed {
        Installed { version: version.map(String::from), file: "/perl/lib/Tiny.pm".into(), from_perl_lib: true, core_version: core_version.map(|v| v.map(String::from)), deprecated }
    }

    fn list(entries: &[(&str, Option<&str>)], deprecated: &[&str]) -> CoreList {
        CoreList {
            known: true,
            versions: entries.iter().map(|(m, v)| (m.to_string(), v.map(String::from))).collect(),
            deprecated: deprecated.iter().map(|m| m.to_string()).collect(),
            perl_version: "5.008001".into(),
        }
    }

    /// The one core rule (PER-35): which version a module in perl's own lib counts at, in
    /// each mode, and a deprecated one never satisfies
    #[test]
    fn core_count_modes() {
        let v = |s: &str| CoreCount::Version(Some(s.into()));
        // cpanm: the version installed in perl's lib
        assert_eq!(core_count("Tiny", &found(Some("0.080"), Some(Some("0.076")), false), None, false), v("0.080"));
        // self-contained: this perl's Module::CoreList version; not core at all: absent
        assert_eq!(core_count("Tiny", &found(Some("0.080"), Some(Some("0.076")), false), None, true), v("0.076"));
        assert_eq!(core_count("Tiny", &found(Some("0.080"), None, false), None, true), CoreCount::Absent);
        // a list (--target-perl, or the requires 'perl' floor): its version, else absent
        let floor = list(&[("Tiny", Some("0.012")), ("Undef", None)], &[]);
        assert_eq!(core_count("Tiny", &found(Some("0.080"), Some(Some("0.076")), false), Some(&floor), true), v("0.012"));
        assert_eq!(core_count("Undef", &found(None, Some(None), false), Some(&floor), false), CoreCount::Version(None));
        assert_eq!(core_count("Other", &found(Some("1.0"), Some(Some("1.0")), false), Some(&floor), true), CoreCount::Absent);
        // deprecated, by this perl's Module::CoreList or the list's: in every mode
        for (list, sc) in [(None, false), (None, true), (Some(&floor), true)] {
            assert_eq!(core_count("Tiny", &found(Some("0.080"), Some(Some("0.076")), true), list, sc).satisfying(), None);
        }
        let dep = list(&[("Tiny", Some("0.012"))], &["Tiny"]);
        assert_eq!(core_count("Tiny", &found(Some("0.080"), Some(Some("0.076")), false), Some(&dep), true), CoreCount::Deprecated(Some("0.012".into())));
        // the project resolver's view of the same list
        assert_eq!(dep.satisfying(), HashMap::new());
        assert_eq!(floor.satisfying(), [("Tiny".to_string(), "0.012".to_string()), ("Undef".to_string(), String::new())].into());
    }
}
