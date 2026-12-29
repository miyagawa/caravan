//! An archive from public CPAN against PAUSE's signature, before its hash is first recorded
//! in cpanfile.snapshot.sha256.
//!
//! PAUSE writes a CHECKSUMS file for each author directory, with every file's sha256, and
//! signs it (an OpenPGP clear-signature). The keys are built into caravan (`pause_keys`), so
//! whoever answers for www.cpan.org can't make one that passes, whichever host sent it.
//!
//! * Listed with the archive's sha256: checked. With another one: refused.
//! * A CHECKSUMS file whose signature doesn't verify, or is by a key caravan doesn't have:
//!   refused. So is one for another directory (`cpan_path`): an author could serve their own.
//! * Not listed: PAUSE takes a file out when it's deleted from CPAN, and BackPAN has no
//!   signed list of its own. MetaCPAN's sha256 for the release decides, which isn't signed.
//!   A release uploaded after the CHECKSUMS file was signed is refused: that's an old
//!   file, sent again to hide what a newer one says.
//!
//! The files are kept in the cache directory. A PAUSE path names one archive for good, so a
//! kept file that lists the archive answers with no request; else it's asked for again,
//! once a run, with a conditional request. Every read checks the signature.

use crate::cooldown::{web, Listed};
use crate::http::Http;
use crate::pause_keys::KEYS;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Where CHECKSUMS files come from, in order: the next one when a host can't be reached or
/// its copy is behind. The signature says it's PAUSE's, so any host will do.
const HOSTS: [&str; 2] = ["https://www.cpan.org", "https://cpan.metacpan.org"];

/// On unless CARAVAN_NO_SIGNATURES is set. The tests' stand-in CPAN (CARAVAN_TEST_WEB) isn't signed,
/// unless they give the key it's signed with.
pub fn enabled() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    std::env::var_os("CARAVAN_NO_SIGNATURES").is_none_or(|v| v.is_empty() || v == "0") && (!set("CARAVAN_TEST_WEB") || test_key().is_some())
}

/// What says an archive's sha256 is right
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// PAUSE's signed CHECKSUMS
    Signed,
    /// MetaCPAN alone: the release isn't in CHECKSUMS (deleted from CPAN)
    MetaCpan,
    /// nothing: offline, with no kept CHECKSUMS that lists it
    Not,
}

/// Why an archive isn't recorded
#[derive(Clone, Debug)]
pub struct Refused {
    pub why: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// its bytes are others than PAUSE's (or MetaCPAN's) sha256 says: a bad copy in the
    /// download cache could be the reason
    Mismatch,
    /// the CHECKSUMS file isn't one PAUSE signed for the directory
    BadSums,
    /// neither PAUSE's CHECKSUMS nor MetaCPAN has it
    Unknown,
    /// what would say couldn't be reached, or is behind
    Unavailable,
}

fn refused<T>(kind: Kind, why: String) -> Result<T, Refused> {
    Err(Refused { why, kind })
}

type Answer = Arc<OnceLock<Result<Checked, Refused>>>;
/// this run's answers, by PAUSE path and sha256
static ANSWERS: Mutex<Option<HashMap<(String, String), Answer>>> = Mutex::new(None);

/// Whether `uri` is an archive on public CPAN, whose CHECKSUMS PAUSE signs
pub fn covers(uri: &str) -> bool {
    crate::indexes::public_cpan(uri)
}

/// Check the archive of `pathname` (A/AU/AUTHOR/Foo-1.0.tar.gz) from public CPAN, whose hash
/// is `sha256`. Asked once a run for each.
pub fn check(http: &Http, cache_dir: &Path, pathname: &str, sha256: &str) -> Result<Checked, Refused> {
    let path = crate::dist::expand_pause_path(pathname);
    let cell = ANSWERS.lock().unwrap().get_or_insert_with(Default::default).entry((path.clone(), sha256.to_string())).or_default().clone();
    cell.get_or_init(|| {
        let r = check_now(http, cache_dir, &path, sha256, crate::sources::current().mode == crate::sources::Mode::Offline);
        crate::trace::mark(|| match &r {
            Ok(c) => format!("{path}: sha256 {c:?}"),
            Err(e) => format!("{path}: {}", e.why),
        });
        r
    })
    .clone()
}

