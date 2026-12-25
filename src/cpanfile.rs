//! cpanfile (Module::CPANfile) loading.
//!
//! cpanfile is Perl code, so perl evaluates it, through a small shim that implements the
//! DSL with core modules only (PER-101: there was a native parser for the declarative form;
//! the cpanfile is read once per command, so perl's ~14ms isn't worth a second parser).

use crate::meta::{Feature, Prereqs};
use anyhow::{anyhow, bail, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleOptions {
    pub dist: Option<String>,
    pub mirror: Option<String>,
    pub url: Option<String>,
    pub git: Option<String>,
    pub git_ref: Option<String>,
    /// `dev => 1`: dev (TRIAL) releases count when looking it up
    pub dev: bool,
    /// `configure_args => 'LIBS=...'`: added to its Makefile.PL / Build.PL (PER-73)
    pub configure_args: Option<String>,
    /// `env => { NAME => 'value' }`: set for each of its build steps (PER-73)
    pub env: BTreeMap<String, String>,
}

impl ModuleOptions {
    /// A build made with these options is a different build: this names it in the artifact repository
    /// (`<PAUSEID>@<key>/Dist-1.0`) and install.json. None without build options.
    pub fn build_key(&self) -> Option<String> {
        if self.configure_args.is_none() && self.env.is_empty() {
            return None;
        }
        let json = serde_json::json!({"configure_args": self.configure_args, "env": self.env}).to_string();
        use sha2::Digest;
        let h = sha2::Sha256::digest(json.as_bytes());
        Some(h.iter().take(5).map(|b| format!("{b:02x}")).collect())
    }

    pub fn build_options_json(&self) -> serde_json::Value {
        serde_json::json!({"configure_args": self.configure_args, "env": self.env})
    }
}

#[derive(Clone, Debug, Default)]
pub struct CpanFile {
    pub prereqs: Prereqs,
    pub features: Vec<Feature>,
    pub options: BTreeMap<String, ModuleOptions>,
    pub mirrors: Vec<String>,
}

impl CpanFile {
    /// A cpanfile is Perl, so perl evaluates it (PER-101): `perl`, else the perl in PATH,
    /// through a shim that implements Module::CPANfile's DSL with core modules only.
    /// Evaluated once per process for each cpanfile and perl (`LOADED`): perl selection,
    /// the install and exec all read the same one.
    pub fn load(path: &Path, perl: Option<&Path>) -> Result<CpanFile> {
        if !path.is_file() {
            bail!("reading {}: no such file", path.display());
        }
        let Some(perl) = perl.map(Path::to_path_buf).or_else(|| crate::perl::which("perl")) else {
            bail!("reading {}: no perl to evaluate it", path.display());
        };
        let key = LoadKey::new(path, &perl);
        if let Some(k) = &key
            && let Some((_, cf)) = loaded().iter().find(|(l, _)| l == k)
        {
            return Ok(cf.clone());
        }
        let v = run_shim(path, &perl, &[]).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
        let mut cf = from_json(&v).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
        cf.absolute_urls(path)?;
        if let Some(k) = key {
            let mut l = loaded();
            l.retain(|(o, _)| o.path != k.path || o.perl != k.perl);
            l.push((k, cf.clone()));
        }
        Ok(cf)
    }

    /// Forget what `load` read from `path`: bead changed it (`bead add`/`remove`, or put it
    /// back), maybe within the same mtime tick and at the same size
    pub fn forget(path: &Path) {
        if let Ok(p) = std::fs::canonicalize(path) {
            loaded().retain(|(k, _)| k.path != p);
        }
    }

    /// The cpanfile's `requires 'perl'`, if it has one
    pub fn requires_perl(&self) -> Option<String> {
        self.prereqs.get("runtime", "requires")?.get("perl").cloned()
    }

    /// The cpanfile as perl on each of these OSes reads it: evaluated with `$^O` set to each
    /// (in one perl), so `if ($^O eq 'MSWin32') { ... }` and `osname` blocks follow it. An OS
    /// whose evaluation dies (the cpanfile loads a module only that OS has) is left out.
    pub fn load_for_os(path: &Path, perl: &Path, os: &[&str]) -> Result<Vec<(String, CpanFile)>> {
        if os.is_empty() {
            return Ok(vec![]);
        }
        let v = run_shim(path, perl, os).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
        let mut all = vec![];
        for o in os {
            if let Some(v) = v.get(*o) {
                let mut cf = from_json(v).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
                cf.absolute_urls(path)?;
                all.push((o.to_string(), cf));
            }
        }
        Ok(all)
    }

    /// Local `url`s made absolute against the directory of the cpanfile's real path, so a
    /// symlinked cpanfile reads `file:patches/x` next to the file it links to (as cpanm does)
    pub(crate) fn absolute_urls(&mut self, path: &Path) -> Result<()> {
        let dir = std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).ok().and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(dir) = dir {
            for (m, o) in self.options.iter_mut() {
                if let Some(u) = &o.url {
                    o.url = Some(local_url(u, &dir).map_err(|e| anyhow!("{}: {m}: {e}", path.display()))?);
                }
            }
        }
        Ok(())
    }

    /// Relative `file:` mirrors (`mirror 'file:darkpan'`, and a module's `mirror =>` option)
    /// made absolute against the directory of the cpanfile's real path, as `url`s are (real
    /// cpm reads them from the working directory; bead's cpm and project commands don't).
    pub(crate) fn absolute_mirrors(&mut self, path: &Path) -> Result<()> {
        let Some(dir) = std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).ok().and_then(|p| p.parent().map(Path::to_path_buf)) else {
            return Ok(());
        };
        let fix = |m: &mut String| -> Result<()> {
            if crate::http::file_url_path(m).is_some() {
                *m = local_url(m, &dir).map_err(|e| anyhow!("{}: mirror {m}: {e}", path.display()))?;
            }
            Ok(())
        };
        for m in self.mirrors.iter_mut() {
            fix(m)?;
        }
        for o in self.options.values_mut() {
            if let Some(m) = o.mirror.as_mut() {
                fix(m)?;
            }
        }
        Ok(())
    }

    /// The prereqs with these features' merged in, as Module::CPANfile's prereqs_with: a
    /// requirement a feature can't merge with (`== 1.00` and a feature's `>= 2`) is an error
    /// naming the module, both requirements and where each comes from.
    pub fn prereqs_with(&self, features: &[String]) -> Result<Prereqs> {
        self.prereqs.with_features(&self.features, features, "the cpanfile").map_err(|e| anyhow!(e))
    }

    pub fn options_for(&self, module: &str) -> Option<&ModuleOptions> {
        self.options.get(module)
    }
}

