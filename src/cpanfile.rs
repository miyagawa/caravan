//! cpanfile (Module::CPANfile) parsing.
//!
//! cpanfile is Perl code. The common, declarative form is parsed natively here; a file
//! that uses real Perl (variables, conditionals, loops, `use`...) is evaluated by the
//! target perl through a small shim that implements the DSL with core modules only.

use crate::meta::{Feature, Prereqs};
use anyhow::{anyhow, bail, Context, Result};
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
    /// A build made with these options is a different build: this names it in the store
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
    /// A cpanfile is Perl, so perl evaluates it: `perl`, else the perl in PATH. Only with no
    /// perl at all (choosing which perl to install for `requires 'perl'`) does the native
    /// parser read it.
    pub fn load(path: &Path, perl: Option<&Path>) -> Result<CpanFile> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut cf = match perl.map(Path::to_path_buf).or_else(|| crate::perl::which("perl")) {
            Some(perl) => eval_with_perl(path, &perl).map_err(|e| anyhow!("{}: {}", path.display(), e))?,
            None => parse(&text)?,
        };
        let dir = std::path::absolute(path).ok().and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(dir) = dir {
            for o in cf.options.values_mut() {
                if let Some(u) = &o.url {
                    o.url = Some(local_url(u, &dir));
                }
            }
        }
        Ok(cf)
    }

    pub fn prereqs_with(&self, features: &[String]) -> Prereqs {
        let mut p = self.prereqs.clone();
        for f in &self.features {
            if features.contains(&f.name) {
                p.merge(&f.prereqs);
            }
        }
        p
    }

    pub fn options_for(&self, module: &str) -> Option<&ModuleOptions> {
        self.options.get(module)
    }
}

// ---- tokenizer ----------------------------------------------------------------------

/// marks a hash value among the string arguments (then its JSON)
const HASH: &str = "\u{0}hash:";

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Str(String),
    Word(String),
    Num(String),
    Comma,
    FatComma, // =>: the word before it is a hash key, even `mirror`
    Semi,
    LBrace,
    RBrace,
    LParen,
    RParen,
}

fn tokenize(src: &str) -> Result<Vec<Tok>> {
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = vec![];
    let n = b.len();
    let mut line_start = true;
    while i < n {
        let c = b[i];
        if c == '\n' {
            line_start = true;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // POD block
        if line_start && c == '=' && i + 1 < n && b[i + 1].is_alphabetic() {
            // skip until a line starting with =cut
            loop {
                while i < n && b[i] != '\n' {
                    i += 1;
                }
                if i >= n {
                    break;
                }
                i += 1;
                if b[i..].iter().collect::<String>().starts_with("=cut") {
                    while i < n && b[i] != '\n' {
                        i += 1;
                    }
                    break;
                }
            }
            continue;
        }
        line_start = false;
        if c == '#' {
            while i < n && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if b[i..].iter().take(7).collect::<String>() == "__END__" || b[i..].iter().take(8).collect::<String>() == "__DATA__" {
            break;
        }
        match c {
            ',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            '=' if i + 1 < n && b[i + 1] == '>' => {
                out.push(Tok::FatComma);
                i += 2;
            }
            ';' => {
                out.push(Tok::Semi);
                i += 1;
            }
            '{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            '}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            '\'' | '"' => {
                let q = c;
                i += 1;
                let mut s = String::new();
                while i < n && b[i] != q {
                    if b[i] == '\\' && i + 1 < n {
                        let e = b[i + 1];
                        if q == '"' {
                            if e == '$' || e == '@' || e == '"' || e == '\\' {
                                s.push(e);
                            } else if e == 'n' {
                                s.push('\n');
                            } else if e == 't' {
                                s.push('\t');
                            } else {
                                s.push(e);
                            }
                        } else if e == '\'' || e == '\\' {
                            s.push(e);
                        } else {
                            s.push('\\');
                            s.push(e);
                        }
                        i += 2;
                        continue;
                    }
                    if q == '"' && (b[i] == '$' || b[i] == '@') {
                        bail!("interpolation in a double-quoted string");
                    }
                    s.push(b[i]);
                    i += 1;
                }
                if i >= n {
                    bail!("unterminated string");
                }
                i += 1;
                out.push(Tok::Str(s));
            }
            c if c.is_ascii_digit() || (c == 'v' && i + 1 < n && b[i + 1].is_ascii_digit()) || (c == '.' && i + 1 < n && b[i + 1].is_ascii_digit()) => {
                let start = i;
                i += 1;
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == '.' || b[i] == '_') {
                    i += 1;
                }
                out.push(Tok::Num(b[start..i].iter().collect()));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < n && (b[i].is_alphanumeric() || b[i] == '_' || (b[i] == ':' && i + 1 < n && b[i + 1] == ':')) {
                    if b[i] == ':' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let w: String = b[start..i].iter().collect();
                // q{...} / q(...) / qq / qw are Perl quoting; accept q and qq with simple delimiters
                if (w == "q" || w == "qq") && i < n && "{([<|/!".contains(b[i]) {
                    let open = b[i];
                    let close = match open {
                        '{' => '}',
                        '(' => ')',
                        '[' => ']',
                        '<' => '>',
                        o => o,
                    };
                    i += 1;
                    let mut s = String::new();
                    while i < n && b[i] != close {
                        if w == "qq" && (b[i] == '$' || b[i] == '@') {
                            bail!("interpolation in qq");
                        }
                        s.push(b[i]);
                        i += 1;
                    }
                    i += 1;
                    out.push(Tok::Str(s));
                } else {
                    out.push(Tok::Word(w));
                }
            }
            other => bail!("unsupported syntax near '{other}'"),
        }
    }
    Ok(out)
}