/// Whether public CPAN's part of the download cache has the archive of `path` with this sha256
pub fn kept_archive(cache_dir: &Path, path: &str, sha256: &str) -> bool {
    crate::engine::mirror_archive(cache_dir, "https://www.cpan.org", &crate::dist::expand_pause_path(path)).filter(|f| f.is_file()).and_then(|f| crate::perls::sha256_file(&f).ok()).is_some_and(|h| h == sha256)
}

/// `check` for a build made before, of an archive whose hash is `sha256`. None when its archive
/// isn't public CPAN's. A build an older caravan made doesn't say, nor does one from a mirror:
/// if the download cache has the archive from public CPAN, it's that. Else, in a project with
/// no other source (`only_public`), it's to be CPAN's release too, unless CPAN never had
/// one at its path.
pub fn check_build(http: &Http, cache_dir: &Path, a: &crate::store::Artifact, sha256: &str, only_public: bool) -> Option<Result<Checked, Refused>> {
    let known = a.cpan_archive() || kept_archive(cache_dir, a.pathname(), sha256);
    if !known && !only_public {
        return None;
    }
    // a private index in place of public CPAN: no public host is asked about a build
    let asks = crate::sources::current().allows(crate::sources::Service::ReleaseData);
    let r = if asks { check(http, cache_dir, a.pathname(), sha256) } else { check_now(http, cache_dir, &crate::dist::expand_pause_path(a.pathname()), sha256, true) };
    match r {
        Err(e) if !known && e.kind == Kind::Unknown => None,
        r => Some(r),
    }
}

/// `check`, with nothing asked of the network when `offline`
pub fn check_now(http: &Http, cache_dir: &Path, path: &str, sha256: &str, offline: bool) -> Result<Checked, Refused> {
    let Some((dir, file)) = path.rsplit_once('/').filter(|(d, f)| !f.is_empty() && d.split('/').count() >= 3 && d.split('/').all(|c| !c.is_empty() && c != "." && c != "..")) else {
        return refused(Kind::Unknown, format!("{path} isn't a PAUSE path, so its signed CHECKSUMS can't be found"));
    };
    let kept = kept_sums(cache_dir, dir);
    match kept.as_ref().and_then(|k| k.files.get(file)).and_then(|l| l.sha256.as_deref()) {
        Some(want) if want.eq_ignore_ascii_case(sha256) => return Ok(Checked::Signed),
        // a PAUSE path names one archive for good
        Some(want) => return Err(mismatch(file, "PAUSE's signed CHECKSUMS", want, sha256)),
        _ if offline => return Ok(Checked::Not),
        _ => {}
    }
    let mut failed = vec![];
    let mut no_word = None;
    let mut metacpan = None;
    for host in HOSTS {
        let sums = match current(http, cache_dir, host, dir) {
            Ok(s) => s,
            Err(NoSums::Bad(why)) => return refused(Kind::BadSums, format!("{file} can't be checked: {why}")),
            Err(NoSums::Unavailable(why)) => {
                failed.push(why);
                continue;
            }
        };
        if let Some(l) = sums.files.get(file) {
            return match l.sha256.as_deref() {
                Some(want) if want.eq_ignore_ascii_case(sha256) => Ok(Checked::Signed),
                Some(want) => Err(mismatch(file, "PAUSE's signed CHECKSUMS", want, sha256)),
                None => refused(Kind::BadSums, format!("{file} can't be checked: PAUSE's signed CHECKSUMS has no sha256 for it")),
            };
        }
        let r = metacpan.get_or_insert_with(|| metacpan_release(http, path, file));
        let (want, date) = match r {
            Ok(r) => r,
            // the next host's CHECKSUMS may be newer, and list it
            Err((kind, why)) => {
                no_word = Some((*kind, format!("{file} isn't in PAUSE's signed CHECKSUMS for {dir}, and {why}")));
                continue;
            }
        };
        if *date > sums.signed {
            failed.push(format!("{host}'s CHECKSUMS for {dir} was signed before {file} was uploaded"));
            continue;
        }
        if !want.eq_ignore_ascii_case(sha256) {
            return Err(mismatch(file, "MetaCPAN", want, sha256));
        }
        return Ok(Checked::MetaCpan);
    }
    if let Some((kind, why)) = no_word {
        return refused(kind, why);
    }
    refused(Kind::Unavailable, format!("{file} can't be checked against PAUSE's signed CHECKSUMS: {}. If it was uploaded just now, try again in a few minutes. CARAVAN_NO_SIGNATURES=1 installs without this check", failed.join("; ")))
}

