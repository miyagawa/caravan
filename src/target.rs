//! What a command installs: a module (`Foo`, `Foo@1.2`, `'Foo>=1,<2'`) or a source, each
//! typed when it's read. The main CLI's grammar (`caravan lib install`, `caravan lib look`,
//! `caravan add`):
//!
//! ```text
//! Foo  Foo@1.0  'Foo>=1,<2'        a module
//! ./fork  ../x.tar.gz  /abs  ~/x   a local directory, or an archive, by what's there
//! dist:AUTHOR/Foo-1.0.tar.gz       a PAUSE release                 dist => ...
//! https://host/Foo-1.0.tar.gz      an archive URL                  url => ...
//! git+https://host/repo[#REF]      a git repository, at a ref      git => ..., ref => ...
//! Foo@SOURCE                       Foo, from one of those sources
//! ```
//!
//! `dist:` is its keyword and a single colon, so `dist::Foo` is a module. Git is
//! `git+TRANSPORT`, as pip and npm write it. Nothing else is guessed: an argument that isn't a module or a source is an
//! error that suggests a spelling, and the filesystem is looked at only to check a source
//! or to word an error. The front ends (`caravan cpanm`, `caravan cpm`) keep their own spellings,
//! read by [`legacy`] into the same types. The resolver takes the types as they are
//! (`Picker::target`).

use std::path::{Path, PathBuf};

/// Where a target comes from, when it isn't a module looked up in an index
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// a PAUSE path, `AUTHOR/Foo-1.0.tar.gz`
    Dist(String),
    /// an archive URL: http(s), or (from a front end, or a cpanfile) a `file:` URI
    Url(String),
    Git { url: String, git_ref: Option<String> },
    /// a local archive, absolute
    File(PathBuf),
    /// a local distribution directory, absolute
    Dir(PathBuf),
}

/// A module, with its requirement as CPAN::Meta::Requirements reads one (`== 1.2`,
/// `>= 1, < 2`), or a source
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Module { name: String, version: Option<String> },
    Source(Source),
    /// `Foo@SOURCE`: a source that must provide Foo
    Named { name: String, source: Source },
}

/// How a PAUSE path is named: the one place its spelling is set
pub const DIST: &str = "dist:";

