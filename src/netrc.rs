//! A mirror's login from `~/.netrc` (or the file `$NETRC` names), as curl reads it, so a
//! DarkPAN's password needn't be in the mirror url (cpanminus #302, #258).
//!
//! Only `machine` entries are used: a `default` entry would send its password to every
//! host caravan asks (cpanmetadb, MetaCPAN, GitHub), so it's skipped. A file that others can
//! read is skipped too, as ftp and Python's netrc module skip one, and caravan says so the first
//! time it would have used it.

use std::path::PathBuf;

#[derive(Default)]
pub struct Netrc {
    /// the file, as it's named in a warning
    path: PathBuf,
    entries: Vec<Entry>,
    /// why the file's passwords aren't used (its permissions), if they aren't
    refused: Option<String>,
}

#[derive(Debug, PartialEq)]
struct Entry {
    machine: String,
    login: String,
    password: Option<String>,
}

/// A login found for a host
pub enum Found<'a> {
    Login { login: &'a str, password: &'a str },
    /// there is one, but the file's permissions keep it from being used: why
    Refused { path: &'a std::path::Path, why: &'a str },
}

impl Netrc {
    /// A .netrc's text, as if read from a file only its owner can read
    #[cfg(fuzzing)]
    pub(crate) fn from_text(text: &str) -> Netrc {
        Netrc { entries: parse(text), path: PathBuf::new(), refused: None }
    }

    /// The machines it has entries for
    #[cfg(fuzzing)]
    pub(crate) fn machines(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.machine.as_str()).collect()
    }

    /// The file `NETRC` names, else `$HOME/.netrc`; no file (or no HOME) is an empty one.
    /// A `NETRC` that can't be read is said once.
    pub fn load(env: &dyn Fn(&str) -> Option<String>) -> Netrc {
        let named = env("NETRC").filter(|v| !v.is_empty());
        let Some(path) = named.clone().or_else(|| env("HOME").filter(|h| !h.is_empty()).map(|h| format!("{h}/.netrc"))).map(PathBuf::from) else {
            return Netrc::default();
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                if named.is_some() {
                    eprintln!("! NETRC={}: {e}; leaving it out", path.display());
                }
                return Netrc::default();
            }
        };
        let refused = others_can_read(&path).then(|| "others can read it (chmod 600 it)".to_string());
        Netrc { entries: parse(&text), path, refused }
    }

    /// The login for `host` (and the user `user`, when the url names one), as curl picks it:
    /// the first `machine` entry for the host (in any case) that has a password
    pub fn lookup(&self, host: &str, user: Option<&str>) -> Option<Found<'_>> {
        let host = host.trim_end_matches('.');
        let e = self.entries.iter().find(|e| e.machine.eq_ignore_ascii_case(host) && user.is_none_or(|u| e.login == u) && e.password.is_some())?;
        Some(match &self.refused {
            Some(why) => Found::Refused { path: &self.path, why },
            None => Found::Login { login: &e.login, password: e.password.as_deref().unwrap_or_default() },
        })
    }
}

#[cfg(unix)]
fn others_can_read(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
fn others_can_read(_: &std::path::Path) -> bool {
    false
}

/// The entries of a .netrc: tokens split by white space, a token in double quotes with `\`
/// escapes (curl 7.84), `#` to the end of the line a comment, and a `macdef`'s lines (up to
/// an empty one) skipped
fn parse(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = vec![];
    let mut tokens = Tokens { s: text, i: 0 };
    // the entry being read; None for a `default` one (read and dropped)
    let mut current: Option<Option<Entry>> = None;
    let value = |tokens: &mut Tokens| tokens.next().unwrap_or_default();
    while let Some(t) = tokens.next() {
        match t.as_str() {
            "machine" => {
                entries.extend(current.take().flatten());
                current = Some(Some(Entry { machine: value(&mut tokens), login: String::new(), password: None }));
            }
            "default" => {
                entries.extend(current.take().flatten());
                current = Some(None);
            }
            "login" => {
                let v = value(&mut tokens);
                if let Some(Some(e)) = current.as_mut() {
                    e.login = v;
                }
            }
            "password" => {
                let v = value(&mut tokens);
                if let Some(Some(e)) = current.as_mut() {
                    e.password = Some(v);
                }
            }
            "account" => {
                value(&mut tokens);
            }
            "macdef" => {
                value(&mut tokens);
                tokens.skip_macro();
            }
            _ => {}
        }
    }
    entries.extend(current.flatten());
    entries
}

struct Tokens<'a> {
    s: &'a str,
    i: usize,
}