fn mismatch(file: &str, whose: &str, want: &str, got: &str) -> Refused {
    Refused { why: format!("{file} doesn't match {whose} (expected sha256 {want}, got {got})"), kind: Kind::Mismatch }
}

/// MetaCPAN's sha256 for the release at `path`, and when it was uploaded; else why there's none
fn metacpan_release(http: &Http, path: &str, file: &str) -> Result<(String, u64), (Kind, String)> {
    let unknown = |why: &str| Err((Kind::Unknown, why.to_string()));
    let author = path.split('/').nth(2).unwrap_or_default();
    let release = crate::dist::DistnameInfo::new(path).distvname;
    let text = match http.get_string(&web(&format!("https://fastapi.metacpan.org/v1/release/{author}/{release}"))) {
        Ok(Some(t)) => t,
        Ok(None) => return unknown("MetaCPAN doesn't know it either"),
        Err(e) => return Err((Kind::Unavailable, format!("MetaCPAN can't be asked for its sha256: {e}"))),
    };
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| (Kind::Unavailable, format!("MetaCPAN's answer can't be read: {e}")))?;
    let r = if v["release"].is_object() { &v["release"] } else { &v };
    // Foo-1.0.zip beside Foo-1.0.tar.gz is one release there, with one archive's hash
    if r["archive"].as_str() != Some(file) {
        return unknown("MetaCPAN has no sha256 for it");
    }
    match (r["checksum_sha256"].as_str(), r["date"].as_str().and_then(crate::cooldown::parse_date)) {
        (Some(h), Some(d)) => Ok((h.to_string(), d)),
        _ => unknown("MetaCPAN has no sha256 and upload date for it"),
    }
}

/// An author directory's CHECKSUMS, its signature checked
pub struct Sums {
    /// when it was signed (seconds since the epoch), as the signature says
    signed: u64,
    files: HashMap<String, Listed>,
}

/// Why a host gave no CHECKSUMS to go by
#[derive(Clone, Debug)]
enum NoSums {
    /// it couldn't be had: another host may have it
    Unavailable(String),
    /// it isn't PAUSE's
    Bad(String),
}

type SumsCell = Arc<OnceLock<Result<Arc<Sums>, NoSums>>>;
/// the CHECKSUMS files asked for this run, by host and directory
static CURRENT: Mutex<Option<HashMap<(String, String), SumsCell>>> = Mutex::new(None);

fn kept_file(cache_dir: &Path, dir: &str) -> PathBuf {
    cache_dir.join("checksums").join(dir.replace('/', "%"))
}

type KeptCell = Arc<OnceLock<Option<Arc<Sums>>>>;
/// the kept files read this run, by directory
static KEPT: Mutex<Option<HashMap<String, KeptCell>>> = Mutex::new(None);

/// The copy of `dir`'s CHECKSUMS an earlier run kept, read once a run
fn kept_sums(cache_dir: &Path, dir: &str) -> Option<Arc<Sums>> {
    let cell = KEPT.lock().unwrap().get_or_insert_with(Default::default).entry(dir.to_string()).or_default().clone();
    cell.get_or_init(|| load(&kept_file(cache_dir, dir), dir).ok().map(Arc::new)).clone()
}

/// `dir`'s CHECKSUMS as `host` has it now, asked for once a run
fn current(http: &Http, cache_dir: &Path, host: &str, dir: &str) -> Result<Arc<Sums>, NoSums> {
    let cell = CURRENT.lock().unwrap().get_or_insert_with(Default::default).entry((host.to_string(), dir.to_string())).or_default().clone();
    cell.get_or_init(|| fetch(http, cache_dir, host, dir).map(Arc::new)).clone()
}

