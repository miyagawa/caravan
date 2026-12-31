//! The target perl: its %Config, @INC and version, and a helper process that looks modules up as cpanm does.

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
    "installprivlib", "installarchlib", "installvendorlib", "installvendorarch", "installvendorbin", "installvendorscript", "installvendorman1dir", "installvendorman3dir",
    "vendorarchexp", "extrasarch", "extraslib",
    // a compiled extension's file name ends in it: a pure-Perl install checks for them
    "dlext",
    "known_extensions", "extensions",
    "sharpbang", "eunicefix", "dlsrc",
];

/// The oldest target perl any command runs with. Before 5.12 @INC put core ahead of site, so
/// upgraded dual-life modules went into the core directory, which caravan can't hide.
pub const MIN_PERL: &str = "5.012";
/// The oldest perl tested in CI; from MIN_PERL to here is expected to work
pub const SUPPORTED_PERL: &str = "5.024";

/// `$]` as people write it: 5.008009 -> 5.8.9
pub fn dotted(v: &str) -> String {
    let (major, frac) = v.split_once('.').unwrap_or((v, ""));
    let frac = format!("{frac:0<6}");
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    format!("{}.{}.{}", major, n(&frac[0..3]), n(&frac[3..6]))
}

pub fn older_than(version: &str, min: &str) -> bool {
    let v = |s: &str| crate::version::Version::parse(s).unwrap_or_else(crate::version::Version::zero);
    v(version) < v(min)
}