/// `dist:payload` (not `dist::Foo`, a module)
fn dist_payload(arg: &str) -> Option<&str> {
    arg.strip_prefix(DIST).filter(|p| !p.starts_with(':'))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// `p` with a leading `~/` (and `~\` on Windows) for the user's home directory
fn expand_home(p: &str) -> Result<PathBuf, String> {
    let rest = p.strip_prefix("~/").or_else(|| if cfg!(windows) { p.strip_prefix("~\\") } else { None });
    match rest {
        Some(rest) => match crate::platform::home().filter(|h| !h.is_empty()) {
            Some(h) => Ok(PathBuf::from(h).join(rest)),
            None => Err(format!("{p}: no home directory is known for ~")),
        },
        None => Ok(PathBuf::from(p)),
    }
}

/// A repository URL written without `git+` (`https://host/Foo.git`, `URL.git@REF`), as caravan
/// spells it: `git+URL[#REF]`. None: it doesn't look like one.
fn git_respelling(url: &str) -> Option<String> {
    if let Some(i) = url.rfind(".git@") {
        let r = &url[i + 5..];
        return Some(if r.is_empty() { format!("git+{}", &url[..i + 4]) } else { format!("git+{}#{r}", &url[..i + 4]) });
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.trim_end_matches('/').to_ascii_lowercase().ends_with(".git").then(|| format!("git+{url}"))
}

/// `AUTHOR/Foo-1.0.tar.gz` or `A/AU/AUTHOR/Foo-1.0.tar.gz`, as `AUTHOR/...`
pub fn pause_path(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let rest = if b.len() > 5 && b[0].is_ascii_uppercase() && b[1] == b'/' && b[2].is_ascii_uppercase() && b[3].is_ascii_uppercase() && b[4] == b'/' { &s[5..] } else { s };
    let (id, tail) = rest.split_once('/')?;
    let ok = id.len() >= 2 && id.as_bytes()[0].is_ascii_uppercase() && id.as_bytes()[1].is_ascii_uppercase() && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') && !tail.is_empty();
    ok.then(|| format!("{id}/{tail}"))
}

/// A git repository URL caravan can clone: a scheme it knows, or git's `user@host:path`
fn is_repo_url(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    if ["https://", "http://", "ssh://", "git://", "file://"].iter().any(|p| l.starts_with(p)) {
        return true;
    }
    match (s.find('@'), s.find(':')) {
        (Some(at), Some(colon)) => at > 0 && at < colon && !s[..colon].contains('/') && colon + 1 < s.len(),
        _ => false,
    }
}

/// A path as written, as npm and pip take one: `./`, `../`, `/`, `~/`, and on Windows `.\`,
/// `..\`, `\`, `C:\`, `C:/`. A module name never starts so.
fn path_shaped(arg: &str) -> bool {
    let b = arg.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    matches!(arg, "." | "..")
        || ["./", "../", "/", "~/"].iter().any(|p| arg.starts_with(p))
        || (cfg!(windows) && (arg.starts_with('\\') || arg.starts_with(".\\") || arg.starts_with("..\\") || arg.starts_with("~\\") || drive))
}

/// A local path: a directory, else an archive
fn local(arg: &str) -> Result<Source, String> {
    let p = expand_home(arg)?;
    let abs = std::path::absolute(&p).map_err(|e| format!("{arg}: {e}"))?;
    if p.is_dir() {
        Ok(Source::Dir(abs))
    } else if p.is_file() {
        Ok(Source::File(abs))
    } else {
        Err(format!("{arg}: no such file or directory"))
    }
}

/// The release `dist:payload` names, checked
fn dist_source(payload: &str) -> Result<Source, String> {
    if payload.is_empty() {
        return Err(format!("{DIST} needs a PAUSE path after it, as in {DIST}MIYAGAWA/Plack-1.0050.tar.gz"));
    }
    let Some(p) = pause_path(payload) else {
        return Err(format!("{DIST}{payload} isn't a PAUSE path, such as {DIST}MIYAGAWA/Plack-1.0050.tar.gz"));
    };
    crate::dist::check_pause_path(&p).map_err(|e| format!("{DIST}{payload}: {e}"))?;
    if !crate::cpanfile_edit::is_archive(&p) {
        return Err(format!("{DIST}{payload} isn't a release archive (.tar.gz, .tgz, .tar.bz2, .zip, ...)"));
    }
    Ok(Source::Dist(p))
}

/// `git+TRANSPORT[#REF]`'s repository and ref, checked
fn git_source(payload: &str) -> Result<Source, String> {
    let (repo, git_ref) = match payload.split_once('#') {
        Some((_, "")) => return Err(format!("git+{payload}: no ref after #")),
        Some((repo, r)) => (repo, Some(r.to_string())),
        None => (payload, None),
    };
    if repo.is_empty() {
        return Err(format!("git+{payload}: no repository after git+"));
    }
    // the old `URL.git@REF`: the ref goes after #
    if let Some(i) = repo.rfind(".git@").filter(|i| repo.len() > i + 5) {
        let (u, r) = (&repo[..i + 4], &repo[i + 5..]);
        return Err(format!("git+{payload}: write the ref after #: git+{u}#{r}"));
    }
    if !is_repo_url(repo) {
        return Err(format!("git+{repo} isn't a repository URL (git+https://, git+ssh://, git+git://, git+file:// or git+user@host:path)"));
    }
    Ok(Source::Git { url: repo.to_string(), git_ref })
}

/// The source `arg` spells, if it spells one. Err: it looks like a source but isn't one
/// caravan takes as written, with the spelling to use. Ok(None): it's no source (a module, or
/// something the caller words an error for).
pub fn source(arg: &str) -> Result<Option<Source>, String> {
    let l = arg.to_ascii_lowercase();
    if let Some(payload) = dist_payload(arg) {
        return dist_source(payload).map(Some);
    }
    // a file URL, or another tool's file:/dir: (a local path is written as one)
    for k in ["file:", "dir:", "file+", "dir+"] {
        if let Some(p) = l.strip_prefix(k).filter(|p| !p.starts_with(':')) {
            let p = &arg[arg.len() - p.len()..];
            let path = if k == "file:" && p.starts_with("//") { p.trim_start_matches("//").to_string() } else { p.to_string() };
            let shown = if path_shaped(&path) || path.is_empty() { path } else { format!("./{path}") };
            return Err(format!("{arg}: a local archive or directory is written as a path: {}", if shown.is_empty() { "./PATH".into() } else { shown }));
        }
    }
    if let Some(payload) = arg.strip_prefix("git+") {
        return git_source(payload).map(Some);
    }
    // cpanm's lib/Foo/Bar.pm: a module's file names the module
    if l.ends_with(".pm") && !l.contains("://") {
        let rel = arg.trim_start_matches("./").replace('\\', "/");
        let rel = rel.strip_prefix("lib/").unwrap_or(&rel);
        let m = rel[..rel.len() - 3].split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("::");
        if crate::module_name::is_package(&m) {
            return Err(format!("{arg}: write it as a module: {m}"));
        }
    }
    if path_shaped(arg) {
        return local(arg).map(Some);
    }
    if l.starts_with("ftp://") {
        return Err(format!("{arg}: FTP isn't supported; use an http(s) URL"));
    }
    if ["http://", "https://"].iter().any(|p| l.starts_with(p) && arg.len() > p.len()) {
        // a repository's URL would download as a web page
        if let Some(g) = git_respelling(arg) {
            return Err(format!("{arg}: a repository needs git+ before it: {g}"));
        }
        return Ok(Some(Source::Url(arg.to_string())));
    }
    if ["git://", "ssh://"].iter().any(|p| l.starts_with(p)) || is_repo_url(arg) {
        let g = git_respelling(arg).unwrap_or_else(|| format!("git+{arg}"));
        return Err(format!("{arg}: a repository needs git+ before it: {g}"));
    }
    // another tool's spelling, or a misspelt one: `url+...`, `dist+...`, `drit:...`
    let word = |w: &str| w.len() >= 2 && w.bytes().all(|b| b.is_ascii_lowercase());
    if let Some((kind, payload)) = arg.split_once(['+', ':'])
        && word(kind)
        && !payload.starts_with(':')
    {
        let sep = &arg[kind.len()..=kind.len()];
        if kind == "url" {
            return Err(format!("{arg}: write the URL on its own: {payload}"));
        }
        let given = format!("{kind}{sep}");
        let all = [DIST, "git+"];
        let near = all.iter().min_by_key(|k| edit_distance(&given, k)).filter(|k| edit_distance(&given, k) <= 2);
        return Err(match near {
            Some(k) if *k == given => unreachable!("a shorthand or git+ is read above"),
            Some(k) if k.trim_end_matches([':', '+']) == kind => format!("{arg}: write it as {k}{payload}"),
            Some(k) => format!("{arg}: unknown source kind {given}. Did you mean {k}?"),
            None => format!("{arg}: unknown source kind {given} (caravan takes ./PATH, {DIST}AUTHOR/FILE, git+URL and http(s) URLs)"),
        });
    }
    // a Windows path's drive letter, elsewhere
    if arg.len() > 2 && arg.as_bytes()[0].is_ascii_alphabetic() && arg.as_bytes()[1] == b':' && matches!(arg.as_bytes()[2], b'\\' | b'/') {
        return Err(format!("{arg}: a Windows path, and this isn't Windows"));
    }
    Ok(None)
}

/// The hint for `arg`, which has a `/` or names an archive but isn't written as a path or a
/// source: `prefix` goes before each spelling (`Foo=` in caravan add). Nothing on disk changes
/// it: `vendor/X.tar.gz` and `AUTHOR/X.tar.gz` look the same.
fn path_hint(arg: &str, prefix: &str) -> String {
    let sep = if arg.contains('\\') && !arg.contains('/') { "\\" } else { "/" };
    let mut h = format!("For a local path: {prefix}.{sep}{arg}");
    if pause_path(arg).is_some() && crate::cpanfile_edit::is_archive(arg) {
        h.push_str(&format!("; for a PAUSE release: {prefix}{DIST}{arg}"));
    }
    h
}

fn looks_like_path(arg: &str) -> bool {
    arg.contains(['/', '\\']) || crate::cpanfile_edit::is_archive(arg)
}

/// A module argument: `Foo`, `Foo@1.2`, `'Foo>=1.0,<2'`
fn module(arg: &str) -> Result<Target, String> {
    if looks_like_path(arg) {
        return Err(format!("{arg} isn't a module name. {}", path_hint(arg, "")));
    }
    crate::cpanfile_edit::parse_spec(arg).map(|s| Target::Module { name: s.module, version: s.version }).map_err(|e| format!("{e:#}"))
}

/// `arg` with a module written as perl names its file (`Foo/Bar.pm`, as in "Can't locate
/// Foo/Bar.pm in @INC") as the module (`Foo::Bar`), keeping what follows an `@`. Not a
/// path (`./x.pm`), nor `lib/Foo/Bar.pm`, which would be `lib::Foo::Bar`.
pub fn module_file(arg: &str) -> std::borrow::Cow<'_, str> {
    let (head, tail) = match arg.find('@') {
        Some(i) => arg.split_at(i),
        None => (arg, ""),
    };
    let Some(stem) = head.strip_suffix(".pm") else { return arg.into() };
    if path_shaped(head) || stem.starts_with("lib/") || stem.contains(':') {
        return arg.into();
    }
    let name = stem.replace('/', "::");
    if stem.split('/').all(|p| !p.is_empty()) && crate::module_name::is_package(&name) {
        format!("{name}{tail}").into()
    } else {
        arg.into()
    }
}

/// `Foo@SOURCE`, as npm's `name@spec`: the module, and what follows the first `@`, when
/// that isn't a version (a digit, or `v` and a digit: `Foo@1.2`, `Foo@v1.2.3`). Only the
/// first `@` splits: `Foo@git+git@host:me/Foo.git`.
fn split_named(arg: &str) -> Option<(&str, &str)> {
    let (m, rest) = arg.split_once('@')?;
    let b = rest.as_bytes();
    let version = b.first().is_some_and(u8::is_ascii_digit) || (b.first() == Some(&b'v') && b.get(1).is_some_and(u8::is_ascii_digit));
    (crate::module_name::is_package(m) && !rest.is_empty() && !version).then_some((m, rest))
}

/// `Foo@SOURCE`'s source, or what to write instead
fn named_source(m: &str, rest: &str) -> Result<Source, String> {
    let repo = |e: String| match git_respelling(rest).filter(|_| rest.contains("://") || rest.contains('@')) {
        Some(g) if !rest.starts_with("git+") => format!("{m}@{rest}: a repository needs git+ before it: {m}@{g}"),
        _ => e,
    };
    match source(rest).map_err(repo)? {
        Some(s) => Ok(s),
        // git's user@host:path, with a user that's a module name (`git`)
        None if is_repo_url(&format!("{m}@{rest}")) => Err(format!("{m}@{rest}: a repository needs git+ before it: git+{m}@{rest}")),
        None if looks_like_path(rest) => Err(format!("{m}@{rest}: {rest} isn't a source. {}", path_hint(rest, &format!("{m}@")))),
        None => Err(format!("{m}@{rest}: {rest} isn't a version or a source. A version starts with a digit ({m}@1.0); a source is a path (./PATH), {DIST}AUTHOR/FILE, git+URL or an http(s) URL")),
    }
}

/// `Foo=X`: `=` binds nothing. What to write instead.
fn equals_hint(arg: &str) -> Option<String> {
    let (m, rest) = arg.split_once('=')?;
    if !crate::module_name::is_package(m) || rest.starts_with('=') {
        return None;
    }
    let versionish = !rest.is_empty() && rest.trim_start_matches('v').chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_');
    Some(if let Some(r) = rest.strip_prefix('>').or_else(|| rest.strip_prefix('<')) {
        let op = if rest.starts_with('>') { ">=" } else { "<=" };
        format!("{arg}: did you mean '{m}{op}{r}'?")
    } else if versionish {
        format!("{arg}: for a version, write {m}@{rest} or '{m}=={rest}'")
    } else {
        let rest = git_respelling(rest).filter(|_| rest.contains("://") || rest.contains('@')).unwrap_or_else(|| rest.to_string());
        format!("{arg}: for a source, write {m}@{rest}")
    })
}

/// A `caravan lib install` / `caravan lib look` argument: a module, a source on its own, or
/// `Foo@SOURCE`, a source that must provide Foo
pub fn parse_lib(arg: &str) -> Result<Target, String> {
    let arg = &*module_file(arg);
    if let Some(h) = equals_hint(arg) {
        return Err(h);
    }
    if let Some((m, rest)) = split_named(arg) {
        return named_source(m, rest).map(|source| Target::Named { name: m.to_string(), source });
    }
    if let Some(s) = source(arg)? {
        return Ok(Target::Source(s));
    }
    module(arg)
}

/// A `caravan add` argument: a module, or `Foo@SOURCE`. `add_hint`: the module a source given
/// alone most likely provides, for the error (read from a local dist's META).
pub fn parse_add(arg: &str, add_hint: impl Fn(&Source) -> Option<String>) -> Result<(Target, Option<Source>), String> {
    parse_add_as(arg, "caravan add", add_hint)
}

/// [`parse_add`], for `cmd`, which its errors name: `caravan run --with` takes what `caravan add` takes
pub fn parse_add_as(arg: &str, cmd: &str, add_hint: impl Fn(&Source) -> Option<String>) -> Result<(Target, Option<Source>), String> {
    let arg = &*module_file(arg);
    if let Some(h) = equals_hint(arg) {
        return Err(h);
    }
    if let Some((m, rest)) = split_named(arg) {
        return named_source(m, rest).map(|s| (Target::Module { name: m.to_string(), version: None }, Some(s)));
    }
    let src = match source(arg) {
        // the old URL.git@REF: a repository, named as caravan add writes one
        Err(e) => match git_respelling(arg).filter(|_| !arg.starts_with("git+") && (arg.contains("://") || arg.contains('@'))) {
            Some(g) => return Err(format!("{arg}: a repository needs git+ before it, and {cmd} needs the module's name\nhelp: {cmd} Its::Module@{g}")),
            None => return Err(e),
        },
        Ok(s) => s,
    };
    if let Some(s) = src {
        let m = add_hint(&s).unwrap_or_else(|| "Its::Module".into());
        return Err(format!("{cmd} needs the module name for {arg}\nhelp: {cmd} {m}@{arg}"));
    }
    module(arg).map(|t| (t, None))
}

/// A front end's argument (`caravan cpanm`, `caravan cpm install`), read as cpanm and cpm read
/// one: a URL, a git URL (`.git@REF`), a PAUSE path, a local file or directory that
/// exists, `lib/Foo/Bar.pm`, or a module (`Foo@1.2`, `Foo~RANGE`)
pub fn legacy(arg: &str) -> Target {
    let mut module = arg.to_string();
    if module.to_ascii_lowercase().ends_with(".pm") && !Path::new(&module).exists() {
        module.truncate(module.len() - 3);
        module = module.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("::");
    }
    let s = module.as_str();
    let is_url = ["git://", "http://", "https://", "ssh://", "file://"].iter().any(|p| s.starts_with(p));
    if is_url || s.starts_with("git@") {
        if let Some(i) = s.rfind(".git@") {
            let r = Some(s[i + 5..].to_string()).filter(|r| !r.is_empty());
            return Target::Source(Source::Git { url: s[..i + 4].to_string(), git_ref: r });
        }
        if s.ends_with(".git") || s.starts_with("git://") || s.starts_with("git@") {
            return Target::Source(Source::Git { url: s.to_string(), git_ref: None });
        }
    }
    if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("ftp://") || s.starts_with("file:") {
        return Target::Source(Source::Url(s.to_string()));
    }
    // a directory or a file named as a path (`./Foo`, `/x/Foo`, `sub/Foo-1.0.tar.gz`), or a
    // bare archive name (`Foo-1.0.tar.gz`). A bare word is a module even when a file or a
    // directory has its name: `strict` with a ./strict file is the module (cpanminus #641,
    // cpm #217, #252)
    let p = Path::new(s);
    if s.starts_with('.') || s.contains('/') || (crate::cpanfile_edit::is_archive(s) && p.is_file()) {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if p.is_dir() {
            return Target::Source(Source::Dir(abs));
        }
        if p.is_file() {
            return Target::Source(Source::File(abs));
        }
    }
    if let Some(rest) = s.strip_prefix("cpan:///distfile/") {
        return Target::Source(Source::Dist(rest.to_string()));
    }
    if let Some(path) = pause_path(s) {
        return Target::Source(Source::Dist(path));
    }
    let (name, version) = crate::engine::parse_module_args(s);
    Target::Module { name, version }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(s: &str) -> Source {
        match parse_lib(s) {
            Ok(Target::Source(s)) => s,
            other => panic!("{s}: {other:?}"),
        }
    }
    fn err(s: &str) -> String {
        parse_lib(s).unwrap_err()
    }

    #[test]
    fn modules() {
        assert_eq!(parse_lib("Foo::Bar"), Ok(Target::Module { name: "Foo::Bar".into(), version: None }));
        assert_eq!(parse_lib("Foo@1.2"), Ok(Target::Module { name: "Foo".into(), version: Some("== 1.2".into()) }));
        assert_eq!(parse_lib("Foo>=1,<2"), Ok(Target::Module { name: "Foo".into(), version: Some(">= 1, < 2".into()) }));
        assert_eq!(parse_lib("Foo==1"), Ok(Target::Module { name: "Foo".into(), version: Some("== 1".into()) }));
        // a keyword and two colons: a module
        assert!(matches!(parse_lib("File::Spec"), Ok(Target::Module { .. })));
        assert!(matches!(parse_lib("dist::Foo"), Ok(Target::Module { .. })));
        assert!(matches!(parse_lib("file::Something"), Ok(Target::Module { .. })));
        assert!(matches!(parse_lib("dir::Foo"), Ok(Target::Module { .. })));
        // cpanm's ~RANGE is the front end's; the main CLI's spelling is suggested
        assert!(err("Foo~>=1").contains("'Foo>=1'"));
    }

    #[test]
    fn sources() {
        assert_eq!(src("dist:MIYAGAWA/Plack-1.0.tar.gz"), Source::Dist("MIYAGAWA/Plack-1.0.tar.gz".into()));
        assert_eq!(src("dist:M/MI/MIYAGAWA/Plack-1.0.tar.gz"), Source::Dist("MIYAGAWA/Plack-1.0.tar.gz".into()));
        // a bare http(s) URL is an archive URL, a forge's too: never a repository
        assert_eq!(src("https://x.org/Foo-1.tar.gz"), Source::Url("https://x.org/Foo-1.tar.gz".into()));
        assert_eq!(src("https://github.com/me/Foo/archive/v1.tar.gz"), Source::Url("https://github.com/me/Foo/archive/v1.tar.gz".into()));
        assert_eq!(src("git+https://github.com/me/Foo"), Source::Git { url: "https://github.com/me/Foo".into(), git_ref: None });
        assert_eq!(src("git+git@github.com:me/Foo.git#feature/foo"), Source::Git { url: "git@github.com:me/Foo.git".into(), git_ref: Some("feature/foo".into()) });
        assert_eq!(src("git+ssh://git@host/r#v1"), Source::Git { url: "ssh://git@host/r".into(), git_ref: Some("v1".into()) });
        assert_eq!(src("git+file:///srv/r.git"), Source::Git { url: "file:///srv/r.git".into(), git_ref: None });
        assert_eq!(src("git+https://u@host/r#a#b"), Source::Git { url: "https://u@host/r".into(), git_ref: Some("a#b".into()) });
        // Foo@SOURCE: split at the first @
        assert_eq!(parse_lib("Foo@git+git@host:me/Foo.git#v1"), Ok(Target::Named { name: "Foo".into(), source: Source::Git { url: "git@host:me/Foo.git".into(), git_ref: Some("v1".into()) } }));
        assert_eq!(parse_lib("Foo@dist:ETHER/Foo-1.tar.gz"), Ok(Target::Named { name: "Foo".into(), source: Source::Dist("ETHER/Foo-1.tar.gz".into()) }));
        assert_eq!(parse_lib("Foo@https://x.org/Foo-1.tar.gz"), Ok(Target::Named { name: "Foo".into(), source: Source::Url("https://x.org/Foo-1.tar.gz".into()) }));
        assert_eq!(parse_lib("Foo@v1.2.3"), Ok(Target::Module { name: "Foo".into(), version: Some("== v1.2.3".into()) }));
    }

    #[test]
    fn diagnostics() {
        assert!(err("./no-such-dir-for-caravan").contains("no such file or directory"));
        let e = err("AUTHOR/Foo-1.0.tar.gz");
        assert!(e.contains("./AUTHOR/Foo-1.0.tar.gz") && e.contains("dist:AUTHOR/Foo-1.0.tar.gz"), "{e}");
        let e = err("vendor/Foo-1.0.tar.gz");
        assert!(e.contains("./vendor/Foo-1.0.tar.gz") && !e.contains("dist:"), "{e}");
        assert!(err("Foo-1.0.tar.gz").contains("./Foo-1.0.tar.gz"));
        assert!(err("dsit:AUTHOR/Foo-1.0.tar.gz").contains("Did you mean dist:?"));
        assert!(err("foo:bar").contains("unknown source kind foo:"));
        assert!(err("dist+AUTHOR/Foo-1.0.tar.gz").contains("write it as dist:AUTHOR/Foo-1.0.tar.gz"));
        assert_eq!(err("file:x.tar.gz"), "file:x.tar.gz: a local archive or directory is written as a path: ./x.tar.gz");
        assert_eq!(err("dir:../x"), "dir:../x: a local archive or directory is written as a path: ../x");
        assert_eq!(err("file+x.tar.gz"), "file+x.tar.gz: a local archive or directory is written as a path: ./x.tar.gz");
        assert!(err("git:https://host/r").contains("write it as git+https://host/r"));
        assert!(err("url+https://x/Foo.tar.gz").contains("on its own: https://x/Foo.tar.gz"));
        assert!(err("git://host/repo").contains("git+git://host/repo"));
        assert!(err("ssh://host/repo").contains("git+ssh://host/repo"));
        assert!(err("git@github.com:me/Foo.git").contains("git+git@github.com:me/Foo.git"));
        // a repository's URL without git+, the old spellings too
        assert_eq!(err("https://github.com/me/Foo.git"), "https://github.com/me/Foo.git: a repository needs git+ before it: git+https://github.com/me/Foo.git");
        assert_eq!(err("https://github.com/me/Foo.git@v1"), "https://github.com/me/Foo.git@v1: a repository needs git+ before it: git+https://github.com/me/Foo.git#v1");
        assert_eq!(err("git://host/Foo.git@v1"), "git://host/Foo.git@v1: a repository needs git+ before it: git+git://host/Foo.git#v1");
        assert_eq!(err("git+https://github.com/me/Foo.git@v1"), "git+https://github.com/me/Foo.git@v1: write the ref after #: git+https://github.com/me/Foo.git#v1");
        assert!(matches!(src("git+git@github.com:me/Foo.git"), Source::Git { .. }), "a user@ before the host isn't a ref");
        // cpanm's file name for a module
        assert_eq!(err("lib/Foo/Bar.pm"), "lib/Foo/Bar.pm: write it as a module: Foo::Bar");
        // a module as perl names its file
        assert_eq!(parse_lib("Foo/Bar.pm"), Ok(Target::Module { name: "Foo::Bar".into(), version: None }));
        assert_eq!(parse_lib("Foo.pm"), Ok(Target::Module { name: "Foo".into(), version: None }));
        assert_eq!(parse_lib("Foo/Bar.pm@1.0"), parse_lib("Foo::Bar@1.0"));
        assert!(matches!(parse_lib("Foo/Bar.pm@."), Ok(Target::Named { ref name, source: Source::Dir(_) }) if name == "Foo::Bar"));
        assert_eq!(module_file("Foo/Bar.pm"), "Foo::Bar");
        assert_eq!(module_file("lib/Foo/Bar.pm"), "lib/Foo/Bar.pm");
        assert_eq!(module_file("./Foo/Bar.pm"), "./Foo/Bar.pm");
        assert_eq!(module_file("Foo//Bar.pm"), "Foo//Bar.pm");
        assert_eq!(module_file("Foo-Bar/Baz.pm"), "Foo-Bar/Baz.pm");
        assert_eq!(err("/x/Foo.pm"), "/x/Foo.pm: write it as a module: x::Foo");
        assert_eq!(err("./lib/Foo/Bar.pm"), "./lib/Foo/Bar.pm: write it as a module: Foo::Bar");
        assert_eq!(err("file:///tmp/x.tar.gz"), "file:///tmp/x.tar.gz: a local archive or directory is written as a path: /tmp/x.tar.gz");
        assert!(err("git+https://host/repo#").contains("no ref after #"));
        assert!(err("git+Foo").contains("isn't a repository URL"));
        assert!(err("dist:").contains("needs a PAUSE path"));
        assert!(err("dist:./x.tar.gz").contains("isn't a PAUSE path"));
        assert_eq!(err("ftp://mirror.example.org/Foo-1.0.tar.gz"), "ftp://mirror.example.org/Foo-1.0.tar.gz: FTP isn't supported; use an http(s) URL");
        assert_eq!(err("Foo=https://x.org/Foo-1.tar.gz"), "Foo=https://x.org/Foo-1.tar.gz: for a source, write Foo@https://x.org/Foo-1.tar.gz");
        assert_eq!(err("Foo=https://x.org/Foo.git@v1"), "Foo=https://x.org/Foo.git@v1: for a source, write Foo@git+https://x.org/Foo.git#v1");
        assert_eq!(err("Foo=3"), "Foo=3: for a version, write Foo@3 or 'Foo==3'");
        assert_eq!(err("Foo=>3"), "Foo=>3: did you mean 'Foo>=3'?");
        assert!(err("Foo@stable").contains("isn't a version or a source"));
        assert!(err("lib@lib").contains("isn't a version or a source"));
        let e = err("Foo@vendor/x.tar.gz");
        assert!(e.contains("Foo@./vendor/x.tar.gz"), "{e}");
        let e = err("Foo@ETHER/Foo-1.tar.gz");
        assert!(e.contains("Foo@./ETHER/Foo-1.tar.gz") && e.contains("Foo@dist:ETHER/Foo-1.tar.gz"), "{e}");
    }

    #[test]
    fn paths() {
        let d = std::env::temp_dir().join(format!("caravan-target-{}", std::process::id()));
        std::fs::create_dir_all(d.join("fork")).unwrap();
        std::fs::write(d.join("X-1.tar.gz"), "").unwrap();
        let p = |s: &str| format!("{}/{s}", d.display());
        // a path as written: a directory, or an archive, by what's there
        assert_eq!(src(&p("fork")), Source::Dir(d.join("fork")));
        assert_eq!(src(&p("X-1.tar.gz")), Source::File(d.join("X-1.tar.gz")));
        assert!(err(&p("missing")).contains("no such file or directory"));
        // a path, not a URI: %20 is literal
        assert!(err(&p("a%20b.tar.gz")).contains("no such file or directory"));
        // Foo@PATH
        assert_eq!(parse_lib(&format!("Foo@{}", p("fork"))), Ok(Target::Named { name: "Foo".into(), source: Source::Dir(d.join("fork")) }));
        // a module, whatever has its name here
        assert_eq!(parse_lib("lib"), Ok(Target::Module { name: "lib".into(), version: None }));
        // . and .. are paths
        assert!(matches!(src("."), Source::Dir(_)));
        assert!(matches!(src(".."), Source::Dir(_)));
        assert!(matches!(parse_lib("Foo@."), Ok(Target::Named { source: Source::Dir(_), .. })));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn windows_drive_letters() {
        // a drive letter is never a source kind
        assert!(cfg!(windows) || err("C:\\dists\\Foo.tar.gz").contains("a Windows path"));
        assert!(!err("C:\\dists\\Foo.tar.gz").contains("unknown source kind"));
    }

    #[test]
    fn add_targets() {
        let add = |s: &str| parse_add(s, |_| Some("Try::Tiny".into()));
        let (t, s) = add("Try::Tiny@dist:ETHER/Try-Tiny-0.29.tar.gz").unwrap();
        assert_eq!(t, Target::Module { name: "Try::Tiny".into(), version: None });
        assert_eq!(s, Some(Source::Dist("ETHER/Try-Tiny-0.29.tar.gz".into())));
        assert!(add("Foo@https://example.org/Foo-1.tar.gz").unwrap().1.is_some());
        assert!(add("Foo@https://example.org/get?id=42&a=b").is_ok());
        assert_eq!(add("Foo==3").unwrap().0, Target::Module { name: "Foo".into(), version: Some("== 3".into()) });
        assert_eq!(add("Foo@3").unwrap().0, Target::Module { name: "Foo".into(), version: Some("== 3".into()) });
        assert_eq!(add("Foo=3").unwrap_err(), "Foo=3: for a version, write Foo@3 or 'Foo==3'");
        assert_eq!(add("Foo=1.2").unwrap_err(), "Foo=1.2: for a version, write Foo@1.2 or 'Foo==1.2'");
        assert_eq!(add("Foo=>3").unwrap_err(), "Foo=>3: did you mean 'Foo>=3'?");
        assert_eq!(add("Foo=<3").unwrap_err(), "Foo=<3: did you mean 'Foo<=3'?");
        assert_eq!(add("Foo=./fork").unwrap_err(), "Foo=./fork: for a source, write Foo@./fork");
        assert!(add("Foo@../no-such-fork-for-caravan").unwrap_err().contains("no such file or directory"));
        let e = add("Foo@vendor/Foo-1.tar.gz").unwrap_err();
        assert!(e.contains("Foo@./vendor/Foo-1.tar.gz") && !e.contains("dist:"), "{e}");
        let e = add("Foo@ETHER/Foo-1.tar.gz").unwrap_err();
        assert!(e.contains("Foo@./ETHER/Foo-1.tar.gz") && e.contains("Foo@dist:ETHER/Foo-1.tar.gz"), "{e}");
        assert!(add("Foo@stable").unwrap_err().contains("isn't a version or a source"));
        assert_eq!(add("https://github.com/me/Foo.git@v1").unwrap_err(), "https://github.com/me/Foo.git@v1: a repository needs git+ before it, and caravan add needs the module's name\nhelp: caravan add Its::Module@git+https://github.com/me/Foo.git#v1");
        assert_eq!(add("Foo=https://github.com/me/Foo.git@v1").unwrap_err(), "Foo=https://github.com/me/Foo.git@v1: for a source, write Foo@git+https://github.com/me/Foo.git#v1");
        assert_eq!(add("Foo@https://github.com/me/Foo.git@v1").unwrap_err(), "Foo@https://github.com/me/Foo.git@v1: a repository needs git+ before it: Foo@git+https://github.com/me/Foo.git#v1");
        let e = add("dist:ETHER/Try-Tiny-0.29.tar.gz").unwrap_err();
        assert!(e.contains("needs the module name") && e.contains("help: caravan add Try::Tiny@dist:ETHER/Try-Tiny-0.29.tar.gz"), "{e}");
    }

    #[test]
    fn pause_paths() {
        assert_eq!(pause_path("MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("M/MI/MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("Plack"), None);
        assert_eq!(pause_path("JV/Getopt-Long-2.39.tar.gz").as_deref(), Some("JV/Getopt-Long-2.39.tar.gz"));
    }

    #[test]
    fn front_ends_keep_their_spellings() {
        assert_eq!(legacy("https://x/y.git@main"), Target::Source(Source::Git { url: "https://x/y.git".into(), git_ref: Some("main".into()) }));
        assert_eq!(legacy("MIYAGAWA/Plack-1.0.tar.gz"), Target::Source(Source::Dist("MIYAGAWA/Plack-1.0.tar.gz".into())));
        assert_eq!(legacy("https://x/Foo-1.tar.gz"), Target::Source(Source::Url("https://x/Foo-1.tar.gz".into())));
        assert_eq!(legacy("Foo~>= 1"), Target::Module { name: "Foo".into(), version: Some(">= 1".into()) });
        assert_eq!(legacy("Foo::Bar"), Target::Module { name: "Foo::Bar".into(), version: None });
        assert_eq!(legacy("git://x/y.git@abc"), Target::Source(Source::Git { url: "git://x/y.git".into(), git_ref: Some("abc".into()) }));
        assert_eq!(legacy("git@github.com:a/b.git@v1"), Target::Source(Source::Git { url: "git@github.com:a/b.git".into(), git_ref: Some("v1".into()) }));
        assert_eq!(legacy("https://github.com/a/b.git"), Target::Source(Source::Git { url: "https://github.com/a/b.git".into(), git_ref: None }));
        // a bare word is a module, with a directory of its name here or not
        assert_eq!(legacy("lib"), Target::Module { name: "lib".into(), version: None });
    }
}