fn fetch(http: &Http, cache_dir: &Path, host: &str, dir: &str) -> Result<Sums, NoSums> {
    let file = kept_file(cache_dir, dir);
    // a kept copy that can't be used is fetched whole, not asked about
    if file.exists() && load(&file, dir).is_err() {
        crate::http::forget_validators(&file);
    }
    let url = web(&format!("{host}/authors/id/{dir}/CHECKSUMS"));
    // a bad one never takes the kept copy's place
    let bad = Mutex::new(None);
    let look = |f: &Path| load(f, dir).map(|_| ()).inspect_err(|why| *bad.lock().unwrap() = Some(why.clone()));
    match http.mirror_checked(&url, &file, &look) {
        Ok(true) => load(&file, dir).map_err(NoSums::Bad),
        Ok(false) => Err(NoSums::Unavailable(format!("{host} has no CHECKSUMS for {dir}"))),
        Err(e) => Err(match bad.into_inner().unwrap() {
            Some(why) => NoSums::Bad(why),
            None => NoSums::Unavailable(format!("{host} can't be reached: {e}")),
        }),
    }
}

/// Read a CHECKSUMS file for `dir`: only what the signature covers counts
fn load(file: &Path, dir: &str) -> Result<Sums, String> {
    let text = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    read(&text, dir)
}

fn read(text: &[u8], dir: &str) -> Result<Sums, String> {
    let (body, signed) = verify(text).map_err(|why| format!("the CHECKSUMS for {dir} {why}"))?;
    let files = std::str::from_utf8(&body).ok().and_then(crate::cooldown::parse_checksums).ok_or_else(|| format!("the CHECKSUMS for {dir} can't be read"))?;
    if let Some(l) = files.values().find(|l| l.dir.as_deref() != Some(dir)) {
        return Err(format!("the CHECKSUMS for {dir} is for another directory ({})", l.dir.as_deref().unwrap_or("none given")));
    }
    Ok(Sums { signed, files })
}

/// CARAVAN_TEST_PAUSE_KEY="FINGERPRINT MODULUS" (hex) stands in for the built-in keys
fn test_key() -> Option<(String, Vec<u8>)> {
    let v = std::env::var("CARAVAN_TEST_PAUSE_KEY").ok()?;
    let (f, n) = v.split_once(' ')?;
    Some((f.to_ascii_uppercase(), unhex(n)?))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim().as_bytes();
    s.chunks(2).map(|c| std::str::from_utf8(c).ok().filter(|_| c.len() == 2).and_then(|c| u8::from_str_radix(c, 16).ok())).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02X}")).collect()
}

/// Verify a clear-signed message (RFC 4880 section 7) by one of PAUSE's keys: the text it signs
/// (dash-escapes undone) and when it was signed. Else what's wrong with it, as "the CHECKSUMS
/// ..." goes on. Reads only what PAUSE writes: one v4 RSA signature of a text document.
pub(crate) fn verify(message: &[u8]) -> Result<(Vec<u8>, u64), String> {
    let (body, armor) = split(message).ok_or("has no PGP signature")?;
    let packet = dearmor(&armor).ok_or("has a PGP signature that can't be read")?;
    let sig = Signature::parse(&packet).ok_or("has a PGP signature of a kind PAUSE doesn't make")?;
    let id = sig.issuer.ok_or("has a PGP signature that names no key")?;
    let (modulus, sha1) = match test_key() {
        Some((f, n)) if f.ends_with(&id) => (n, false),
        Some(_) => return Err(unknown_key(&id)),
        None => match KEYS.iter().find(|k| k.fingerprint.ends_with(&id)) {
            Some(k) if sig.created < u64::from(k.created) => return Err("has a PGP signature older than its key".into()),
            Some(k) => (unhex(k.modulus).ok_or("can't be checked")?, k.sha1),
            None => return Err(unknown_key(&id)),
        },
    };
    let params = match sig.hash {
        10 => &ring::signature::RSA_PKCS1_2048_8192_SHA512,
        8 => &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        2 if sha1 => &ring::signature::RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY,
        n => return Err(format!("has a PGP signature with a hash that isn't accepted (OpenPGP hash {n})")),
    };
    let mut signed = canonical(&body);
    signed.extend_from_slice(sig.hashed_part);
    signed.extend_from_slice(&[4, 0xff]);
    signed.extend_from_slice(&(sig.hashed_part.len() as u32).to_be_bytes());
    // the signature is a number: its leading zero bytes aren't sent
    let mut s = vec![0; modulus.len().checked_sub(sig.value.len()).ok_or("has a bad PGP signature")?];
    s.extend_from_slice(sig.value);
    ring::signature::RsaPublicKeyComponents { n: &modulus[..], e: &[1, 0, 1][..] }.verify(params, &signed, &s).map_err(|_| "has a bad PGP signature: it isn't what PAUSE signed")?;
    Ok((body, sig.created))
}