/// What a cpanfile `load` evaluated is good for: its real path, the perl that evaluated it
/// (device and inode, so `bin/perl`, `bin/perl5.34.1` and a link to either are one perl), and
/// the cpanfile's mtime and size then
#[derive(PartialEq, Eq)]
struct LoadKey {
    path: PathBuf,
    perl: (u64, u64),
    mtime: Option<std::time::SystemTime>,
    size: u64,
}

impl LoadKey {
    fn new(path: &Path, perl: &Path) -> Option<LoadKey> {
        use std::os::unix::fs::MetadataExt;
        let path = std::fs::canonicalize(path).ok()?;
        let m = std::fs::metadata(&path).ok()?;
        let p = std::fs::metadata(perl).ok()?;
        Some(LoadKey { path, perl: (p.dev(), p.ino()), mtime: m.modified().ok(), size: m.len() })
    }
}

static LOADED: std::sync::Mutex<Vec<(LoadKey, CpanFile)>> = std::sync::Mutex::new(Vec::new());

fn loaded() -> std::sync::MutexGuard<'static, Vec<(LoadKey, CpanFile)>> {
    LOADED.lock().unwrap_or_else(|e| e.into_inner())
}

/// A cpanfile `url` that's a local path, made absolute: `file:rel` (as URI::file reads it), a
/// plain path, or `file://rel` (what cpm reads from the working directory) are relative to the
/// cpanfile's directory; `file:/abs` and `file:///abs` are absolute. `file:` urls are
/// %-decoded as URI::file decodes them (crate::http::file_url_path). Every reader of the
/// cpanfile then gets `file:///abs`, %-encoded, whatever form it was written in. Other urls
/// stay as they are.
pub fn local_url(url: &str, dir: &Path) -> Result<String> {
    let has_scheme = url.split_once(':').is_some_and(|(s, _)| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
    let path = match crate::http::file_url_path(url) {
        Some(p) => p?,
        None if has_scheme => return Ok(url.to_string()),
        None => PathBuf::from(url),
    };
    let path = if path.is_absolute() { path } else { dir.join(path.strip_prefix("./").unwrap_or(&path)) };
    Ok(crate::http::file_url(&path))
}

const SHIM: &str = r#"
use strict;
use JSON::PP ();
# the cpanfile, then optionally OS names: evaluate it once per OS with $^O set to it
my($file, @os) = @ARGV;
my %r;
our($phase, $feature) = ('runtime', undef);
sub _add {
    my($ph, $rel, $mod, @rest) = @_;
    my $ver = @rest % 2 ? shift(@rest) : 0;
    $ver = sprintf "v%vd", $ver if ref \$ver eq 'VSTRING';   # requires 'A', v1.45.0
    my %opt = @rest;
    my $t = $feature ? $feature->{prereqs} : $r{prereqs};
    # a module declared again replaces the earlier line, as in Module::CPANfile
    $t->{$ph}{$rel}{$mod} = "$ver";
    $r{options}{$mod} = \%opt if %opt;
}
package Module::CPANfile::Environment;
no strict 'refs';
for my $rel (qw(requires recommends suggests conflicts)) {
    *{$rel} = sub { main::_add($phase, $rel, @_) };
}
*configure_requires = sub { main::_add('configure', 'requires', @_) };
*build_requires     = sub { main::_add('build', 'requires', @_) };
*test_requires      = sub { main::_add('test', 'requires', @_) };
*author_requires    = sub { main::_add('develop', 'requires', @_) };
# like CPAN::Meta::Prereqs, only the known phases (and x_*) count; the rest are dropped
*on = sub {
    my($p, $code) = @_;
    if (grep({ $_ eq $p } qw(configure build test runtime develop)) or $p =~ /^x_/) {
        local $phase = $p;
        return $code->();
    }
    # an unknown phase: evaluate it into a throwaway feature, so nothing is recorded
    my %opts = %{$r{options}};
    local $feature = { prereqs => {} };
    local $phase = $p;
    $code->();
    $r{options} = \%opts;
};
*feature = sub {
    my $code = pop; my($id, $desc) = @_;
    local $feature = { name => $id, description => (defined $desc ? $desc : $id), prereqs => {} };
    push @{$r{features}}, $feature;
    $code->();
};
*mirror = sub { push @{$r{mirrors}}, @_ };
*osname = sub { my $code = pop; $code->() if grep { $_ eq $^O } @_ };
package main;
my $code = do { open my $fh, "<", $file or die "$file: $!"; local $/; <$fh> };
sub run {
    %r = (prereqs => {}, features => [], options => {}, mirrors => []);
    my $ok = eval "package Module::CPANfile::Environment; no warnings; #line 1 \"$file\"\n$code; 1";
    return $ok ? +{%r} : undef;
}
my $json = JSON::PP->new->canonical;
if (@os) {
    # another OS's evaluation can fail here (it loads a module only that OS has): left out
    my %by;
    for my $os (@os) { local $^O = $os; my $r = run(); $by{$os} = $r if $r }
    print $json->encode(\%by);
} else {
    my $r = run() or die $@;
    print $json->encode($r);
}
"#;

fn run_shim(path: &Path, perl: &Path, os: &[&str]) -> Result<serde_json::Value> {
    let out = Command::new(perl).arg("-e").arg(SHIM).arg(path).args(os).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn from_json(v: &serde_json::Value) -> Result<CpanFile> {
    let mut cf = CpanFile::default();
    let prereqs_from = |v: &serde_json::Value| -> Result<Prereqs> {
        let mut p = Prereqs::default();
        if let Some(ph) = v.as_object() {
            for (phase, rels) in ph {
                for (rel, mods) in rels.as_object().into_iter().flatten() {
                    for (m, r) in mods.as_object().into_iter().flatten() {
                        // a version CPAN::Meta::Requirements can't read is an error, as it is
                        // when Module::CPANfile's prereqs are read
                        let r = r.as_str().unwrap_or("0");
                        crate::requirements::check_versions(r).and_then(|()| p.try_add(phase, rel, m, r)).map_err(|e| anyhow!("{m}: {e}"))?;
                    }
                }
            }
        }
        Ok(p)
    };
    cf.prereqs = prereqs_from(&v["prereqs"])?;
    for f in v["features"].as_array().into_iter().flatten() {
        cf.features.push(Feature {
            name: f["name"].as_str().unwrap_or("").into(),
            description: f["description"].as_str().unwrap_or("").into(),
            prereqs: prereqs_from(&f["prereqs"])?,
        });
    }
    for (m, o) in v["options"].as_object().into_iter().flatten() {
        let s = |k: &str| o.get(k).and_then(|x| x.as_str()).map(String::from);
        let env = o.get("env").and_then(|e| e.as_object()).map(|e| e.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).collect()).unwrap_or_default();
        cf.options.insert(
            m.clone(),
            ModuleOptions {
                dist: s("dist"),
                mirror: s("mirror"),
                url: s("url"),
                git: s("git"),
                git_ref: s("ref"),
                dev: o.get("dev").is_some_and(|x| x.as_str().map_or(x.as_i64().unwrap_or(0) != 0, |s| !s.is_empty() && s != "0")),
                configure_args: s("configure_args"),
                env,
            },
        );
    }
    cf.mirrors = v["mirrors"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    Ok(cf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// evaluate a cpanfile's text with the perl in PATH, as `load` does
    fn eval(text: &str) -> Result<CpanFile> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("bead-cf-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(&f, text).unwrap();
        let r = CpanFile::load(&f, None);
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    /// a command evaluates a cpanfile once: again only when it changes or bead forgets it
    #[test]
    fn load_once() {
        let dir = std::env::temp_dir().join(format!("bead-cf-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (f, count) = (dir.join("cpanfile"), dir.join("count"));
        let text = |m: &str| format!("BEGIN {{ open my $fh, '>>', '{}' or die; print $fh 'x'; close $fh }}\nrequires '{m}';\n", count.display());
        let evaluations = || std::fs::read_to_string(&count).map_or(0, |s| s.len());
        std::fs::write(&f, text("Foo")).unwrap();
        assert!(CpanFile::load(&f, None).unwrap().prereqs.get("runtime", "requires").unwrap().contains_key("Foo"));
        CpanFile::load(&f, None).unwrap();
        assert_eq!(evaluations(), 1, "evaluated once");
        // same size: bead's own edit says so
        std::fs::write(&f, text("Bar")).unwrap();
        CpanFile::forget(&f);
        assert!(CpanFile::load(&f, None).unwrap().prereqs.get("runtime", "requires").unwrap().contains_key("Bar"));
        assert_eq!(evaluations(), 2, "again after forget");
        std::fs::write(&f, text("Bazz")).unwrap();
        assert!(CpanFile::load(&f, None).unwrap().prereqs.get("runtime", "requires").unwrap().contains_key("Bazz"));
        assert_eq!(evaluations(), 3, "again when it changed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feature_conflicts() {
        let cf = eval(
            r#"
requires 'Foo', '== 1.00';
requires 'Bar', '>= 1';
on test => sub { requires 'Baz', '1.0' };
feature 'pg', 'PostgreSQL' => sub {
    requires 'Foo', '>= 2';
    requires 'Bar', '< 3';
};
feature 'narrow', 'Narrow' => sub { requires 'Bar', '< 2' };
feature 'a', 'A' => sub { on test => sub { requires 'Baz', '< 1.5' } };
feature 'b', 'B' => sub { on test => sub { requires 'Baz', '2' } };
"#,
        )
        .unwrap();
        let e = cf.prereqs_with(&["pg".into()]).unwrap_err().to_string();
        assert_eq!(e, "conflicting requirements for Foo: the cpanfile requires Foo == 1.00, and feature 'pg' requires Foo >= 2 (minimum 2 exceeds exact specification 1.00)");
        // ranges that narrow merge
        let p = cf.prereqs_with(&["narrow".into()]).unwrap();
        assert_eq!(p.get("runtime", "requires").unwrap()["Bar"], ">= 1, < 2");
        // where the merged one came from, and the phase
        let e = cf.prereqs_with(&["a".into(), "b".into()]).unwrap_err().to_string();
        assert_eq!(e, "conflicting requirements for Baz: the cpanfile and feature 'a' require Baz >= 1.0, < 1.5 on test, and feature 'b' requires Baz >= 2 on test (minimum 2 exceeds maximum 1.5)");
        assert!(cf.prereqs_with(&[]).is_ok());
    }

    #[test]
    fn unparsable_version_fails() {
        let e = eval("requires 'Foo', '>= 1.x';\n").unwrap_err().to_string();
        assert!(e.ends_with("cpanfile: Foo: invalid version '1.x' in requirement '>= 1.x'"), "{e}");
        let e = eval("feature 'f', 'F' => sub { requires 'Foo', '== ' };\n").unwrap_err().to_string();
        assert!(e.contains("Foo: no version after '=='"), "{e}");
    }

    #[test]
    fn local_url() {
        let d = std::path::Path::new("/proj");
        for (u, want) in [
            ("file:patches/x.tar.gz", "file:///proj/patches/x.tar.gz"),
            ("patches/x.tar.gz", "file:///proj/patches/x.tar.gz"),
            ("./patches/x.tar.gz", "file:///proj/patches/x.tar.gz"),
            ("file://patches/x.tar.gz", "file:///proj/patches/x.tar.gz"),
            ("file:/abs/x.tar.gz", "file:///abs/x.tar.gz"),
            ("file:///abs/x.tar.gz", "file:///abs/x.tar.gz"),
            ("/abs/x.tar.gz", "file:///abs/x.tar.gz"),
            ("https://example.com/x.tar.gz", "https://example.com/x.tar.gz"),
            ("file:patches/Foo%20Bar-1.0.tar.gz", "file:///proj/patches/Foo%20Bar-1.0.tar.gz"),
            ("file:///tmp/100%25/x", "file:///tmp/100%25/x"),
            ("file:///tmp/x%zz", "file:///tmp/x%25zz"),
            ("patches/a b.tar.gz", "file:///proj/patches/a%20b.tar.gz"),
        ] {
            assert_eq!(super::local_url(u, d).unwrap(), want, "{u}");
        }
        assert!(super::local_url("file:///a%2Fb.tar.gz", d).unwrap_err().to_string().contains("%2F"));
    }

    #[test]
    fn basic() {
        let cf = eval(
            r#"
# comment
requires 'Plack', '1.0';
requires "JSON";
requires 'DBI', '>= 1.0, < 2.0';
requires 'Moo', 2.004;
requires 'Foo', '1.0';
requires 'Foo', '0.5';
recommends 'JSON::XS';
on test => sub {
    requires 'Test::More', '0.98';
};
on 'develop' => sub { requires 'Perl::Critic' };
configure_requires 'Module::Build::Tiny';
feature 'sqlite', 'SQLite support' => sub {
    requires 'DBD::SQLite';
};
requires 'Cookie::Baker', dist => 'KAZEBURO/Cookie-Baker-0.08.tar.gz';
mirror 'https://cpan.metacpan.org';
if ($^O ne 'MSWin32') { requires 'IO::Pty' }
"#,
        )
        .unwrap();
        let rt = cf.prereqs.get("runtime", "requires").unwrap();
        assert_eq!(rt.get("Plack").unwrap(), "1.0");
        assert_eq!(rt.get("DBI").unwrap(), ">= 1.0, < 2.0");
        assert_eq!(rt.get("Moo").unwrap(), "2.004");
        assert!(rt.contains_key("IO::Pty"));
        assert_eq!(rt.get("Foo").unwrap(), "0.5", "the last line for a module wins, as in Module::CPANfile");
        assert_eq!(cf.prereqs.get("test", "requires").unwrap().get("Test::More").unwrap(), "0.98");
        assert!(cf.prereqs.get("develop", "requires").unwrap().contains_key("Perl::Critic"));
        assert!(cf.prereqs.get("configure", "requires").unwrap().contains_key("Module::Build::Tiny"));
        assert!(cf.prereqs.get("runtime", "recommends").unwrap().contains_key("JSON::XS"));
        assert_eq!(cf.features[0].name, "sqlite");
        assert_eq!(cf.features[0].description, "SQLite support");
        assert_eq!(cf.options["Cookie::Baker"].dist.as_deref(), Some("KAZEBURO/Cookie-Baker-0.08.tar.gz"));
        assert_eq!(cf.mirrors, vec!["https://cpan.metacpan.org"]);
    }

    #[test]
    fn for_os() {
        let dir = std::env::temp_dir().join(format!("bead-cf-os-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(
            &f,
            "requires 'Try::Tiny';\nif ($^O eq 'MSWin32') { requires 'Win32::Foo' }\nosname 'darwin', sub { requires 'Mac::Foo' };\nif ($^O eq 'linux') { require Linux::Only::Not::Installed }\n",
        )
        .unwrap();
        let perl = crate::perl::which("perl").unwrap();
        let r = CpanFile::load_for_os(&f, &perl, &["darwin", "linux", "MSWin32"]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = r.iter().map(|(o, _)| o.as_str()).collect();
        assert_eq!(names, ["darwin", "MSWin32"], "linux's evaluation dies, so it's left out");
        let rt = |i: usize| r[i].1.prereqs.get("runtime", "requires").unwrap().clone();
        assert!(rt(0).contains_key("Mac::Foo") && !rt(0).contains_key("Win32::Foo"));
        assert!(rt(1).contains_key("Win32::Foo") && !rt(1).contains_key("Mac::Foo"));
        assert!(rt(0).contains_key("Try::Tiny") && rt(1).contains_key("Try::Tiny"));
    }

    #[test]
    fn errors() {
        assert!(eval("requires 'Foo' 'bar';").is_err(), "a syntax error");
        assert!(CpanFile::load(Path::new("/nonexistent/cpanfile"), None).is_err());
    }

    #[test]
    fn build_options() {
        let cf = eval("requires 'DBD::mysql', '5.0',\n  configure_args => 'LIBS=\"-L/opt/lib\"',\n  env => { MYSQL_CONFIG => '/opt/bin/mysql_config', N => 2, };\nrequires 'Try::Tiny';\n").unwrap();
        let o = cf.options_for("DBD::mysql").unwrap();
        assert_eq!(o.configure_args.as_deref(), Some("LIBS=\"-L/opt/lib\""));
        assert_eq!(o.env.get("MYSQL_CONFIG").map(String::as_str), Some("/opt/bin/mysql_config"));
        assert_eq!(o.env.get("N").map(String::as_str), Some("2"));
        assert!(o.build_key().is_some());
        assert!(cf.options_for("Try::Tiny").is_none());
    }

    #[test]
    fn mirror_as_an_option_key() {
        let cf = eval("requires 'Cookie::Baker',\n  dist => \"KAZEBURO/Cookie-Baker-0.08.tar.gz\",\n  mirror => \"http://www.cpan.org/\";\nrequires 'Try::Tiny';\n").unwrap();
        let o = cf.options_for("Cookie::Baker").unwrap();
        assert_eq!(o.dist.as_deref(), Some("KAZEBURO/Cookie-Baker-0.08.tar.gz"));
        assert_eq!(o.mirror.as_deref(), Some("http://www.cpan.org/"));
        assert!(cf.prereqs_with(&[]).unwrap().get("runtime", "requires").unwrap().contains_key("Try::Tiny"));
    }
}