// ---- parser -------------------------------------------------------------------------

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    cf: CpanFile,
}

const PHASES: &[&str] = &["configure", "build", "test", "runtime", "develop"];

const DSL: &[&str] = &[
    "requires", "recommends", "suggests", "conflicts", "configure_requires", "build_requires",
    "test_requires", "author_requires", "on", "feature", "mirror",
];

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn expect(&mut self, t: Tok) -> Result<()> {
        match self.next() {
            Some(x) if x == t => Ok(()),
            other => bail!("expected {t:?}, got {other:?}"),
        }
    }

    /// A list of scalar arguments up to ';' or '}' (optionally in parens).
    fn args(&mut self) -> Result<Vec<String>> {
        let mut out = vec![];
        let paren = matches!(self.peek(), Some(Tok::LParen));
        if paren {
            self.pos += 1;
        }
        loop {
            match self.peek() {
                Some(Tok::Str(_)) | Some(Tok::Num(_)) => {
                    match self.next() {
                        Some(Tok::Str(s)) => out.push(s),
                        // an unquoted number is a perl number: 0.90 is 0.9, 5.008_005 is 5.008005
                        Some(Tok::Num(s)) => out.push(crate::pmfile::perl_literal(&s)),
                        _ => unreachable!(),
                    }
                }
                // `requires 'A', '1',\nrequires 'B'`: perl parses a nested call; treat the
                // trailing comma as the end of the statement
                Some(Tok::Word(w)) if DSL.contains(&w.as_str()) && !matches!(self.toks.get(self.pos + 1), Some(Tok::FatComma)) => break,
                // `env => { A => 'b', ... }`: a hash of strings, as one value
                Some(Tok::LBrace) if matches!(self.toks.get(self.pos.wrapping_sub(1)), Some(Tok::FatComma | Tok::Comma)) && !out.is_empty() => {
                    self.pos += 1;
                    let mut h = BTreeMap::new();
                    while !matches!(self.peek(), Some(Tok::RBrace)) {
                        let k = match self.next() {
                            Some(Tok::Str(k) | Tok::Word(k)) => k,
                            other => bail!("expected a hash key, got {other:?}"),
                        };
                        self.expect_comma()?;
                        let v = match self.next() {
                            Some(Tok::Str(v)) => v,
                            Some(Tok::Num(v)) => crate::pmfile::perl_literal(&v),
                            other => bail!("expected a string, got {other:?}"),
                        };
                        h.insert(k, v);
                        if matches!(self.peek(), Some(Tok::Comma | Tok::FatComma)) {
                            self.pos += 1;
                        }
                    }
                    self.expect(Tok::RBrace)?;
                    out.push(format!("{HASH}{}", serde_json::to_string(&h)?));
                }
                Some(Tok::Word(w)) if !matches!(w.as_str(), "sub") => {
                    // barewords allowed before => (hash keys) and module names
                    let w = w.clone();
                    self.pos += 1;
                    out.push(w);
                }
                _ => break,
            }
            match self.peek() {
                Some(Tok::Comma | Tok::FatComma) => {
                    self.pos += 1;
                }
                _ => break,
            }
        }
        if paren {
            self.expect(Tok::RParen)?;
        }
        Ok(out)
    }

    fn expect_comma(&mut self) -> Result<()> {
        match self.next() {
            Some(Tok::Comma | Tok::FatComma) => Ok(()),
            other => bail!("expected ',' or '=>', got {other:?}"),
        }
    }

    fn end_statement(&mut self) -> Result<()> {
        match self.peek() {
            Some(Tok::Semi) => {
                self.pos += 1;
                Ok(())
            }
            Some(Tok::RBrace) | None => Ok(()),
            other => bail!("expected ';', got {other:?}"),
        }
    }

    fn block(&mut self, phase: Option<&str>, feature: Option<usize>) -> Result<()> {
        if let Some(Tok::Word(w)) = self.peek()
            && w == "sub" {
                self.pos += 1;
            }
        self.expect(Tok::LBrace)?;
        while !matches!(self.peek(), Some(Tok::RBrace)) {
            if self.peek().is_none() {
                bail!("unterminated block");
            }
            self.statement(phase, feature)?;
        }
        self.expect(Tok::RBrace)?;
        Ok(())
    }

    fn add_req(&mut self, phase: &str, rel: &str, args: Vec<String>, feature: Option<usize>) -> Result<()> {
        let Some(module) = args.first().cloned() else { bail!("{rel} without a module name") };
        let mut rest = &args[1..];
        let version = if rest.len() % 2 == 1 {
            let v = rest[0].clone();
            rest = &rest[1..];
            v
        } else {
            "0".to_string()
        };
        let mut opts = ModuleOptions::default();
        let mut has_opts = false;
        for kv in rest.chunks(2) {
            let (k, v) = (kv[0].as_str(), kv[1].clone());
            has_opts = true;
            match k {
                "dist" => opts.dist = Some(v),
                "mirror" => opts.mirror = Some(v),
                "url" => opts.url = Some(v),
                "git" => opts.git = Some(v),
                "ref" => opts.git_ref = Some(v),
                "dev" => opts.dev = !v.is_empty() && v != "0",
                "configure_args" => opts.configure_args = Some(v),
                "env" => {
                    let Some(json) = v.strip_prefix(HASH) else { bail!("env needs a hash: env => {{ NAME => 'value' }}") };
                    opts.env = serde_json::from_str(json)?;
                }
                _ => {}
            }
        }
        match feature {
            Some(i) => self.cf.features[i].prereqs.add(phase, rel, &module, &version),
            None => self.cf.prereqs.add(phase, rel, &module, &version),
        }
        if has_opts {
            self.cf.options.insert(module, opts);
        }
        Ok(())
    }

    fn statement(&mut self, phase: Option<&str>, feature: Option<usize>) -> Result<()> {
        let Some(Tok::Word(w)) = self.next() else {
            if matches!(self.toks.get(self.pos - 1), Some(Tok::Semi)) {
                return Ok(());
            }
            bail!("unexpected token {:?}", self.toks.get(self.pos - 1));
        };
        let cur = phase.unwrap_or("runtime");
        match w.as_str() {
            "requires" | "recommends" | "suggests" | "conflicts" => {
                let args = self.args()?;
                self.add_req(cur, &w, args, feature)?;
                self.end_statement()?;
            }
            "configure_requires" | "build_requires" | "test_requires" | "author_requires" => {
                let ph = match w.as_str() {
                    "configure_requires" => "configure",
                    "build_requires" => "build",
                    "test_requires" => "test",
                    _ => "develop",
                };
                let args = self.args()?;
                self.add_req(ph, "requires", args, feature)?;
                self.end_statement()?;
            }
            "on" => {
                let ph = match self.next() {
                    Some(Tok::Str(s)) | Some(Tok::Word(s)) => s,
                    other => bail!("on: expected a phase, got {other:?}"),
                };
                // like CPAN::Meta::Prereqs, only the known phases (and x_*) count
                // (Module::CPANfile drops the rest: parse the block and throw it away)
                if !(PHASES.contains(&ph.as_str()) || ph.starts_with("x_")) {
                    let saved = std::mem::take(&mut self.cf);
                    self.expect_comma()?;
                    self.block(Some(&ph), None)?;
                    self.cf = saved;
                    self.end_statement()?;
                    return Ok(());
                }
                self.expect_comma()?;
                self.block(Some(&ph), feature)?;
                self.end_statement()?;
            }
            "feature" => {
                let mut names = vec![];
                loop {
                    match self.peek() {
                        Some(Tok::Str(_)) | Some(Tok::Word(_)) if !matches!(self.peek(), Some(Tok::Word(w)) if w == "sub") => {
                            if let Some(Tok::Str(s)) | Some(Tok::Word(s)) = self.next() {
                                names.push(s);
                            }
                            self.expect_comma()?;
                        }
                        _ => break,
                    }
                }
                let Some(name) = names.first().cloned() else { bail!("feature without a name") };
                let description = names.get(1).cloned().unwrap_or_else(|| name.clone());
                self.cf.features.push(Feature { name, description, prereqs: Prereqs::default() });
                let idx = self.cf.features.len() - 1;
                self.block(phase, Some(idx))?;
                self.end_statement()?;
            }
            "mirror" => {
                let args = self.args()?;
                self.cf.mirrors.extend(args);
                self.end_statement()?;
            }
            other => bail!("unsupported statement '{other}'"),
        }
        Ok(())
    }
}

