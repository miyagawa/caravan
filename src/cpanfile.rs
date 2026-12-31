//! cpanfile (Module::CPANfile) loading.
//!
//! cpanfile is Perl code, so perl evaluates it, through a small shim that implements the
//! DSL with core modules only: the cpanfile is read once per command, so perl's ~14ms isn't
//! worth a parser in Rust for the declarative form.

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
    /// `path => 'vendor/Foo-1.0.tar.gz'` or `path => '../foo'`, as the cpanfile spells it: a local
    /// archive or directory, relative to the directory of the cpanfile's real path. `load` puts
    /// the file URL it names in `url`, so it builds as a local `url` does
    pub path: Option<String>,
    pub git: Option<String>,
    pub git_ref: Option<String>,
    /// `dev => 1`: dev (TRIAL) releases count when looking it up
    pub dev: bool,
    /// `configure_args => 'LIBS=...'`: added to its Makefile.PL / Build.PL
    pub configure_args: Option<String>,
    /// `env => { NAME => 'value' }`: set for each of its build steps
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

/// Why a project can't take its cpanfile from a pipe (`--cpanfile <(...)`): its snapshot and
/// state go next to the cpanfile
pub const NOT_A_FILE: &str = "it isn't a regular file (a pipe?). A project's cpanfile has to be a file: its cpanfile.snapshot goes next to it. To install a cpanfile's requirements without a project, use `caravan cpm install --cpanfile` or `caravan cpanm --installdeps --cpanfile`";

#[derive(Clone, Debug, Default)]
pub struct CpanFile {
    pub prereqs: Prereqs,
    pub features: Vec<Feature>,
    pub options: BTreeMap<String, ModuleOptions>,
    pub mirrors: Vec<String>,
    /// The requirements of the `osname` blocks for other platforms, with the names each
    /// block gives: what the cpanfile requires elsewhere, whatever the platform
    pub elsewhere: Vec<(Vec<String>, Prereqs)>,
}

impl CpanFile {
    /// A cpanfile is Perl, so perl evaluates it: `perl`, else the perl in PATH (past a plenv
    /// shim, as plenv would pick, like the other perl lookups), through a shim that
    /// implements Module::CPANfile's DSL with core modules only.
    /// Evaluated once per process for each cpanfile and perl (`LOADED`): perl selection,
    /// the install and exec all read the same one.
    pub fn load(path: &Path, perl: Option<&Path>) -> Result<CpanFile> {
        if !path.exists() {
            bail!("reading {}: no such file", path.display());
        }
        let Some(perl) = perl.map(Path::to_path_buf).or_else(|| crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p))) else {
            bail!("reading {}: no perl to evaluate it", path.display());
        };
        if !path.is_file() {
            return load_stream(path, &perl);
        }
        let key = LoadKey::new(path, &perl);
        if let Some(k) = &key
            && let Some((_, cf)) = loaded().iter().find(|(l, _)| l == k)
        {
            return Ok(cf.clone());
        }
        let v = run_shim(path, &perl, &[]).map_err(|e| eval_error(path, e))?;
        let mut cf = from_json(&v).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
        cf.absolute_urls(path)?;
        if let Some(k) = key {
            let mut l = loaded();
            l.retain(|(o, _)| o.path != k.path || o.perl != k.perl);
            l.push((k, cf.clone()));
        }
        Ok(cf)
    }

    /// Forget what `load` read from `path`: caravan changed it (`caravan add`/`remove`, or put it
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
        let v = run_shim(path, perl, os).map_err(|e| eval_error(path, e))?;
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
        if let Some(dir) = base_dir(path) {
            for (m, o) in self.options.iter_mut() {
                if let Some(p) = &o.path {
                    let p = PathBuf::from(p);
                    o.url = Some(crate::http::file_url(&if p.is_absolute() { p } else { dir.join(p.strip_prefix("./").unwrap_or(&p)) }));
                } else if let Some(u) = &o.url {
                    o.url = Some(local_url(u, &dir).map_err(|e| anyhow!("{}: {m}: {e}", path.display()))?);
                }
            }
        }
        Ok(())
    }

    /// Relative `file:` mirrors (`mirror 'file:darkpan'`, and a module's `mirror =>` option)
    /// made absolute against the directory of the cpanfile's real path, as `url`s are (real
    /// cpm reads them from the working directory; caravan's cpm and project commands don't).
    pub(crate) fn absolute_mirrors(&mut self, path: &Path) -> Result<()> {
        let Some(dir) = base_dir(path) else {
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

/// A cpanfile's evaluation that died, as an error naming the file. A
/// `require 'URI';` perl couldn't load (a typo for `requires`) is said as one, not with
/// perl's @INC
fn eval_error(path: &Path, e: anyhow::Error) -> anyhow::Error {
    let msg = e.to_string();
    if let Some(hint) = std::fs::read_to_string(path).ok().and_then(|text| require_typo(&shown_path(path), &path.display().to_string(), &text, &msg))
    {
        return anyhow!("{hint}");
    }
    anyhow!("{}: {}", path.display(), msg)
}

/// A path as an error shows it: relative to the working directory when it's under it
fn shown_path(path: &Path) -> String {
    let rel = std::env::current_dir().ok().and_then(|d| path.strip_prefix(d).ok().map(Path::to_path_buf));
    rel.filter(|r| !r.as_os_str().is_empty()).unwrap_or_else(|| path.to_path_buf()).display().to_string()
}

/// For perl's "Can't locate X in @INC ... at FILE line N." from the cpanfile `file` (as perl
/// names it), whose line N is `require 'X';` with X a module name: that it's likely
/// `requires` mistyped. Not for `require 'lib.pl'` or `require Foo::Bar` (a bareword loads a
/// file; perl names that Foo/Bar.pm), whose own message is perl's.
fn require_typo(name: &str, file: &str, text: &str, msg: &str) -> Option<String> {
    let missing = msg.strip_prefix("Can't locate ")?.split(" in @INC").next()?;
    let at = msg.rfind(" line ")?;
    if !msg[..at].ends_with(&format!(" at {file}")) {
        return None;
    }
    let n: usize = msg[at + " line ".len()..].trim_end().trim_end_matches('.').parse().ok()?;
    let line = text.lines().nth(n.checked_sub(1)?)?.trim();
    let stmt = line.split(';').next().unwrap_or(line).trim_end();
    let arg = stmt.strip_prefix("require")?.trim_start().trim_start_matches('(').trim_end_matches(')').trim();
    let quoted = arg.strip_prefix('\'').and_then(|a| a.strip_suffix('\'')).or_else(|| arg.strip_prefix('"').and_then(|a| a.strip_suffix('"')))?;
    (quoted == missing && crate::module_name::is_package(quoted)).then(|| format!("{name} line {n}: `{stmt}`: did you mean `requires`?"))
}

/// A cpanfile that isn't a regular file (`--cpanfile <(curl ...)`, a pipe), as cpm and
/// cpanm read one: what it holds is read once, evaluated from a copy in the temp directory,
/// and kept for the rest of the run, as a pipe can't be read again. Its local `url`s and
/// `file:` mirrors are relative to the working directory, as it has no directory of its own.
fn load_stream(path: &Path, perl: &Path) -> Result<CpanFile> {
    static STREAMS: std::sync::Mutex<Vec<(PathBuf, PathBuf, CpanFile)>> = std::sync::Mutex::new(Vec::new());
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, cf)) = streams.iter().find(|(p, pl, _)| p == path && pl == perl) {
        return Ok(cf.clone());
    }
    let text = std::fs::read(path).map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
    let dir = std::env::temp_dir().join(format!("caravan-cpanfile-{}-{}", std::process::id(), streams.len()));
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join("cpanfile");
    let res = std::fs::write(&copy, &text).map_err(anyhow::Error::from).and_then(|()| run_shim(&copy, perl, &[]));
    let _ = std::fs::remove_dir_all(&dir);
    let v = res.map_err(|e| anyhow!("{}: {}", path.display(), e))?;
    let mut cf = from_json(&v).map_err(|e| anyhow!("{}: {}", path.display(), e))?;
    cf.absolute_urls(path)?;
    streams.push((path.to_path_buf(), perl.to_path_buf(), cf.clone()));
    Ok(cf)
}