fn unknown_key(id: &str) -> String {
    format!("is signed with a key this Caravan doesn't know ({id}). PAUSE changes its signing key every year: update Caravan")
}

/// A clear-signed message's text (dash-escapes undone, `\n` line ends) and its signature's
/// armor lines. What comes before or after the message isn't signed, and is left out.
fn split(message: &[u8]) -> Option<(Vec<u8>, Vec<&[u8]>)> {
    let mut lines = message.split(|&b| b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    lines.find(|l| *l == b"-----BEGIN PGP SIGNED MESSAGE-----")?;
    // the Hash: headers, then an empty line. Anything else there isn't covered by the signature
    loop {
        match lines.next()? {
            b"" => break,
            l if l.starts_with(b"Hash: ") => {}
            _ => return None,
        }
    }
    let mut body: Vec<u8> = vec![];
    loop {
        let l = lines.next()?;
        if l == b"-----BEGIN PGP SIGNATURE-----" {
            break;
        }
        match l.strip_prefix(b"- ") {
            Some(l) => body.extend_from_slice(l),
            None if l.starts_with(b"-") => return None,
            None => body.extend_from_slice(l),
        }
        body.push(b'\n');
    }
    let armor: Vec<&[u8]> = lines.by_ref().take_while(|l| *l != b"-----END PGP SIGNATURE-----").collect();
    Some((body, armor))
}

/// What a text signature covers: the lines without trailing spaces and tabs, ended by CRLF, but
/// the last one
fn canonical(body: &[u8]) -> Vec<u8> {
    let body = body.strip_suffix(b"\n").unwrap_or(body);
    let mut out = Vec::with_capacity(body.len() + body.len() / 30);
    for (i, l) in body.split(|&b| b == b'\n').enumerate() {
        if i > 0 {
            out.extend_from_slice(b"\r\n");
        }
        let end = l.iter().rposition(|b| !matches!(b, b' ' | b'\t' | b'\r')).map_or(0, |i| i + 1);
        out.extend_from_slice(&l[..end]);
    }
    out
}

/// The bytes of an ASCII-armored block: its headers skipped, its checksum line left out (the
/// signature itself says whether the bytes are right)
fn dearmor(lines: &[&[u8]]) -> Option<Vec<u8>> {
    let start = lines.iter().position(|l| l.iter().all(u8::is_ascii_whitespace))? + 1;
    let (mut out, mut acc, mut bits) = (vec![], 0u32, 0);
    for &c in lines[start..].iter().take_while(|l| !l.starts_with(b"=")).flat_map(|l| l.iter()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b' ' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// A v4 RSA signature packet of a text document (RFC 4880 section 5.2.3)
struct Signature<'a> {
    hash: u8,
    created: u64,
    /// the end of the key's fingerprint, in hex: all of it, or the key ID
    issuer: Option<String>,
    /// the part of the packet the signature covers
    hashed_part: &'a [u8],
    value: &'a [u8],
}

impl Signature<'_> {
    fn parse(packet: &[u8]) -> Option<Signature<'_>> {
        let p = sole_signature_packet(packet)?;
        // version 4, a text document, RSA
        if p.get(..3)? != [4, 1, 1] {
            return None;
        }
        let hashed_len = be16(p, 4)?;
        let hashed_end = 6 + hashed_len;
        let hashed = p.get(6..hashed_end)?;
        let unhashed_len = be16(p, hashed_end)?;
        let unhashed = p.get(hashed_end + 2..hashed_end + 2 + unhashed_len)?;
        // the first 16 bits of the digest, then the value: its length in bits, and it
        let at = hashed_end + 2 + unhashed_len + 2;
        let len = be16(p, at)?.div_ceil(8);
        let value = p.get(at + 2..at + 2 + len)?;
        if at + 2 + len != p.len() {
            return None;
        }
        let (mut created, mut issuer) = (None, None);
        for (kind, body) in subpackets(hashed)? {
            match (kind & 0x7f, body) {
                (2, b) => created = Some(u64::from(u32::from_be_bytes(b.try_into().ok()?))),
                (16, b) if b.len() == 8 && issuer.is_none() => issuer = Some(hex(b)),
                (33, [4, f @ ..]) if f.len() == 20 => issuer = Some(hex(f)),
                // marked critical, and not one read here
                _ if kind & 0x80 != 0 => return None,
                _ => {}
            }
        }
        // which key to try can come from the part that isn't signed: another key fails
        for (kind, body) in subpackets(unhashed)? {
            if kind & 0x7f == 16 && body.len() == 8 && issuer.is_none() {
                issuer = Some(hex(body));
            }
        }
        Some(Signature { hash: p[3], created: created?, issuer, hashed_part: &p[..hashed_end], value })
    }
}

