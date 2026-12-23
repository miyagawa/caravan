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
    "sitearchexp", "installbin", "installscript", "installman1dir", "installman3dir", "make", "perlpath", "startperl", "osname",
];

impl Perl {
    pub fn find(explicit: Option<&str>) -> Result<Perl> {
        crate::trace::mark(|| "detecting perl".into());
        let _t = TraceDone("perl detected");
        let path = match explicit {
            Some(p) => PathBuf::from(p),
            None => which("perl").ok_or_else(|| anyhow!("perl not found in PATH"))?,
        };
        // a plenv shim is a shell script that costs ~50ms per run: resolve it as plenv would
        let path = resolve_plenv_shim(&path).unwrap_or(path);
        crate::trace::mark(|| format!("perl is {}", path.display()));
        Perl::detect_cached(&path)
    }

    /// `detect`, cached in <cache>/perl/ by the binary's path, size and mtime and the
    /// environment that changes @INC.
    pub fn detect_cached(path: &Path) -> Result<Perl> {
        let key = (|| {
            let m = std::fs::metadata(path).ok()?;
            let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
            let env = ["PERL5LIB", "PERLLIB", "PERL5OPT", "PERL_USE_UNSAFE_INC"].map(|v| std::env::var(v).unwrap_or_default()).join("\x01");
            let mut h = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(&(path, m.len(), mtime, env), &mut h);
            Some(format!("{:016x}", std::hash::Hasher::finish(&h)))
        })();
        let file = key.map(|k| crate::cache_dir().join("perl").join(format!("{k}.json")));
        if let Some(f) = &file
            && let Ok(text) = std::fs::read_to_string(f)
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(p) = Perl::from_json(&v)
        {
            return Ok(p);
        }
        let p = Perl::detect(path)?;
        if let Some(f) = &file
            && let Some(dir) = f.parent()
            && std::fs::create_dir_all(dir).is_ok()
        {
            let tmp = f.with_extension(format!("tmp.{}", std::process::id()));
            if std::fs::write(&tmp, p.to_json().to_string()).is_ok() {
                let _ = std::fs::rename(&tmp, f);
            }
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
            .stderr(Stdio::inherit())
            .output()
            .with_context(|| format!("running {}", path.display()))?;
        if !out.status.success() {
            bail!("{} failed to report its configuration", path.display());
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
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
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// A perl process that looks up installed modules. One per run; queries are serialized.
pub struct ModuleChecker {
    proc: Mutex<HelperProc>,
}

impl ModuleChecker {
    pub fn spawn(perl: &Perl) -> Result<ModuleChecker> {
        crate::trace::PERL_SPAWNS.add(1);
        crate::trace::mark(|| "module checker spawned".into());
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
        Ok(ModuleChecker { proc: Mutex::new(HelperProc { _child: child, stdin, stdout }) })
    }

    pub fn find(&self, module: &str, inc: &[String], perl_lib: &[String]) -> Result<Option<Installed>> {
        crate::trace::HELPER_QUERIES.add(1);
        let mut p = self.proc.lock().unwrap();
        let line = format!("{}\t{}\t{}\n", module, perl_lib.join("\x01"), inc.join("\t"));
        p.stdin.write_all(line.as_bytes())?;
        p.stdin.flush()?;
        let mut resp = String::new();
        p.stdout.read_line(&mut resp)?;
        let resp = resp.trim_end_matches('\n');
        if resp == "NOTFOUND" || resp.is_empty() {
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