/// The directory a cpanfile's relative `file:` urls are read from: that of its real path, or
/// the working directory for one that isn't a regular file (a pipe)
fn base_dir(path: &Path) -> Option<PathBuf> {
    if path.exists() && !path.is_file() {
        return std::env::current_dir().ok();
    }
    std::fs::canonicalize(path).or_else(|_| std::path::absolute(path)).ok().and_then(|p| p.parent().map(Path::to_path_buf))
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
        let path = std::fs::canonicalize(path).ok()?;
        let m = std::fs::metadata(&path).ok()?;
        Some(LoadKey { path, perl: crate::platform::file_id(perl)?, mtime: m.modified().ok(), size: m.len() })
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

/// A path as a cpanfile's `path =>` writes it: `/` between its parts on every OS
pub fn slash_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() }
}

const SHIM: &str = r#"
use strict;
use JSON::PP ();
# the cpanfile, then optionally OS names: evaluate it once per OS with $^O set to it.
# --lines first: where each declaration and top-level `on` is, for caravan add/remove
my $lines = @ARGV && $ARGV[0] eq '--lines' ? shift @ARGV : 0;
my($file, @os) = @ARGV;
my %r;
our($phase, $feature, $in_on, $mirror_block, $scoped, $in_osname) = ('runtime', undef, 0, undef, 0, 0);
our(@decls, @ons);
my $canon = JSON::PP->new->canonical->allow_nonref;
# a URL as an error says it: without a password or token in it
sub _shown { my $v = shift; $v =~ s{^([A-Za-z][A-Za-z0-9+.-]*://)[^/\@]*\@}{$1***\@}; $v }
# " at FILE line N.\n" of the DSL call `$depth` frames up, as perl ends its own messages
sub _at { my(undef, $f, $l) = caller($_[0] + 1); " at $f line $l.\n" }
my @SOURCES = qw(dist url git path);
sub _add {
    my($ph, $rel, $mod, @rest) = @_;
    my $ver = @rest % 2 ? shift(@rest) : 0;
    $ver = sprintf "v%vd", $ver if ref \$ver eq 'VSTRING';   # requires 'A', v1.45.0
    my %opt = @rest;
    my(undef, $f, $l) = caller(1);
    my $at = _at(1);
    if (defined $mirror_block) {
        die "$mod: mirror => '" . _shown($opt{mirror}) . "' inside the block of mirror '" . _shown($mirror_block) . "'$at" if exists $opt{mirror} && $opt{mirror} ne $mirror_block;
        $opt{mirror} = $mirror_block;
    }
    my @src = grep { exists $opt{$_} } @SOURCES;
    die "$mod: " . join(' and ', @src) . " both name its source: give only one of dist, url, git and path$at" if @src > 1;
    die "$mod: ref is given only with git$at" if exists $opt{ref} && !exists $opt{git};
    die "$mod: mirror can't be given with $src[0]" . (defined $mirror_block ? " (it's in a mirror block)" : '') . $at if exists $opt{mirror} && @src && $src[0] ne 'dist';
    if (exists $opt{path}) {
        my $p = $opt{path};
        die "$mod: path => needs a path$at" unless defined $p && !ref $p && $p ne '';
        die "$mod: path => '" . _shown($p) . "' is a path, not a URL$at" if $p =~ m{^[A-Za-z][A-Za-z0-9+.-]+:};
    }
    my $t = $feature ? $feature->{prereqs} : $r{prereqs};
    # a module declared again replaces the earlier version, as in Module::CPANfile
    $t->{$ph}{$rel}{$mod} = "$ver";
    if (%opt) {
        # a module's options are the same for every declaration of it: one that gives an
        # option gives it for all, and two that give it differently are an error
        my %have = %{$r{options}{$mod} || {}};
        my %where = %{$r{option_at}{$mod} || {}};
        my $here = "$f line $l";
        my $source = sub { my $o = shift; +{ map { exists $o->{$_} ? ($_ => $o->{$_}) : () } @SOURCES, 'ref' } };
        if (@src) {
            my($old) = grep { exists $have{$_} } @SOURCES;
            if (!$old) {
                my $mine = $source->(\%opt);
                %have = (%have, %$mine);
                $where{$_} = $here for keys %$mine;
            } elsif ($canon->encode($source->(\%opt)) ne $canon->encode($source->(\%have))) {
                my $say = sub { my $o = shift; join ', ', map { exists $o->{$_} ? "$_ => '" . _shown($o->{$_}) . "'" : () } @SOURCES, 'ref' };
                die "$mod: " . $say->(\%opt) . " here, and " . $say->(\%have) . " at $where{$old}: a module has one source$at";
            }
        }
        for my $k (grep { my $k = $_; !grep { $_ eq $k } @SOURCES, 'ref' } sort keys %opt) {
            if (!exists $have{$k}) {
                ($have{$k}, $where{$k}) = ($opt{$k}, $here);
            } elsif ($canon->encode($have{$k}) ne $canon->encode($opt{$k})) {
                die "$mod: $k => here isn't the $k => at $where{$k}: a module's options are the same in every requirement on it$at";
            }
        }
        my($with) = grep { exists $have{$_} } qw(url git path);
        if ($with && exists $have{mirror}) {
            die "$mod: mirror => (at $where{mirror}) and $with => (at $where{$with}) can't both be given$at";
        }
        $r{options}{$mod} = \%have;
        $r{option_at}{$mod} = \%where;
    }
    if ($lines) {
        push @decls, { file => $f, line => $l, phase => $ph, rel => $rel, module => $mod, in_on => $in_on ? 1 : 0, scoped => $scoped ? 1 : 0, feature => $feature ? (defined $feature->{name} ? $feature->{name} : '') : undef };
    }
}
package Module::CPANfile::Environment;
{
no strict 'refs';
for my $rel (qw(requires recommends suggests conflicts)) {
    *{$rel} = sub { main::_add($phase, $rel, @_) };
}
}
*configure_requires = sub { main::_add('configure', 'requires', @_) };
*build_requires     = sub { main::_add('build', 'requires', @_) };
*test_requires      = sub { main::_add('test', 'requires', @_) };
*author_requires    = sub { main::_add('develop', 'requires', @_) };
# like CPAN::Meta::Prereqs, only the known phases (and x_*) count; the rest are dropped
*on = sub {
    my($p, $code) = @_;
    if ($lines && !$feature && !$in_on && !$scoped) {
        my(undef, $f, $l) = caller(0);
        push @ons, { file => $f, line => $l, phase => $p };
    }
    local $in_on = 1;
    if (grep({ $_ eq $p } qw(configure build test runtime develop)) or $p =~ /^x_/) {
        local $phase = $p;
        return $code->();
    }
    # an unknown phase: evaluate it into a throwaway feature, with options of its own, so
    # nothing is recorded
    local $r{options} = {};
    local $r{option_at} = {};
    local $feature = { prereqs => {}, dropped => 1 };
    local $phase = $p;
    $code->();
};
# as Module::CPANfile: `feature 'id', 'Description' => sub {...}` or `feature 'id' => sub {...}`;
# a feature declared again is the same feature, with the later description
*feature = sub {
    my($id, $desc, $code) = @_;
    if (@_ == 2 && ref $desc eq 'CODE') { $code = $desc; $desc = $id }
    unless (ref $desc eq '' && ref $code eq 'CODE') {
        die "Usage: feature 'identifier', 'Description' => sub { ... }" . main::_at(0);
    }
    die "feature can't be declared inside an osname block: write osname inside the feature" . main::_at(0) if $in_osname;
    die "feature can't be declared inside a mirror block: give the requirements the mirror option" . main::_at(0) if defined $mirror_block;
    my($f) = grep { $_->{name} eq $id } @{$r{features}};
    push @{$r{features}}, $f = { name => $id, prereqs => {} } unless $f;
    $f->{description} = defined $desc ? $desc : $id;
    local $feature = $f;
    $code->();
};
# `mirror $url`, for every requirement, or `mirror $url => sub {...}`, for those in the block
*mirror = sub {
    my($url, @rest) = @_;
    die "mirror needs a URL" . main::_at(0) unless defined $url && !ref $url && $url ne '';
    # it applies to every requirement (or those in its block), so it's written at the top level
    die "mirror can be used only at the top level of a cpanfile" . main::_at(0) if $in_on || $feature || $scoped;
    if (@rest == 1 && ref $rest[0] eq 'CODE') {
        local $mirror_block = $url;
        local $scoped = 1;
        return $rest[0]->();
    }
    die "mirror takes one URL: write one mirror line for each" . main::_at(0) if @rest;
    push @{$r{mirrors}}, $url;
};
# `osname 'NAME' => sub {...}` or `osname ['NAME', ...] => sub {...}`: the block is this
# platform's when $^O is one of the names, or, when every name starts with `!`, none of them
*osname = sub {
    my $at = main::_at(0);
    die "osname takes a name or an array reference of names, and a code reference: osname [ 'darwin', 'freebsd' ] => sub { ... }$at"
        unless @_ == 2 && ref $_[1] eq 'CODE' && (ref $_[0] eq '' || ref $_[0] eq 'ARRAY');
    die "osname can't be used inside another osname block: give the platforms in one$at" if $in_osname;
    my($names, $code) = @_;
    my @n = ref $names ? @$names : ($names);
    die "osname needs a platform name$at" if !@n || grep { !defined || ref || $_ eq '' || $_ eq '!' } @n;
    my $not = grep { /^!/ } @n;
    die "osname [ " . join(', ', map { "'$_'" } @n) . " ]: names with and without ! can't be mixed$at" if $not && $not != @n;
    my $here = $not ? !grep({ substr($_, 1) eq $^O } @n) : grep({ $_ eq $^O } @n);
    local $scoped = 1;
    local $in_osname = 1;
    return $code->() if $here;
    # another platform's block: run into a feature of its own, so its mistakes are found on
    # every platform (as Module::CPANfile, which reads every block, finds them) and its
    # requirements aren't this platform's. They're recorded apart, as what another platform
    # requires. Its options are recorded as usual: a module has one source on every
    # platform, so a source given there applies here too, and a different one is an error.
    my $dropped = $feature && $feature->{dropped};
    local $feature = { prereqs => {}, dropped => $dropped };
    $code->();
    push @{$r{elsewhere}}, { osname => [@n], prereqs => $feature->{prereqs} } unless $dropped;
    return;
};
package main;
# the result goes to the shim's own stdout, saved here; the cpanfile's prints go to stderr
open my $result, ">&", \*STDOUT or die "stdout: $!";
open STDOUT, ">&", \*STDERR or die "stderr: $!";
my $json = JSON::PP->new->canonical;
my $code = do { open my $fh, "<", $file or do { print $result $json->encode({ error => "$!" }); exit 0 }; local $/; <$fh> };
# evaluated as Module::CPANfile::Environment->parse does: `# line 1` on a line of its own, so
# errors name the file and line, and the code ends in a newline, so a last comment without
# one (or __END__) ends there; it failed when $@ is set, whatever the code returned
sub run {
    %r = (prereqs => {}, features => [], options => {}, option_at => {}, mirrors => [], elsewhere => []);
    @decls = @ons = ();
    my $err;
    {
        local $@;
        eval "package Module::CPANfile::Environment;\nno warnings;\n# line 1 \"$file\"\n$code;\n";
        $err = $@;
    }
    my %out = %r;
    delete $out{option_at};
    return $err ? (undef, $err) : (\%out);
}
if ($lines) {
    # this OS's, then (where they evaluate) the others' caravan knows, so a removal finds the
    # lines of every OS's branch
    my %by;
    my $current = $^O;
    {
        my($r, $err) = run();
        if (!$r) { print $result $json->encode({ error => $err }); exit 0 }
        $by{$current} = { decls => [@decls], ons => [@ons] };
    }
    local $SIG{__WARN__} = sub {};
    for my $os (grep { $_ ne $current } qw(linux darwin MSWin32 freebsd)) {
        local $^O = $os;
        my($r) = run();
        $by{$os} = { decls => [@decls], ons => [@ons] } if $r;
    }
    print $result $json->encode({ current => $current, by_os => \%by });
} elsif (@os) {
    # another OS's evaluation can fail here (it loads a module only that OS has): left out.
    # Its warnings were the cpanfile's own evaluation's too, so they're said once, there
    my %by;
    local $SIG{__WARN__} = sub {};
    for my $os (@os) { local $^O = $os; my($r) = run(); $by{$os} = $r if $r }
    print $result $json->encode(\%by);
} else {
    my($r, $err) = run();
    print $result $json->encode($r || { error => $err });
}
"#;

/// The shim's JSON on its stdout; the cpanfile's own output (`print`, `warn`) on stderr, passed
/// through. An evaluation that dies comes back as `{"error": ...}`.
fn run_shim(path: &Path, perl: &Path, os: &[&str]) -> Result<serde_json::Value> {
    run_shim_with(path, perl, os, false)
}

/// Where the cpanfile declares what (`caravan add`/`remove`, cpanfile_edit): the shim's
/// `--lines` mode. `{"current": OS, "by_os": {OS: {"decls": [...], "ons": [...]}}}`: each
/// requires/recommends/suggests/conflicts call's file, line, phase, relationship, module,
/// feature (null outside one) and whether it's inside an `on` block; each top-level `on`'s
/// file, line and phase. This perl's OS first, then the other OSes that evaluate.
pub fn declaration_lines(path: &Path, perl: &Path) -> Result<serde_json::Value> {
    run_shim_with(path, perl, &[], true).map_err(|e| anyhow!("{}: {}", path.display(), e))
}

fn run_shim_with(path: &Path, perl: &Path, os: &[&str], lines: bool) -> Result<serde_json::Value> {
    let out = Command::new(perl).arg("-e").arg(SHIM).arg("--").args(lines.then_some("--lines")).arg(path).args(os).stderr(std::process::Stdio::inherit()).output()?;
    if !out.status.success() || out.stdout.is_empty() {
        bail!("evaluating it with {} failed ({})", perl.display(), out.status);
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        bail!("{}", e.trim_end());
    }
    Ok(v)
}

pub(crate) fn from_json(v: &serde_json::Value) -> Result<CpanFile> {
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
                path: s("path"),
                git: s("git"),
                git_ref: s("ref"),
                dev: o.get("dev").is_some_and(|x| x.as_str().map_or(x.as_i64().unwrap_or(0) != 0, |s| !s.is_empty() && s != "0")),
                configure_args: s("configure_args"),
                env,
            },
        );
    }
    for b in v["elsewhere"].as_array().into_iter().flatten() {
        let names = b["osname"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
        cf.elsewhere.push((names, prereqs_from(&b["prereqs"])?));
    }
    cf.mirrors = v["mirrors"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    Ok(cf)
}

#[cfg(test)]
mod tests {
    #[test]
    fn require_typo_is_said_as_one() {
        let t = |text: &str, msg: &str| super::require_typo("cpanfile", "/p/cpanfile", text, msg);
        let text = "requires 'Try::Tiny';\n  require 'URI';\n";
        let msg = "Can't locate URI in @INC (@INC contains: /a /b) at /p/cpanfile line 2.";
        assert_eq!(t(text, msg).as_deref(), Some("cpanfile line 2: `require 'URI'`: did you mean `requires`?"));
        assert_eq!(t("\nrequire(\"Foo::Bar\");\n", "Can't locate Foo::Bar in @INC (@INC contains: /a) at /p/cpanfile line 2.").as_deref(), Some("cpanfile line 2: `require(\"Foo::Bar\")`: did you mean `requires`?"));
        // another statement on that line, another error, or another file: perl's message
        assert_eq!(t("requires 'X';\nuse Foo;\n", msg), None);
        assert_eq!(t(text, "syntax error at /p/cpanfile line 2."), None);
        assert_eq!(t(text, "Can't locate URI in @INC (@INC contains: /a) at /p/helpers.pl line 2."), None);
        // a file it loads, or a bareword's: perl's message is the one to read
        assert_eq!(t("\nrequire 'helpers.pl';\n", "Can't locate helpers.pl in @INC (@INC contains: /a) at /p/cpanfile line 2."), None);
        assert_eq!(t("\nrequire Foo::Bar;\n", "Can't locate Foo/Bar.pm in @INC (you may need to install the Foo::Bar module) (@INC contains: /a) at /p/cpanfile line 2."), None);
        // the module it names is there, and something it loads isn't
        assert_eq!(t("\nrequire 'Foo';\n", "Can't locate Bar.pm in @INC (@INC contains: /a) at /p/cpanfile line 2."), None);
    }

    use super::*;

    /// evaluate a cpanfile's text with the perl in PATH, as `load` does
    fn eval(text: &str) -> Result<CpanFile> {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("caravan-cf-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(&f, text).unwrap();
        let r = CpanFile::load(&f, None);
        let _ = std::fs::remove_dir_all(&dir);
        r
    }

    /// a command evaluates a cpanfile once: again only when it changes or caravan forgets it
    #[test]
    fn load_once() {
        let dir = std::env::temp_dir().join(format!("caravan-cf-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (f, count) = (dir.join("cpanfile"), dir.join("count"));
        let text = |m: &str| format!("BEGIN {{ open my $fh, '>>', '{}' or die; print $fh 'x'; close $fh }}\nrequires '{m}';\n", count.display());
        let evaluations = || std::fs::read_to_string(&count).map_or(0, |s| s.len());
        std::fs::write(&f, text("Foo")).unwrap();
        assert!(CpanFile::load(&f, None).unwrap().prereqs.get("runtime", "requires").unwrap().contains_key("Foo"));
        CpanFile::load(&f, None).unwrap();
        assert_eq!(evaluations(), 1, "evaluated once");
        // same size: caravan's own edit says so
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
        assert_eq!(rt.contains_key("IO::Pty"), std::env::consts::OS != "windows", "an `if ($^O ...)` is this perl's");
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
        let dir = std::env::temp_dir().join(format!("caravan-cf-os-{}", std::process::id()));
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

    /// read as Module::CPANfile reads it
    #[test]
    fn as_module_cpanfile_reads_it() {
        let rt = |cf: &CpanFile| cf.prereqs.get("runtime", "requires").map(|r| r.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        // a last comment without a newline, and __END__
        assert_eq!(rt(&eval("requires 'Try::Tiny';\n# vim: ft=perl").unwrap()), ["Try::Tiny"]);
        assert_eq!(rt(&eval("requires 'Try::Tiny';\n__END__\nrequires 'Not::This';\n").unwrap()), ["Try::Tiny"]);
        // a cpanfile that prints, and one whose last statement is false
        assert_eq!(rt(&eval("print \"debug\\n\";\nrequires 'Try::Tiny';\nprint STDOUT \"{}\";\n").unwrap()), ["Try::Tiny"]);
        assert_eq!(rt(&eval("requires 'Try::Tiny';\n0\n").unwrap()), ["Try::Tiny"]);
        // errors name the file and its line
        let e = eval("requires 'A';\n\nrequires 'Foo' 'bar';\n").unwrap_err().to_string();
        assert!(e.contains("cpanfile line 3") && !e.contains("(eval"), "{e}");
        let e = eval("requires 'A';\ndie \"nope\\n\";\n").unwrap_err().to_string();
        assert!(e.ends_with(": nope"), "{e}");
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

    /// cpanfile format 1.2's `osname`: a name, an array of them, or of `!` names
    #[test]
    fn osname() {
        let dir = std::env::temp_dir().join(format!("caravan-cf-osname-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(
            &f,
            "osname 'MSWin32' => sub { requires 'W' };\nosname ['darwin', 'freebsd'] => sub { requires 'K' };\nosname '!linux' => sub { requires 'NL' };\nosname ['!MSWin32', '!cygwin'] => sub { on test => sub { requires 'U' } };\n",
        )
        .unwrap();
        let perl = crate::perl::which("perl").unwrap();
        let r = CpanFile::load_for_os(&f, &perl, &["darwin", "linux", "MSWin32"]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let mods = |i: usize, ph: &str| r[i].1.prereqs.get(ph, "requires").map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(mods(0, "runtime"), ["K", "NL"], "darwin");
        assert_eq!(mods(1, "runtime"), Vec::<String>::new(), "linux");
        assert_eq!(mods(2, "runtime"), ["NL", "W"], "MSWin32");
        assert_eq!((mods(0, "test"), mods(1, "test"), mods(2, "test")), (vec!["U".to_string()], vec!["U".to_string()], vec![]));
        // the blocks for other platforms are recorded apart, each with its names
        let other: Vec<(Vec<String>, Vec<String>)> = r[0].1.elsewhere.iter().map(|(n, p)| (n.clone(), p.map.values().flat_map(|m| m.keys().cloned()).collect())).collect();
        assert_eq!(other, [(vec!["MSWin32".to_string()], vec!["W".to_string()])], "darwin's evaluation: the MSWin32 block");
        let other: Vec<Vec<String>> = r[1].1.elsewhere.iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(other, [vec!["MSWin32".to_string()], vec!["darwin".to_string(), "freebsd".to_string()], vec!["!linux".to_string()]], "linux's");
        // in a feature, an on block, or a mirror block, too; not in an unknown phase's
        let cf = eval("feature 'f' => sub { osname 'NoSuchOS' => sub { requires 'A' } };
on test => sub { osname 'NoSuchOS' => sub { requires 'B' } };
mirror 'https://d/' => sub { osname 'NoSuchOS' => sub { requires 'C' } };
on bogus => sub { osname 'NoSuchOS' => sub { requires 'D' } };
").unwrap();
        let got: Vec<(String, String)> = cf.elsewhere.iter().flat_map(|(_, p)| p.map.iter().flat_map(|((ph, _), m)| m.keys().map(move |k| (ph.clone(), k.clone())))).collect();
        assert_eq!(got, [("runtime".into(), "A".into()), ("test".into(), "B".into()), ("runtime".into(), "C".into())]);
        assert!(cf.prereqs.get("runtime", "requires").is_none_or(|m| m.is_empty()));
        for (text, want) in [
            ("osname 'darwin', 'linux' => sub { requires 'A' };", "osname takes a name or an array reference of names, and a code reference"),
            ("osname ['darwin', '!linux'] => sub { requires 'A' };", "names with and without ! can't be mixed"),
            ("osname [] => sub { requires 'A' };", "osname needs a platform name"),
            ("osname '!' => sub { requires 'A' };", "osname needs a platform name"),
            ("osname 'darwin';", "osname takes a name"),
            ("osname 'NoSuchOS' => sub { osname '!linux' => sub { requires 'A' } };", "osname can't be used inside another osname block: give the platforms in one"),
            ("osname 'darwin' => sub { osname 'darwin' => sub { requires 'A' } };", "osname can't be used inside another osname block"),
            ("osname 'NoSuchOS' => sub { feature 'f' => sub { requires 'A' } };", "feature can't be declared inside an osname block: write osname inside the feature"),
        ] {
            let e = eval(&format!("\n{text}\n")).unwrap_err().to_string();
            assert!(e.contains(want) && e.contains("cpanfile line 2."), "{text}: {e}");
        }
    }

    /// `mirror $url => sub {...}`: the requirements in the block have that `mirror` option
    #[test]
    fn mirror_block() {
        let cf = eval("mirror 'https://cpan.example.com/';\nmirror 'https://darkpan.example.com/' => sub {\n  requires 'My::Internal';\n  requires 'Cookie::Baker', dist => 'KAZEBURO/Cookie-Baker-0.08.tar.gz';\n};\nrequires 'Try::Tiny';\n").unwrap();
        assert_eq!(cf.mirrors, ["https://cpan.example.com/"], "the block's mirror is its requirements' only");
        assert_eq!(cf.options["My::Internal"].mirror.as_deref(), Some("https://darkpan.example.com/"));
        assert_eq!(cf.options["Cookie::Baker"].mirror.as_deref(), Some("https://darkpan.example.com/"));
        assert!(cf.options_for("Try::Tiny").is_none());
        for (text, want) in [
            ("mirror 'https://a/', 'https://b/';", "mirror takes one URL: write one mirror line for each"),
            ("mirror;", "mirror needs a URL"),
            ("on test => sub { mirror 'https://d/' };", "mirror can be used only at the top level of a cpanfile"),
            ("feature 'f' => sub { mirror 'https://d/' };", "mirror can be used only at the top level"),
            ("osname 'NoSuchOS' => sub { mirror 'https://d/' };", "mirror can be used only at the top level"),
            ("mirror 'https://d/' => sub { mirror 'https://e/' };", "mirror can be used only at the top level"),
            ("mirror 'https://d/' => sub { requires 'A', url => 'https://x/A-1.tar.gz' };", "A: mirror can't be given with url (it's in a mirror block)"),
            ("mirror 'https://d/' => sub { requires 'A', mirror => 'https://e/' };", "A: mirror => 'https://e/' inside the block of mirror 'https://d/'"),
            ("mirror 'https://d/' => sub { mirror 'https://e/' => sub { requires 'A' } };", "mirror can be used only at the top level of a cpanfile"),
            ("on test => sub { mirror 'https://d/' => sub { requires 'A' } };", "mirror can be used only at the top level of a cpanfile"),
            ("mirror 'https://d/' => sub { feature 'f' => sub { requires 'A' } };", "feature can't be declared inside a mirror block"),
        ] {
            let e = eval(&format!("\n{text}\n")).unwrap_err().to_string();
            assert!(e.contains(want) && e.contains("cpanfile line 2."), "{text}: {e}");
        }
    }

    /// `path`: a local archive or directory, relative to the cpanfile, read as a local `url`
    #[test]
    fn path_option() {
        let dir = std::env::temp_dir().join(format!("caravan-cf-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(&f, "requires 'Foo', path => 'vendor/Foo 1.0.tar.gz';\nrequires 'Bar', path => './bar';\nrequires 'Baz', path => '/abs/baz';\n").unwrap();
        let cf = CpanFile::load(&f, None).unwrap();
        let real = std::fs::canonicalize(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cf.options["Foo"].path.as_deref(), Some("vendor/Foo 1.0.tar.gz"), "as the cpanfile spells it");
        assert_eq!(cf.options["Foo"].url.as_deref(), Some(crate::http::file_url(&real.join("vendor/Foo 1.0.tar.gz")).as_str()));
        assert_eq!(cf.options["Bar"].url.as_deref(), Some(crate::http::file_url(&real.join("bar")).as_str()));
        #[cfg(unix)]
        assert_eq!(cf.options["Baz"].url.as_deref(), Some("file:///abs/baz"));
        for (text, want) in [
            ("requires 'Foo', path => 'file:vendor/Foo-1.0.tar.gz';", "Foo: path => 'file:vendor/Foo-1.0.tar.gz' is a path, not a URL"),
            ("requires 'Foo', path => '';", "Foo: path => needs a path"),
            ("requires 'Foo', path => 'v/Foo.tgz', url => 'https://x/Foo.tgz';", "Foo: url and path both name its source"),
            ("requires 'Foo', path => 'v/Foo.tgz', mirror => 'https://m/';", "Foo: mirror can't be given with path"),
        ] {
            let e = eval(&format!("\n{text}\n")).unwrap_err().to_string();
            assert!(e.contains(want) && e.contains("cpanfile line 2."), "{text}: {e}");
        }
    }

    /// a module's options are the same for every requirement on it: given once, they're its
    /// options; given differently, it's an error naming both lines
    #[test]
    fn one_source_per_module() {
        let cf = eval("test_requires 'Foo', '1.0';\nrequires 'Foo', dist => 'AAA/Foo-1.tar.gz';\non develop => sub { requires 'Foo', dist => 'AAA/Foo-1.tar.gz' };\nrequires 'Bar', git => 'https://g/Bar.git', ref => 'v1';\nfeature 'x' => sub { requires 'Bar', '2' };\nrequires 'Baz', mirror => 'https://m/';\nrequires 'Baz', dist => 'B/Baz-1.tar.gz';\n").unwrap();
        assert_eq!(cf.options["Foo"].dist.as_deref(), Some("AAA/Foo-1.tar.gz"), "whichever declaration gives it");
        assert_eq!((cf.options["Bar"].git.as_deref(), cf.options["Bar"].git_ref.as_deref()), (Some("https://g/Bar.git"), Some("v1")));
        assert_eq!((cf.options["Baz"].dist.as_deref(), cf.options["Baz"].mirror.as_deref()), (Some("B/Baz-1.tar.gz"), Some("https://m/")));
        for (text, want) in [
            ("requires 'Foo', dist => 'A/Foo-1.tar.gz', git => 'https://g/Foo.git';", "Foo: dist and git both name its source"),
            ("requires 'Foo', ref => 'main';", "Foo: ref is given only with git"),
            ("requires 'Foo', url => 'https://a/Foo-1.tar.gz';\non test => sub { requires 'Foo', url => 'https://b/Foo-1.tar.gz' };", "Foo: url => 'https://b/Foo-1.tar.gz' here, and url => 'https://a/Foo-1.tar.gz' at "),
            ("requires 'Foo', git => 'https://g/Foo.git';\nrequires 'Foo', git => 'https://g/Foo.git', ref => 'v1';", "Foo: git => 'https://g/Foo.git', ref => 'v1' here, and git => 'https://g/Foo.git' at "),
            ("requires 'Foo', mirror => 'https://m/';\nrequires 'Foo', url => 'https://u/Foo-1.tar.gz';", "Foo: mirror => (at "),
            ("requires 'Foo', configure_args => 'A=1';\nrequires 'Foo', configure_args => 'A=2';", "Foo: configure_args => here isn't the configure_args => at "),
        ] {
            let e = eval(&format!("\n{text}\n")).unwrap_err().to_string();
            assert!(e.contains(want), "{text}: {e}");
        }
        // a phase caravan drops has options of its own
        let cf = eval("requires 'Foo', path => 'vendor/Foo';\non release => sub { requires 'Foo', path => '../Foo'; requires 'Bar', dist => 'B/Bar-1.tar.gz' };\n").unwrap();
        assert_eq!(cf.options["Foo"].path.as_deref(), Some("vendor/Foo"));
        assert!(cf.options_for("Bar").is_none());
        // and every platform's: a source in another platform's osname block applies here,
        // and a different one is an error
        let cf = eval("osname 'NoSuchOS' => sub { requires 'Foo', git => 'https://g/Foo.git' };\nrequires 'Foo', '1.2';\n").unwrap();
        assert_eq!(cf.options["Foo"].git.as_deref(), Some("https://g/Foo.git"));
        let e = eval("osname 'NoSuchOS' => sub { requires 'Foo', git => 'https://g/Foo.git' };\nrequires 'Foo', path => 'vendor/Foo';\n").unwrap_err().to_string();
        assert!(e.contains("Foo: path => 'vendor/Foo' here, and git => 'https://g/Foo.git' at "), "{e}");
        // a URL's password isn't in the error
        let e = eval("requires 'Foo', git => 'https://alice:secret@git.example.com/Foo.git';\ntest_requires 'Foo', path => '../Foo';\n").unwrap_err().to_string();
        assert!(e.contains("git => 'https://***@git.example.com/Foo.git'") && !e.contains("secret"), "{e}");
    }

    /// where Module::CPANfile is stricter than the DSL needs, the shim is too
    #[test]
    fn as_module_cpanfile_checks() {
        let e = eval("feature 'x', 'X', 'extra' => sub { requires 'A' };\n").unwrap_err().to_string();
        assert!(e.contains("Usage: feature 'identifier', 'Description' => sub { ... } at ") && e.contains("cpanfile line 1."), "{e}");
        assert!(eval("feature 'x';\n").unwrap_err().to_string().contains("Usage: feature"));
        // evaluated under strict, refs included
        let e = eval("my $x = 'Foo';\n${$x} = 1;\n").unwrap_err().to_string();
        assert!(e.contains("\"strict refs\""), "{e}");
        // a feature declared twice is one feature, with the later description
        let cf = eval("feature 'x', 'X' => sub { requires 'A' };\nfeature 'x', 'X again' => sub { requires 'B' };\n").unwrap();
        assert_eq!(cf.features.len(), 1);
        assert_eq!(cf.features[0].description, "X again");
        assert_eq!(cf.features[0].prereqs.get("runtime", "requires").unwrap().keys().collect::<Vec<_>>(), ["A", "B"]);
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