/// A perl's own message helps; a program that isn't perl mostly echoes the script back, which doesn't.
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
    pub fn check_minimum(self) -> Result<Perl> {
        if older_than(&self.version, MIN_PERL) {
            bail!(
                "perl {} ({}) is too old for caravan: it needs perl {} or newer ({} or newer is supported)",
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

    pub fn find_in(explicit: Option<&str>, ctx: Option<&crate::context::Ctx>) -> Result<Perl> {
        crate::trace::mark(|| "detecting perl".into());
        let _t = TraceDone("perl detected");
        let in_path = || which("perl").ok_or_else(|| anyhow!("perl not found in PATH"));
        let auto = crate::perls::AUTO_INSTALL.load(std::sync::atomic::Ordering::Relaxed);
        // the cpanm interface doesn't check the perl against `requires 'perl'`: cpanm never did
        let chosen = match explicit {
            Some(p) => Some((p.to_string(), crate::perls::Chooser::Option)),
            None => crate::perls::pinned(ctx).map(|(v, file)| (v, crate::perls::Chooser::of_pin(file))),
        }
        .filter(|_| auto);
        if let Some((spec, chooser)) = &chosen {
            crate::perls::check_chosen_spec(ctx, spec, chooser)?;
        }
        let path = match explicit {
            Some(p) => match crate::perls::resolve(p, ctx)? {
                Some(p) => p,
                None => in_path()?,
            },
            None => match crate::perls::pinned(ctx).filter(|_| auto) {
                Some((v, file)) => {
                    let p = crate::perls::resolve(&v, ctx).with_context(|| match &file {
                        Some(f) => format!("the perl pinned in {}", f.display()),
                        None => format!("CARAVAN_PERL={v}"),
                    })?;
                    match p {
                        Some(p) => p,
                        None => in_path()?,
                    }
                }
                None => in_path()?,
            },
        };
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
        // still a plenv shim: .perl-version names a perl plenv doesn't have, which caravan may have installed
        let path = match crate::perls::pinned(ctx) {
            Some((v, Some(file))) if explicit.is_none() && is_plenv_shim(&path) && v != "system" => match crate::perls::find_installed(&v) {
                Some(f) => {
                    crate::trace::mark(|| format!("plenv has no {v} ({}): using caravan's", file.display()));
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

    /// When CARAVAN_TEST_SITE_DIR stands in for the site library, the real one doesn't count
    pub fn find_for_lib(explicit: Option<&str>) -> Result<Perl> {
        let mut perl = Perl::find_unpinned(explicit)?;
        if crate::store::test_site_dir().is_some() {
            let site = [perl.cfg("sitelibexp").to_string(), perl.cfg("sitearchexp").to_string()];
            perl.inc.retain(|d| !site.iter().any(|s| !s.is_empty() && d.starts_with(s.as_str())));
        }
        Ok(perl)
    }

    /// For work outside a project: never the .perl-version pin, nor the perl a cpanfile's
    /// `requires 'perl'` selects.
    pub fn find_unpinned(explicit: Option<&str>) -> Result<Perl> {
        let env = std::env::var("CARAVAN_PERL").ok().filter(|v| !v.is_empty());
        let resolved = match (explicit, &env) {
            (Some(p), _) => crate::perls::resolve(p, None)?,
            (None, Some(v)) => crate::perls::resolve(v, None).with_context(|| format!("CARAVAN_PERL={v}"))?,
            (None, None) => None,
        };
        let path = match resolved {
            Some(p) => p,
            None => which("perl").ok_or_else(|| anyhow!("perl not found in PATH"))?,
        };
        let path = resolve_plenv_shim(&path).unwrap_or(path);
        Perl::detect_cached(&path)?.check_minimum()
    }

    /// The perl it ran ($^X) is checked too: a wrapper script or a symlink keeps its own stat
    /// when the perl it runs is replaced.
    pub fn detect_cached(path: &Path) -> Result<Perl> {
        Perl::detect_cached_in(path, &crate::dirs::cache_dir())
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
        // the real binary behind a plenv/perlbrew shim, so `perl` in PATH for subprocesses is the same perl
        let path = if real.is_absolute() { real } else { path.to_path_buf() };
        Ok(Perl { archname: config.get("archname").cloned().unwrap_or_default(), path, version, config, inc })
    }

    pub fn cfg(&self, key: &str) -> &str {
        self.config.get(key).map(|s| s.as_str()).unwrap_or("")
    }

    /// The @INC directories a project's commands take off, so only core modules remain: site and vendor.
    /// A vendor directory stays when it has a core module no other directory has: Fedora packages
    /// dual-life modules apart from perl.
    pub fn hidden_inc<'a>(&self, core: impl IntoIterator<Item = &'a String>) -> Vec<String> {
        let cfg = |k: &str| Some(self.cfg(k)).filter(|v| !v.is_empty()).map(str::to_string);
        let core_dirs: Vec<String> = ["privlibexp", "archlibexp"].into_iter().filter_map(cfg).collect();
        let mut hide: Vec<String> = vec![];
        for d in ["sitearchexp", "sitelibexp"].into_iter().filter_map(cfg) {
            if !core_dirs.contains(&d) && !hide.contains(&d) {
                hide.push(d);
            }
        }
        let mut vendor: Vec<String> = vec![];
        for d in ["vendorarchexp", "vendorarch", "vendorlibexp", "extrasarch", "extraslib"].into_iter().filter_map(cfg) {
            if !core_dirs.contains(&d) && !hide.contains(&d) && !vendor.contains(&d) {
                vendor.push(d);
            }
        }
        if vendor.is_empty() {
            return hide;
        }
        let kept: Vec<&String> = self.inc.iter().filter(|d| !hide.contains(d) && !vendor.contains(d)).collect();
        // a split install can keep a module's .pm in vendorlib and its XS library in vendorarch
        let files: Vec<(String, String)> = core.into_iter().map(|m| (crate::module_name::to_file(m), format!("auto/{}", m.replace("::", "/")))).collect();
        let has = |d: &str, (pm, auto): &(String, String)| Path::new(d).join(pm).is_file() || Path::new(d).join(auto).is_dir();
        for v in vendor {
            let holds_core = files.iter().any(|f| has(&v, f) && !kept.iter().any(|k| has(k, f)));
            if !holds_core {
                hide.push(v);
            }
        }
        hide
    }

    pub fn make(&self) -> String {
        let m = self.cfg("make");
        if m.is_empty() { "make".into() } else { m.into() }
    }
}

fn file_stat(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}:{mtime}", m.len()))
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if let Some(p) = crate::platform::runnable_in(&dir, name.as_ref()) {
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
    pub deprecated: bool,
}

impl Installed {
    /// What it counts as where no core list decides (cpanm into this perl's @INC)
    pub fn count(self) -> CoreCount {
        if self.deprecated && self.from_perl_lib { CoreCount::Deprecated(self.version) } else { CoreCount::Version(self.version) }
    }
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
    my $dep = 0;
    if ($has_corelist && exists $Module::CoreList::version{$]+0}) {
        $dep = eval { Module::CoreList::is_deprecated($mod) } ? 1 : 0;
    }
    print join("\t", "FOUND", $v, $file, $from_perl, $dep), "\n";
}
"#;

struct HelperProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

#[derive(Debug, Default, Clone)]
pub struct CoreList {
    /// false when this perl's Module::CoreList doesn't know it
    pub known: bool,
    /// module -> version (None = undef)
    pub versions: HashMap<String, Option<String>>,
    pub deprecated: std::collections::HashSet<String>,
    /// the perl version it's for, as $] ("5.036000")
    pub perl_version: String,
}

// the core modules of this perl, or of the version given, normalized as cpm's --target-perl does
// (5.36 means v5.36.0). With a `+` after it (a cpanfile's `requires 'perl'`, read as CPAN::Meta
// does: 5.36 is 5.360), those core in every perl from there on, each at its lowest version.
// A list that covers this perl leaves out the extensions it was built without: Module::CoreList
// lists them anyway. The tests set $KNOWN_EXT and $BUILT_EXT in place of Config's lists.
const CORELIST: &str = r#"
our ($KNOWN_EXT, $BUILT_EXT);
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
if ($range or $v == $]+0) {
    require Config;
    my $known = defined $KNOWN_EXT ? $KNOWN_EXT : $Config::Config{known_extensions};
    my $built = defined $BUILT_EXT ? $BUILT_EXT : $Config::Config{extensions};
    my $mod = sub { map { (my $m = $_) =~ s{[/-]}{::}g; $m } @_ };
    my %built = map { $_ => 1 } split ' ', ($built || '');
    my %gone = map { $_ => 1 } $mod->(grep { !$built{$_} } split ' ', ($known || ''));
    if (%gone) {
        # a built extension under one that isn't (Foo::Bar built, Foo not) stays
        my %here = map { $_ => 1 } $mod->(keys %built);
        my %h = %$h;
        for my $m (keys %h) {
            my $top = $m;
            while (1) {
                last if $here{$top};
                if ($gone{$top}) { delete $h{$m}; last }
                $top =~ s/::[^:]+$// or last;
            }
        }
        $h = \%h;
    }
}
for my $m (keys %$h) {
    my $d = eval { Module::CoreList::is_deprecated($m, $v) } ? 1 : 0;
    print join("\t", $m, (defined $h->{$m} ? $h->{$m} : "\x02"), $d), "\n";
}
"#;

const FIRST_CORE: &str = r#"
require version; require Module::CoreList;
my ($m, $want, $floor) = @ARGV;
my $w = version->parse($want); my $f = version->parse($floor)->numify;
my @perls = sort { $a <=> $b } grep { my $n = int(($_ - 5) * 1000 + 0.5); ($n % 2 == 0 && $_ >= $f) || $_ == $] } keys %Module::CoreList::version;
my $ok = sub { my $v = $Module::CoreList::version{$_[0]}{$m}; defined $v && eval { version->parse($v) >= $w } };
my $from;
for my $i (reverse 0 .. $#perls) { last unless $ok->($perls[$i]); $from = $perls[$i] }
print "$from	$Module::CoreList::version{$from}{$m}
" if defined $from;
"#;

/// The lowest perl from `floor` ($] form) up whose core, and every later perl's, has `module`
/// at `want` or newer: (that perl's $], its core version)
pub fn first_core_satisfying(perl: &Perl, module: &str, want: &str, floor: &str) -> Option<(String, String)> {
    // this perl was built without it: a later perl's core wouldn't help
    if perl.lacks_extension(module) {
        return None;
    }
    let out = Command::new(&perl.path).arg("-e").arg(FIRST_CORE).args([module, want, floor]).env_remove("PERL5LIB").output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let (p, v) = text.trim_end().split_once('\t')?;
    Some((format!("{:.6}", p.parse::<f64>().ok()?), v.to_string()))
}

impl Perl {
    /// `module` belongs to an extension this perl was built without, as CORELIST leaves them out
    pub fn lacks_extension(&self, module: &str) -> bool {
        let names = |k: &str| -> Vec<String> { self.config.get(k).map(|v| v.split_whitespace().map(|e| e.replace(['/', '-'], "::")).collect()).unwrap_or_default() };
        let built = names("extensions");
        let gone: Vec<String> = names("known_extensions").into_iter().filter(|e| !built.contains(e)).collect();
        if gone.is_empty() {
            return false;
        }
        let mut top = module;
        loop {
            if built.iter().any(|b| b == top) {
                return false;
            }
            if gone.iter().any(|g| g == top) {
                return true;
            }
            match top.rfind("::") {
                Some(i) => top = &top[..i],
                None => return false,
            }
        }
    }
}

impl CoreList {
    pub fn load(perl: &Perl) -> CoreList {
        CoreList::load_for(perl, None)
    }

    /// `target` is as CORELIST takes it; `known` is false when Module::CoreList doesn't have it
    pub fn load_for(perl: &Perl, target: Option<&str>) -> CoreList {
        // an upgraded Module::CoreList is read again
        let installed = perl.inc.iter().map(|d| Path::new(d).join("Module/CoreList.pm")).find_map(|f| {
            let m = std::fs::metadata(&f).ok()?;
            let mut head = vec![0; 8192];
            let n = std::io::Read::read(&mut std::fs::File::open(&f).ok()?, &mut head).ok()?;
            let head = String::from_utf8_lossy(&head[..n]).into_owned();
            let version = head.lines().find(|l| l.contains("$VERSION")).unwrap_or_default().to_string();
            Some((f, m.len(), m.modified().ok(), version))
        });
        let mut h = std::hash::DefaultHasher::new();
        let exts = (perl.config.get("known_extensions"), perl.config.get("extensions"));
        std::hash::Hash::hash(&(&perl.path, &perl.version, &perl.archname, target, &installed, exts), &mut h);
        let file = crate::dirs::cache_dir().join("perl").join(format!("corelist6-{:016x}.tsv", std::hash::Hasher::finish(&h)));
        let text = match std::fs::read_to_string(&file) {
            Ok(t) if t.starts_with("KNOWN\t1") => t,
            _ => {
                crate::trace::PERL_SPAWNS.add(1);
                crate::trace::mark(|| "reading Module::CoreList".into());
                let out = Command::new(&perl.path).arg("-e").arg(CORELIST).args(target).env_remove("PERL5LIB").output();
                let t = match out {
                    Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
                    _ => return CoreList::default(),
                };
                // not kept when unknown: the answer changes with the Module::CoreList PERL5OPT's -I gives perl
                if t.starts_with("KNOWN\t1")
                    && let Some(dir) = file.parent()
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

/// The one core rule, for the engine's "is it there already" check and the project resolver
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreCount {
    /// core has it, at this version (None = undef)
    Version(Option<String>),
    /// it leaves core in a later perl, so it counts as missing and is installed from CPAN
    Deprecated(Option<String>),
    Absent,
}

impl CoreCount {
    pub fn satisfying(self) -> Option<Option<String>> {
        match self {
            CoreCount::Version(v) => Some(v),
            CoreCount::Deprecated(_) | CoreCount::Absent => None,
        }
    }
}

impl CoreList {
    pub fn count(&self, module: &str) -> CoreCount {
        match self.versions.get(module) {
            None => CoreCount::Absent,
            Some(v) if self.deprecated.contains(module) => CoreCount::Deprecated(v.clone()),
            Some(v) => CoreCount::Version(v.clone()),
        }
    }

    /// "" is an undef version
    pub fn satisfying(&self) -> HashMap<String, String> {
        self.versions.keys().filter_map(|m| Some((m.clone(), self.count(m).satisfying()?.unwrap_or_default()))).collect()
    }
}

/// The core rule where a core list decides: the module counts at the list's version, whatever is
/// installed. Where no list decides (cpanm into this perl), see `Installed::count`.
pub fn core_count(module: &str, list: &CoreList, deprecated_here: bool) -> CoreCount {
    match list.count(module) {
        CoreCount::Version(v) if deprecated_here => CoreCount::Deprecated(v),
        c => c,
    }
}

/// Reads versions in Rust, with a perl helper (Module::Metadata) for those only perl can evaluate.
/// CARAVAN_CHECKER_VERIFY=FILE asks the helper too and appends disagreements to FILE.
pub struct ModuleChecker {
    perl: Perl,
    proc: Mutex<Option<HelperProc>>,
    core: std::sync::OnceLock<CoreList>,
    verify: bool,
}

impl ModuleChecker {
    pub fn spawn(perl: &Perl) -> Result<ModuleChecker> {
        Ok(ModuleChecker { perl: perl.clone(), proc: Mutex::new(None), core: std::sync::OnceLock::new(), verify: std::env::var_os("CARAVAN_CHECKER_VERIFY").is_some() })
    }

    pub fn core(&self) -> &CoreList {
        self.core.get_or_init(|| CoreList::load(&self.perl))
    }

    pub fn find(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Result<Option<Installed>> {
        crate::trace::HELPER_QUERIES.add(1);
        let fast = self.find_static(module, inc, perl_lib);
        match fast {
            Some(r) if !self.verify => Ok(r),
            Some(r) => {
                let slow = self.find_perl(module, inc, perl_lib)?;
                let key = |x: &Option<Installed>| x.as_ref().map(|i| (i.version.clone(), i.file.clone(), i.from_perl_lib, i.deprecated));
                if key(&r) != key(&slow)
                    && let Some(f) = std::env::var_os("CARAVAN_CHECKER_VERIFY")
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
    fn find_static(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Option<Option<Installed>> {
        let rel = crate::module_name::to_file(module);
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
            deprecated: core.deprecated.contains(module),
            file,
        }))
    }

    fn find_perl(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Result<Option<Installed>> {
        let line = format!("{}\t{}\t{}\n", module, perl_lib.join("\x01"), inc.join("\t"));
        let mut guard = self.proc.lock().unwrap();
        // a helper that died answers nothing: start a new one and ask again, once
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
        if f.len() < 5 {
            return Ok(None);
        }
        let ver = |s: &str| if s == "\x02" { None } else { Some(s.to_string()) };
        Ok(Some(Installed {
            version: ver(f[1]),
            file: f[2].to_string(),
            from_perl_lib: f[3] == "1",
            deprecated: f[4] == "1",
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

    /// None when the helper is gone (a write error or EOF)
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

struct TraceDone(&'static str);

impl Drop for TraceDone {
    fn drop(&mut self) {
        crate::trace::mark(|| self.0.to_string());
    }
}

pub(crate) fn is_plenv_shim(path: &Path) -> bool {
    path.parent().and_then(|d| d.file_name()).is_some_and(|n| n == "shims") && path.parent().and_then(Path::parent).is_some_and(|r| r.join("versions").is_dir())
}

/// None also when caravan can't be sure it picks as plenv would: the caller then runs the shim,
/// which decides.
pub fn resolve_plenv_shim(path: &Path) -> Option<PathBuf> {
    plenv_choice(path).map(|(perl, _)| perl)
}

/// `resolve_plenv_shim`, with the version name plenv chose. Follows plenv's own scripts
/// (plenv-version-name, plenv-version-file, plenv-which).
pub fn plenv_choice(path: &Path) -> Option<(PathBuf, String)> {
    let shims = path.parent()?;
    if shims.file_name()? != "shims" {
        return None;
    }
    let program = path.file_name()?.to_str()?;
    // the shim runs plenv with its own root, whatever PLENV_ROOT says
    let mut head = vec![0u8; 8192];
    let n = std::io::Read::read(&mut std::fs::File::open(path).ok()?, &mut head).ok()?;
    let text = std::str::from_utf8(&head[..n]).ok()?;
    let root = text.lines().find_map(|l| l.trim().strip_prefix("export PLENV_ROOT=\"")?.strip_suffix('"').map(String::from))?;
    let root = root.trim_end_matches('/').to_string();
    if root.is_empty() || root.contains(['$', '`', '\\']) || !same_dir(Path::new(&root), shims.parent()?) || !Path::new(&root).join("versions").is_dir() {
        return None;
    }
    if plenv_hooks(&root) {
        return None;
    }
    let version = match std::env::var("PLENV_VERSION") {
        Ok(v) if !v.is_empty() => v,
        Err(std::env::VarError::NotUnicode(_)) => return None,
        _ => {
            // a file that isn't there or has no word is "system"
            let text = String::from_utf8(std::fs::read(plenv_version_file(&root)?).ok()?).ok()?;
            text.split_whitespace().next()?.to_string()
        }
    };
    if version == "system" || version.contains('/') || version == "." || version == ".." {
        return None;
    }
    let versions = Path::new(&root).join("versions");
    // plenv takes versions/perl-X as X with a warning: the shim runs, so it's printed
    if !versions.join(&version).is_dir() {
        return None;
    }
    let name = version;
    let perl = versions.join(&name).join("bin").join(program);
    is_executable(&perl).then_some((perl, name))
}

fn plenv_hooks(root: &str) -> bool {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PLENV_HOOK_PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    dirs.extend([format!("{root}/plenv.d"), "/usr/local/etc/plenv.d".into(), "/etc/plenv.d".into(), "/usr/lib/plenv/hooks".into()].map(PathBuf::from));
    if let Ok(plugins) = std::fs::read_dir(Path::new(root).join("plugins")) {
        dirs.extend(plugins.flatten().map(|p| p.path().join("etc/plenv.d")));
    }
    dirs.iter().any(|d| {
        ["exec", "which"].iter().any(|c| std::fs::read_dir(d.join(c)).is_ok_and(|mut e| e.any(|f| f.is_ok_and(|f| f.file_name().to_string_lossy().ends_with(".bash")))))
    })
}

/// It may not exist: "system"
fn plenv_version_file(root: &str) -> Option<PathBuf> {
    let pwd = logical_pwd()?;
    let dir = match std::env::var_os("PLENV_DIR").filter(|d| !d.is_empty()) {
        None => pwd.clone(),
        // `cd` would look a relative name up in CDPATH first
        Some(d) if std::env::var_os("CDPATH").is_some_and(|c| !c.is_empty()) && Path::new(&d).is_relative() => return None,
        Some(d) => {
            // as `cd "$PLENV_DIR"` then $PWD: . and .. taken out as words; unsure (a symlink before
            // a ..) when that's not where cd goes
            let joined = pwd.join(&d);
            let lexical = lexical_normalize(&joined)?;
            if !lexical.is_dir() || !same_dir(&lexical, &std::env::current_dir().ok()?.join(&d)) {
                return None;
            }
            lexical
        }
    };
    // `root="${root%/*}"` until it's empty: every ancestor but "/"
    let local = |start: &Path| -> Option<PathBuf> {
        start.ancestors().filter(|d| d.parent().is_some()).find_map(|d| [".perl-version", ".plenv-version"].iter().map(|n| d.join(n)).find(|f| f.exists()))
    };
    local(&dir).or_else(|| if dir == pwd { None } else { local(&pwd) }).or_else(|| {
        let global = ["version", "global", "default"].iter().map(|n| Path::new(root).join(n)).find(|f| f.exists());
        Some(global.unwrap_or_else(|| Path::new(root).join("version")))
    })
}

/// $PWD when it's the current directory, as a shell has it, else the physical one
fn logical_pwd() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    let pwd = std::env::var_os("PWD").map(PathBuf::from).filter(|p| p.is_absolute() && p.components().all(|c| matches!(c, std::path::Component::RootDir | std::path::Component::Normal(_))));
    Some(match pwd {
        Some(p) if same_dir(&p, &cwd) => p,
        _ => cwd,
    })
}

/// As words: no symlinks followed
fn lexical_normalize(p: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.parent().is_some() {
                    out.pop();
                }
            }
            Component::Prefix(_) => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }
    #[cfg(not(unix))]
    {
        a.canonicalize().ok().is_some_and(|x| b.canonicalize().ok() == Some(x))
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_normalize_as_cd_does() {
        let n = |p: &str| lexical_normalize(Path::new(p)).unwrap();
        assert_eq!(n("/w/base/here/../o"), Path::new("/w/base/o"));
        assert_eq!(n("/w/./a/../../b/"), Path::new("/b"));
        assert_eq!(n("/../a"), Path::new("/a"));
    }

    #[test]
    #[cfg(unix)]
    fn detect_refuses_what_isnt_perl() {
        let e = Perl::detect(Path::new("/bin/sh")).unwrap_err().to_string();
        assert_eq!(e, "/bin/sh failed to report its configuration: is it a perl?");
        let e = Perl::detect(Path::new("/bin/echo")).unwrap_err().to_string();
        assert_eq!(e, "/bin/echo failed to report its configuration: is it a perl?");
    }

    #[test]
    #[cfg(unix)]
    fn detect_cached_sees_a_wrappers_target_change() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testutil::TempDir::new("perl-wrapper");
        let target = dir.join("real-perl");
        let wrapper = dir.join("perl");
        let fake = |v: &str| {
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
        fake("5.040000000");
        assert_eq!(Perl::detect_cached_in(&wrapper, &cache).unwrap().version, "5.040000000");
        assert_eq!(Perl::detect_cached_in(&wrapper, &cache).unwrap().version, "5.040000000");
    }

    #[test]
    fn corelist_deprecation_is_the_target_perls() {
        // Switch is gone from the perl running the script: is_deprecated asked about that perl would say no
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
    fn corelist_leaves_out_extensions_not_built() {
        let run = |prelude: &str, args: &[&str]| {
            let out = Command::new("perl").arg("-e").arg(prelude).arg("-e").arg(CORELIST).args(args).env_remove("PERL5LIB").output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let has = |text: &str, m: &str| text.lines().any(|l| l.starts_with(&format!("{m}\t")));
        let fake = r#"our $KNOWN_EXT = "DB_File Hash/Util Fcntl"; our $BUILT_EXT = "Fcntl";"#;
        let text = run(fake, &[]);
        if !text.starts_with("KNOWN\t1") {
            return;
        }
        assert!(has(&run("", &[]), "Hash::Util::FieldHash"), "core, with Config's lists");
        assert!(!has(&text, "DB_File"), "not built: not core");
        assert!(!has(&text, "Hash::Util"));
        assert!(!has(&text, "Hash::Util::FieldHash"), "nor its submodules");
        assert!(has(&text, "Fcntl"), "built: core");
        let text = run(r#"our $KNOWN_EXT = "Hash/Util Hash/Util/FieldHash"; our $BUILT_EXT = "Hash/Util/FieldHash";"#, &[]);
        assert!(!has(&text, "Hash::Util"));
        assert!(has(&text, "Hash::Util::FieldHash"), "a built extension under one that isn't");
        assert!(has(&text, "strict"));
        assert!(!has(&run(fake, &["5.012+"]), "DB_File"));
        assert!(has(&run(fake, &["5.012"]), "DB_File"));
    }

    #[test]
    fn lacks_extension_is_a_known_extension_not_built() {
        let mut perl = Perl { path: "perl".into(), version: "5.036000".into(), archname: "x".into(), config: HashMap::new(), inc: vec![] };
        assert!(!perl.lacks_extension("DB_File"), "no lists: nothing is missing");
        perl.config.insert("known_extensions".into(), "DB_File Fcntl Hash/Util Hash/Util/FieldHash Compress-Raw-Zlib".into());
        perl.config.insert("extensions".into(), "Fcntl Hash/Util/FieldHash".into());
        assert!(perl.lacks_extension("DB_File"));
        assert!(perl.lacks_extension("DB_File::HASHINFO"), "a submodule");
        assert!(perl.lacks_extension("Compress::Raw::Zlib"));
        assert!(perl.lacks_extension("Hash::Util"));
        assert!(!perl.lacks_extension("Hash::Util::FieldHash"), "built, under one that isn't");
        assert!(!perl.lacks_extension("Fcntl"));
        assert!(!perl.lacks_extension("Carp"), "not an extension");
        assert!(first_core_satisfying(&perl, "DB_File", "99", "5.012").is_none(), "no later perl to suggest");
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
        assert!(checker.find_perl("Caravan::No::Such::Module", &inc, &[]).unwrap().is_none());
    }

    #[test]
    fn probe_stderr_keeps_a_perls_message() {
        assert_eq!(probe_stderr("Can't locate Nope.pm in @INC\nBEGIN failed--compilation aborted.\n"), ":\n  Can't locate Nope.pm in @INC\n  BEGIN failed--compilation aborted.");
        assert_eq!(probe_stderr("a\nb\n\nc\nd\n"), ":\n  a\n  b\n  c\n  ...");
        assert_eq!(probe_stderr(""), ": is it a perl?");
    }

    #[test]
    fn hidden_inc_takes_off_site_and_vendor() {
        let t = crate::testutil::TempDir::new("hidden-inc");
        let d = |s: &str| t.join(s).display().to_string();
        for (dir, file) in [("core", "strict.pm"), ("core", "Data/Dumper.pm"), ("extras", "DBI.pm"), ("vendor", "JSON.pm"), ("fedora", "Scalar/Util.pm")] {
            let f = t.join(dir).join(file);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "1;\n").unwrap();
        }
        let core: Vec<String> = ["strict", "Data::Dumper", "Scalar::Util"].map(String::from).to_vec();
        let perl = |cfg: &[(&str, String)], inc: &[String]| Perl {
            path: "/p/perl".into(),
            version: "5.034001".into(),
            archname: "darwin".into(),
            config: cfg.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            inc: inc.to_vec(),
        };
        let apple = perl(
            &[("privlibexp", d("core")), ("archlibexp", d("core")), ("sitelibexp", d("site")), ("sitearchexp", d("site/arch")), ("vendorlibexp", d("vendor")), ("vendorarchexp", d("vendor/arch")), ("extraslib", d("extras")), ("extrasarch", d("extras/arch"))],
            &[d("site/arch"), d("site"), d("vendor/arch"), d("vendor"), d("core"), d("extras/arch"), d("extras")],
        );
        assert_eq!(apple.hidden_inc(&core), vec![d("site/arch"), d("site"), d("vendor/arch"), d("vendor"), d("extras/arch"), d("extras")]);
        let same = perl(&[("privlibexp", d("core")), ("vendorlibexp", d("core")), ("sitelibexp", d("site"))], &[d("site"), d("core")]);
        assert_eq!(same.hidden_inc(&core), vec![d("site")]);
        let fedora = perl(&[("privlibexp", d("core")), ("vendorarchexp", d("fedora")), ("sitelibexp", d("site"))], &[d("site"), d("fedora"), d("core")]);
        assert_eq!(fedora.hidden_inc(&core), vec![d("site")]);
        for (dir, file) in [("vlib", "List/Util.pm"), ("varch", "auto/List/Util/Util.bundle")] {
            let f = t.join(dir).join(file);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "1;\n").unwrap();
        }
        let core: Vec<String> = ["strict", "List::Util"].map(String::from).to_vec();
        let split = perl(&[("privlibexp", d("core")), ("vendorlibexp", d("vlib")), ("vendorarchexp", d("varch")), ("sitelibexp", d("site"))], &[d("site"), d("varch"), d("vlib"), d("core")]);
        assert_eq!(split.hidden_inc(&core), vec![d("site")]);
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
        assert_eq!(e, "perl 5.8.9 (/p/perl) is too old for caravan: it needs perl 5.12 or newer (5.24 or newer is supported)");
        assert!(p("5.012005").check_minimum().is_ok());
    }

    fn found(version: Option<&str>, from_perl_lib: bool, deprecated: bool) -> Installed {
        Installed { version: version.map(String::from), file: "/perl/lib/Tiny.pm".into(), from_perl_lib, deprecated }
    }

    fn list(entries: &[(&str, Option<&str>)], deprecated: &[&str]) -> CoreList {
        CoreList {
            known: true,
            versions: entries.iter().map(|(m, v)| (m.to_string(), v.map(String::from))).collect(),
            deprecated: deprecated.iter().map(|m| m.to_string()).collect(),
            perl_version: "5.008001".into(),
        }
    }

    #[test]
    fn core_count_modes() {
        let v = |s: &str| CoreCount::Version(Some(s.into()));
        assert_eq!(found(Some("0.080"), true, false).count(), v("0.080"));
        let floor = list(&[("Tiny", Some("0.012")), ("Undef", None)], &[]);
        assert_eq!(core_count("Tiny", &floor, false), v("0.012"));
        assert_eq!(core_count("Undef", &floor, false), CoreCount::Version(None));
        assert_eq!(core_count("Other", &floor, false), CoreCount::Absent);
        assert_eq!(core_count("Other", &floor, true), CoreCount::Absent);
        assert_eq!(found(Some("0.080"), true, true).count().satisfying(), None);
        assert_eq!(core_count("Tiny", &floor, true), CoreCount::Deprecated(Some("0.012".into())));
        let dep = list(&[("Tiny", Some("0.012"))], &["Tiny"]);
        assert_eq!(core_count("Tiny", &dep, false), CoreCount::Deprecated(Some("0.012".into())));
        assert_eq!(found(Some("0.080"), false, true).count(), v("0.080"));
        assert_eq!(dep.satisfying(), HashMap::new());
        assert_eq!(floor.satisfying(), [("Tiny".to_string(), "0.012".to_string()), ("Undef".to_string(), String::new())].into());
    }
}