fn be16(p: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(p.get(at..at + 2)?.try_into().ok()?)))
}

/// The body of the one packet in `p`, a signature
fn sole_signature_packet(p: &[u8]) -> Option<&[u8]> {
    let tag = *p.first()?;
    let (kind, at, len) = if tag & 0xc0 == 0xc0 {
        let (len, n) = length(p.get(1..)?)?;
        (tag & 0x3f, 1 + n, len)
    } else if tag & 0xc0 == 0x80 {
        let n = match tag & 3 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return None,
        };
        (tag >> 2 & 0xf, 1 + n, p.get(1..1 + n)?.iter().fold(0usize, |a, &b| a << 8 | usize::from(b)))
    } else {
        return None;
    };
    let body = p.get(at..)?;
    (kind == 2 && body.len() == len).then_some(body)
}

/// A new-format packet's or a subpacket's length, and how many bytes said it
fn length(p: &[u8]) -> Option<(usize, usize)> {
    match *p.first()? {
        n @ 0..=191 => Some((usize::from(n), 1)),
        n @ 192..=223 => Some((((usize::from(n) - 192) << 8) + usize::from(*p.get(1)?) + 192, 2)),
        255 => Some((u32::from_be_bytes(p.get(1..5)?.try_into().ok()?) as usize, 5)),
        // a partial length, which a signature doesn't have (224-254 are lengths of two bytes in
        // a subpacket, longer than any PAUSE writes)
        _ => None,
    }
}