impl Tokens<'_> {
    fn next(&mut self) -> Option<String> {
        let b = self.s.as_bytes();
        loop {
            while self.i < b.len() && b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.i < b.len() && b[self.i] == b'#' {
                while self.i < b.len() && b[self.i] != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            break;
        }
        if self.i >= b.len() {
            return None;
        }
        let mut out = String::new();
        if b[self.i] == b'"' {
            let mut chars = self.s[self.i + 1..].char_indices();
            let mut end = self.s.len();
            while let Some((j, c)) = chars.next() {
                match c {
                    '"' => {
                        end = self.i + 1 + j + 1;
                        break;
                    }
                    '\\' => match chars.next().map(|(_, c)| c) {
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('t') => out.push('\t'),
                        Some(c) => out.push(c),
                        None => {}
                    },
                    c => out.push(c),
                }
            }
            self.i = end;
        } else {
            let start = self.i;
            while self.i < b.len() && !b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            out.push_str(&self.s[start..self.i]);
        }
        Some(out)
    }

    /// past a `macdef`'s body: the lines after its name, up to an empty line
    fn skip_macro(&mut self) {
        match self.s[self.i..].find("\n\n") {
            Some(n) => self.i += n + 2,
            None => self.i = self.s.len(),
        }
    }
}

/// `user:password` in base64, for `Authorization: Basic`
pub fn basic(login: &str, password: &str) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = format!("{login}:{password}").into_bytes();
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                out.push(ABC[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(machine: &str, login: &str, password: Option<&str>) -> Entry {
        Entry { machine: machine.into(), login: login.into(), password: password.map(Into::into) }
    }

    #[test]
    fn parses_as_curl_does() {
        let text = "# a comment\nmachine pan.example.com login alice password s3cret\n\
            machine other.example login bob # trailing comment\n  password \"with space \\\"q\\\"\"\n\
            macdef init\ncd /pub\nmachine fake login x password y\n\n\
            default login anon password guest\n\
            machine last.example password only\n";
        assert_eq!(parse(text), vec![e("pan.example.com", "alice", Some("s3cret")), e("other.example", "bob", Some("with space \"q\"")), e("last.example", "", Some("only"))]);
        assert_eq!(parse("machine a login b"), vec![e("a", "b", None)]);
        assert_eq!(parse(""), vec![]);
    }

    #[test]
    fn lookup() {
        let n = Netrc { entries: parse("machine h login a\nmachine H login b password pb\nmachine h login c password pc\ndefault login d password pd"), ..Netrc::default() };
        let got = |host, user| match n.lookup(host, user) {
            Some(Found::Login { login, password }) => Some(format!("{login}:{password}")),
            Some(Found::Refused { .. }) => Some("refused".into()),
            None => None,
        };
        assert_eq!(got("h", None).as_deref(), Some("b:pb"), "the first with a password, any case");
        assert_eq!(got("h.", Some("c")).as_deref(), Some("c:pc"), "the url's user");
        assert_eq!(got("h", Some("z")), None);
        assert_eq!(got("elsewhere", None), None, "no default entry");
        let refused = Netrc { refused: Some("others can read it".into()), ..n };
        assert!(matches!(refused.lookup("h", None), Some(Found::Refused { .. })));
        assert!(refused.lookup("elsewhere", None).is_none(), "said only for a host it has");
    }

    #[test]
    fn basic_auth() {
        assert_eq!(basic("Aladdin", "open sesame"), "QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(basic("a", "b"), "YTpi");
        assert_eq!(basic("ab", "c"), "YWI6Yw==");
    }
}