/// A cpanfile `url` that's a local path, made absolute: `file:rel` (as URI::file reads it), a
/// plain path, or `file://rel` (what cpm reads as relative) are relative to the cpanfile's
/// directory; `file:/abs` and `file:///abs` are absolute. Every reader of the cpanfile then
/// gets `file:///abs`, whatever form it was written in. Other urls stay as they are.
pub fn local_url(url: &str, dir: &Path) -> String {
    let has_scheme = url.split_once(':').is_some_and(|(s, _)| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
    if has_scheme && !url.starts_with("file:") {
        return url.to_string();
    }
    let path = url.strip_prefix("file://").or_else(|| url.strip_prefix("file:")).unwrap_or(url);
    let path = if path.starts_with('/') { PathBuf::from(path) } else { dir.join(path.trim_start_matches("./")) };
    format!("file://{}", path.display())
}

pub fn parse(text: &str) -> Result<CpanFile> {
    let toks = tokenize(text)?;
    let mut p = Parser { toks, pos: 0, cf: CpanFile::default() };
    while p.peek().is_some() {
        if matches!(p.peek(), Some(Tok::Semi)) {
            p.pos += 1;
            continue;
        }
        p.statement(None, None)?;
    }
    Ok(p.cf)
}

// ---- perl fallback ------------------------------------------------------------------

const SHIM: &str = r#"
use strict;
use JSON::PP ();
my $file = shift;
my %r = (prereqs => {}, features => [], options => {}, mirrors => []);
our($phase, $feature) = ('runtime', undef);
sub _add {
    my($ph, $rel, $mod, @rest) = @_;
    my $ver = @rest % 2 ? shift(@rest) : 0;
    $ver = sprintf "v%vd", $ver if ref \$ver eq 'VSTRING';   # requires 'A', v1.45.0
    my %opt = @rest;
    my $t = $feature ? $feature->{prereqs} : $r{prereqs};
    my $cur = $t->{$ph}{$rel}{$mod};
    $t->{$ph}{$rel}{$mod} = defined $cur && $cur ne '0' ? "$cur, $ver" : "$ver";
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
my $ok = eval "package Module::CPANfile::Environment; no warnings; #line 1 \"$file\"\n$code; 1";
die $@ unless $ok;
print JSON::PP->new->canonical->encode(\%r);
"#;

fn eval_with_perl(path: &Path, perl: &Path) -> Result<CpanFile> {
    let out = Command::new(perl).arg("-e").arg(SHIM).arg(path).output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let mut cf = CpanFile::default();
    let prereqs_from = |v: &serde_json::Value| {
        let mut p = Prereqs::default();
        if let Some(ph) = v.as_object() {
            for (phase, rels) in ph {
                for (rel, mods) in rels.as_object().into_iter().flatten() {
                    for (m, r) in mods.as_object().into_iter().flatten() {
                        // the shim joins repeated requirements with ", "
                        for part in r.as_str().unwrap_or("0").split(", ") {
                            p.add(phase, rel, m, part);
                        }
                    }
                }
            }
        }
        p
    };
    cf.prereqs = prereqs_from(&v["prereqs"]);
    for f in v["features"].as_array().into_iter().flatten() {
        cf.features.push(Feature {
            name: f["name"].as_str().unwrap_or("").into(),
            description: f["description"].as_str().unwrap_or("").into(),
            prereqs: prereqs_from(&f["prereqs"]),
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
        ] {
            assert_eq!(super::local_url(u, d), want, "{u}");
        }
    }
    use super::*;

    #[test]
    fn basic() {
        let cf = parse(
            r#"
# comment
requires 'Plack', '1.0';
requires "JSON";
requires 'DBI', '>= 1.0, < 2.0';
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
"#,
        )
        .unwrap();
        assert_eq!(cf.prereqs.get("runtime", "requires").unwrap().get("Plack").unwrap(), "1.0");
        assert_eq!(cf.prereqs.get("runtime", "requires").unwrap().get("DBI").unwrap(), ">= 1.0, < 2.0");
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
    fn perl_code_is_rejected() {
        assert!(parse("my $x = 1; requires 'Foo', $x;").is_err());
        assert!(parse("if ($^O eq 'MSWin32') { requires 'Win32' }").is_err());
    }
}

#[cfg(test)]
mod option_keys {
    #[test]
    fn build_options() {
        let text = "requires 'DBD::mysql', '5.0',\n  configure_args => 'LIBS=\"-L/opt/lib\"',\n  env => { MYSQL_CONFIG => '/opt/bin/mysql_config', N => 2, };\nrequires 'Try::Tiny';\n";
        let native = super::parse(text).unwrap();
        let o = native.options_for("DBD::mysql").unwrap();
        assert_eq!(o.configure_args.as_deref(), Some("LIBS=\"-L/opt/lib\""));
        assert_eq!(o.env.get("MYSQL_CONFIG").map(String::as_str), Some("/opt/bin/mysql_config"));
        assert_eq!(o.env.get("N").map(String::as_str), Some("2"));
        assert!(o.build_key().is_some());
        assert!(native.options_for("Try::Tiny").is_none());
        assert!(super::parse("requires 'Foo', env => 'x';").is_err(), "env needs a hash");
        // the perl fallback reads the same
        let dir = std::env::temp_dir().join(format!("bead-cf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("cpanfile");
        std::fs::write(&f, text).unwrap();
        let perl = super::eval_with_perl(&f, std::path::Path::new("perl")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(perl.options_for("DBD::mysql").unwrap().build_key(), o.build_key());
    }

    #[test]
    fn mirror_as_an_option_key() {
        let cf = super::parse("requires 'Cookie::Baker',\n  dist => \"KAZEBURO/Cookie-Baker-0.08.tar.gz\",\n  mirror => \"http://www.cpan.org/\";\nrequires 'Try::Tiny';\n").unwrap();
        let o = cf.options_for("Cookie::Baker").unwrap();
        assert_eq!(o.dist.as_deref(), Some("KAZEBURO/Cookie-Baker-0.08.tar.gz"));
        assert_eq!(o.mirror.as_deref(), Some("http://www.cpan.org/"));
        assert!(cf.prereqs_with(&[]).get("runtime", "requires").unwrap().contains_key("Try::Tiny"));
    }
}