/// A signature's subpackets: type (its high bit: critical) and body
fn subpackets(mut p: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut out = vec![];
    while !p.is_empty() {
        let (len, n) = length(p)?;
        let body = p.get(n..n.checked_add(len)?)?;
        let (&kind, rest) = body.split_first()?;
        out.push((kind, rest));
        p = &p[n + len..];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // real files: www.cpan.org's, signed in 2026 (SHA-512) and 2022 (SHA-1)
    const NEW: &[u8] = include_bytes!("testdata/CHECKSUMS.sha512");
    const OLD: &[u8] = include_bytes!("testdata/CHECKSUMS.sha1");

    fn dir_of(text: &[u8]) -> String {
        let t = std::str::from_utf8(text).unwrap();
        t.split("'cpan_path' => '").nth(1).unwrap().split('\'').next().unwrap().to_string()
    }

    fn replaced(text: &[u8], from: &str, to: &str) -> Vec<u8> {
        let t = std::str::from_utf8(text).unwrap();
        assert!(t.contains(from), "{from}");
        t.replacen(from, to, 1).into_bytes()
    }

    #[test]
    fn keys_have_their_fingerprints() {
        for k in KEYS {
            let n = unhex(k.modulus).unwrap();
            let mut p = vec![4];
            p.extend(k.created.to_be_bytes());
            p.push(1);
            p.extend(((n.len() * 8) as u16).to_be_bytes());
            p.extend(&n);
            p.extend([0, 17, 1, 0, 1]);
            let mut d = vec![0x99];
            d.extend((p.len() as u16).to_be_bytes());
            d.extend(p);
            assert_eq!(hex(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &d).as_ref()), k.fingerprint);
        }
    }

    #[test]
    fn real_files_verify() {
        for t in [NEW, OLD] {
            let s = read(t, &dir_of(t)).unwrap();
            assert!(!s.files.is_empty() && s.files.values().all(|l| l.sha256.as_ref().is_some_and(|h| h.len() == 64)));
            assert!(s.signed > 1_600_000_000);
            // CRLF line ends sign the same
            let crlf = String::from_utf8(t.to_vec()).unwrap().replace('\n', "\r\n");
            assert!(read(crlf.as_bytes(), &dir_of(t)).is_ok());
        }
    }

    #[test]
    fn changed_files_dont() {
        let dir = dir_of(NEW);
        let e = |t: &[u8]| read(t, &dir).err().unwrap();
        assert!(e(&replaced(NEW, "'sha256' => '", "'sha256' => 'f")).contains("bad PGP signature"));
        assert!(e(b"$cksum = {};\n").contains("no PGP signature"));
        let unsigned = std::str::from_utf8(NEW).unwrap().split("-----BEGIN PGP SIGNATURE-----").next().unwrap().to_string();
        assert!(e(unsigned.as_bytes()).contains("no PGP signature"));
        // an unsigned header line can't carry text
        assert!(e(&replaced(NEW, "Hash: SHA512\n", "Hash: SHA512\n$cksum = {};\n")).contains("no PGP signature"));
        // one file's signature on another's text
        let (n, o) = (std::str::from_utf8(NEW).unwrap(), std::str::from_utf8(OLD).unwrap());
        let mixed = format!("{}-----BEGIN PGP SIGNATURE-----{}", n.split("-----BEGIN PGP SIGNATURE-----").next().unwrap(), o.split("-----BEGIN PGP SIGNATURE-----").nth(1).unwrap());
        assert!(e(mixed.as_bytes()).contains("bad PGP signature"));
    }

    #[test]
    fn text_outside_the_signature_is_left_out() {
        let dir = dir_of(NEW);
        let forged = format!("$cksum = {{ 'Evil-1.0.tar.gz' => {{ 'cpan_path' => '{dir}', 'sha256' => '{}' }} }};\n", "0".repeat(64));
        for t in [[forged.as_bytes(), NEW].concat(), [NEW, forged.as_bytes()].concat()] {
            let s = read(&t, &dir).unwrap();
            assert!(!s.files.contains_key("Evil-1.0.tar.gz"));
        }
    }

    #[test]
    fn another_authors_file() {
        assert!(read(NEW, "A/AU/AUTHOR").err().unwrap().contains("another directory"));
    }

    #[test]
    fn unknown_keys() {
        // the issuer fingerprint and key ID of another key
        let t = std::str::from_utf8(NEW).unwrap();
        let (head, armor) = t.split_once("-----BEGIN PGP SIGNATURE-----\n").unwrap();
        let lines: Vec<&[u8]> = armor.lines().take_while(|l| !l.starts_with("-----")).map(str::as_bytes).collect();
        let mut p = dearmor(&lines).unwrap();
        let at = KEYS.iter().find_map(|k| p.windows(20).position(|w| w == unhex(k.fingerprint).unwrap())).unwrap();
        p[at + 19] ^= 1;
        let b64 = |b: &[u8]| -> String {
            const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            b.chunks(3).flat_map(|c| { let v = (0..3).fold(0u32, |a, i| a << 8 | u32::from(*c.get(i).unwrap_or(&0))); (0..=c.len()).map(move |i| A[(v >> (18 - 6 * i) & 63) as usize] as char) }).collect()
        };
        let t = format!("{head}-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n", b64(&p));
        assert!(read(t.as_bytes(), &dir_of(NEW)).err().unwrap().contains("update Caravan"));
    }
}
