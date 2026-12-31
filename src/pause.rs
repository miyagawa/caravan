//! An archive from public CPAN against its author directory's CHECKSUMS on www.cpan.org, before
//! its hash is first recorded in cpanfile.snapshot.sha256.
//!
//! By default, as CPAN.pm does: another sha256 there than the archive's is an error, and
//! anything else (not listed, no CHECKSUMS to be had) installs. That finds a damaged download or
//! a bad mirror, not a server that forges both files.
//!
//! With `verify-pause-signatures = true` (CPAN.pm's `check_sigs`), the archive must be listed in
//! a CHECKSUMS that PAUSE signed (an OpenPGP clear-signature) with a key built into caravan (`pause_keys`).
//! Anything else is an error, a key PAUSE changed to since included.
//!
//! The files are kept in the cache directory. A kept file that lists the archive with its hash
//! answers with no request; else it's asked for again, once a run, with a conditional request.

use crate::cooldown::{web, Listed};
use crate::http::Http;
use crate::pause_keys::KEYS;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const HOST: &str = "https://www.cpan.org";

/// Whether PAUSE's signature is required: CARAVAN_VERIFY_PAUSE_SIGNATURES, else the project's caravan.toml
/// (`install.verify-pause-signatures`), else not
pub fn required(toml: Option<&crate::caravan_toml::Config>) -> bool {
    let env = crate::caravan_toml::env_bool("CARAVAN_VERIFY_PAUSE_SIGNATURES").map(|b| (b, "CARAVAN_VERIFY_PAUSE_SIGNATURES".to_string()));
    crate::caravan_toml::pick("install.verify-pause-signatures", true, [env, toml.and_then(|c| c.layer(&c.verify_pause_signatures))], false, bool::to_string)
}

/// Why an archive isn't recorded
#[derive(Clone, Debug)]
pub struct Refused {
    pub why: String,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// its bytes are others than CHECKSUMS says: a bad copy in the download cache could be why
    Mismatch,
    /// PAUSE's signature, which is required, doesn't say it's right
    Unsigned,
    /// required, and CHECKSUMS couldn't be had
    Unavailable,
}

/// Whether `uri` is an archive on public CPAN, whose CHECKSUMS PAUSE writes
pub fn covers(uri: &str) -> bool {
    crate::indexes::public_cpan(uri)
}

/// Check the archive of `pathname` (A/AU/AUTHOR/Foo-1.0.tar.gz) from public CPAN, whose hash is
/// `sha256`; `required`: PAUSE's signature must say it's right. `offline` asks for nothing.
pub fn check(http: &Http, cache_dir: &Path, pathname: &str, sha256: &str, required: bool, offline: bool) -> Result<(), Refused> {
    let path = crate::dist::expand_pause_path(pathname);
    let file = path.rsplit('/').next().unwrap_or(&path);
    let or_fine = |kind, why: String| if required { Err(Refused { kind, why: format!("{file} can't be verified: {why}") }) } else { Ok(()) };
    let Some((dir, _)) = path.rsplit_once('/').filter(|(d, f)| !f.is_empty() && d.split('/').count() >= 3 && d.split('/').all(|c| !c.is_empty() && c != "." && c != "..")) else {
        return or_fine(Kind::Unsigned, "it isn't a PAUSE path".into());
    };
    let hash_in = |s: &Sums| s.get(file).and_then(|l| l.sha256.clone());
    let same = |want: &String| want.eq_ignore_ascii_case(sha256);
    let kept = kept(cache_dir, dir, required);
    if kept.as_deref().and_then(hash_in).is_some_and(|w| same(&w)) {
        return Ok(());
    }
    let sums = match kept {
        _ if !offline => current(http, cache_dir, dir, required),
        Some(k) => Ok(k),
        None => Err((Kind::Unavailable, "this run makes no requests, and no CHECKSUMS is kept from an earlier one".into())),
    };
    match sums.map(|s| hash_in(&s)) {
        Ok(Some(want)) if same(&want) => Ok(()),
        Ok(Some(want)) => Err(Refused { kind: Kind::Mismatch, why: format!("{file} doesn't match the CHECKSUMS on www.cpan.org (expected sha256 {want}, got {sha256})") }),
        Ok(None) if offline => or_fine(Kind::Unavailable, "this run makes no requests, and the CHECKSUMS kept from an earlier one doesn't list it".into()),
        Ok(None) => or_fine(Kind::Unsigned, "its CHECKSUMS doesn't list it. It was deleted from CPAN, or uploaded just now (then try again in a few minutes)".into()),
        Err((kind, why)) => or_fine(kind, why),
    }
}

/// With the signature required: `check` for a build made before, of an archive whose hash is
/// `sha256` (None: not known, so nothing says it's right). A build an older caravan made doesn't say where its archive is from, nor does one
/// from a mirror: in a project with no other source (`only_public`) it's to be CPAN's.
pub fn check_build(http: &Http, cache_dir: &Path, a: &crate::store::Artifact, sha256: Option<&str>, only_public: bool) -> Result<(), Refused> {
    let sources = crate::sources::current();
    let offline = sources.mode == crate::sources::Mode::Offline;
    // a private index in place of public CPAN: no public host is asked about a build
    if !(a.cpan_archive() || only_public) || !(offline || sources.allows(crate::sources::Service::ReleaseData)) {
        return Ok(());
    }
    match sha256 {
        Some(h) => check(http, cache_dir, a.pathname(), h, true, offline),
        None => Err(Refused { kind: Kind::Unsigned, why: format!("{} can't be verified: its build doesn't say its archive's sha256", a.pathname()) }),
    }
}

/// A CHECKSUMS file's entries, by file name
type Sums = HashMap<String, Listed>;
type Cell<T> = Arc<OnceLock<T>>;
type Cells<T> = Mutex<Option<HashMap<(String, bool), Cell<T>>>>;

fn cell<T>(cells: &Cells<T>, dir: &str, required: bool) -> Cell<T> {
    cells.lock().unwrap().get_or_insert_with(Default::default).entry((dir.to_string(), required)).or_default().clone()
}

fn kept_file(cache_dir: &Path, dir: &str) -> PathBuf {
    cache_dir.join("checksums").join(dir.replace('/', "%"))
}

/// The copy of `dir`'s CHECKSUMS an earlier run kept, read once a run
fn kept(cache_dir: &Path, dir: &str, required: bool) -> Option<Arc<Sums>> {
    static KEPT: Cells<Option<Arc<Sums>>> = Mutex::new(None);
    cell(&KEPT, dir, required).get_or_init(|| load(&kept_file(cache_dir, dir), dir, required).ok().map(Arc::new)).clone()
}

/// `dir`'s CHECKSUMS as www.cpan.org has it now, asked for once a run
fn current(http: &Http, cache_dir: &Path, dir: &str, required: bool) -> Result<Arc<Sums>, (Kind, String)> {
    static CURRENT: Cells<Result<Arc<Sums>, (Kind, String)>> = Mutex::new(None);
    cell(&CURRENT, dir, required).get_or_init(|| fetch(http, cache_dir, dir, required).map(Arc::new)).clone()
}

fn fetch(http: &Http, cache_dir: &Path, dir: &str, required: bool) -> Result<Sums, (Kind, String)> {
    // when it isn't required, a host that's down is asked once, and not for long
    static QUICK: OnceLock<Http> = OnceLock::new();
    static DOWN: AtomicBool = AtomicBool::new(false);
    let unavailable = |why: String| Err((Kind::Unavailable, why));
    if !required && DOWN.load(Ordering::Relaxed) {
        return unavailable("www.cpan.org can't be reached".into());
    }
    let http = if required { http } else { QUICK.get_or_init(Http::quick) };
    let file = kept_file(cache_dir, dir);
    // a kept copy that can't be used is fetched whole, not asked about
    if file.exists() && load(&file, dir, required).is_err() {
        crate::http::forget_validators(&file);
    }
    // a bad one never takes the kept copy's place
    let bad = Mutex::new(None);
    let look = |f: &Path| load(f, dir, required).map(|_| ()).inspect_err(|e| *bad.lock().unwrap() = Some(e.clone()));
    match http.mirror_checked(&web(&format!("{HOST}/authors/id/{dir}/CHECKSUMS")), &file, &look) {
        Ok(true) => load(&file, dir, required).map_err(|e| (Kind::Unsigned, e)),
        Ok(false) => unavailable(format!("www.cpan.org has no CHECKSUMS for {dir}")),
        Err(e) => match bad.into_inner().unwrap() {
            Some(e) => Err((Kind::Unsigned, e)),
            None => {
                DOWN.store(true, Ordering::Relaxed);
                unavailable(format!("www.cpan.org can't be reached: {e}"))
            }
        },
    }
}

fn load(file: &Path, dir: &str, required: bool) -> Result<Sums, String> {
    let text = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    read(&text, dir, required)
}

/// Read a CHECKSUMS file for `dir`. With the signature required, only what it covers counts, and
/// each entry must say it's for `dir` (`cpan_path`): an author could serve their own signed one.
fn read(text: &[u8], dir: &str, required: bool) -> Result<Sums, String> {
    let body = if required { verify(text).map_err(|e| format!("its CHECKSUMS {e}"))? } else { text.to_vec() };
    let files = crate::cooldown::parse_checksums(&String::from_utf8_lossy(&body)).ok_or("its CHECKSUMS can't be read")?;
    if files.values().any(|l| l.dir.as_deref().map_or(required, |d| d != dir)) {
        return Err(format!("its CHECKSUMS is for another directory than {dir}"));
    }
    Ok(files)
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
/// (dash-escapes undone). Else what's wrong with it, as "the CHECKSUMS
/// ..." goes on. Reads only what PAUSE writes: one v4 RSA signature of a text document.
pub(crate) fn verify(message: &[u8]) -> Result<Vec<u8>, String> {
    let (body, armor) = split(message).ok_or("has no PGP signature")?;
    let packet = dearmor(&armor).ok_or("has a PGP signature that can't be read")?;
    let sig = Signature::parse(&packet).ok_or("has a PGP signature of a kind this Caravan can't check")?;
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
        2 => return Err("has a PGP signature with SHA-1, which PAUSE doesn't use with that key".into()),
        n => return Err(format!("has a PGP signature with a hash this Caravan doesn't accept (OpenPGP hash {n})")),
    };
    let mut signed = canonical(&body);
    signed.extend_from_slice(sig.hashed_part);
    signed.extend_from_slice(&[4, 0xff]);
    signed.extend_from_slice(&(sig.hashed_part.len() as u32).to_be_bytes());
    // the signature is a number: its leading zero bytes aren't sent
    let mut s = vec![0; modulus.len().checked_sub(sig.value.len()).ok_or("has a bad PGP signature")?];
    s.extend_from_slice(sig.value);
    ring::signature::RsaPublicKeyComponents { n: &modulus[..], e: &[1, 0, 1][..] }.verify(params, &signed, &s).map_err(|_| "has a bad PGP signature: it isn't what PAUSE signed")?;
    Ok(body)
}

fn unknown_key(id: &str) -> String {
    format!("names {UNKNOWN_KEY} ({id})")
}

const UNKNOWN_KEY: &str = "a signing key this Caravan doesn't know";

/// What to do about an unknown key, once for all the archives an error names: a new key and a
/// forger's look the same from here
pub fn key_note(error: &str) -> &'static str {
    if !error.contains(UNKNOWN_KEY) {
        return "";
    }
    "
PAUSE changes its signing key about once a year, so this may be its new key. Or www.cpan.org may be compromised.
Update Caravan and try again. If that doesn't help, check the signature with gpg: see caravan help install.
"
}

/// `key_note` for an install, with the way out
pub fn install_note(error: &str) -> String {
    match key_note(error) {
        "" => String::new(),
        note => format!("{note}CARAVAN_VERIFY_PAUSE_SIGNATURES=0 turns the signature check off, but if www.cpan.org is compromised, you could install malicious code.\n"),
    }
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
            let s = read(t, &dir_of(t), true).unwrap();
            assert!(!s.is_empty() && s.values().all(|l| l.sha256.as_ref().is_some_and(|h| h.len() == 64)));
            // CRLF line ends sign the same
            let crlf = String::from_utf8(t.to_vec()).unwrap().replace('\n', "\r\n");
            assert!(read(crlf.as_bytes(), &dir_of(t), true).is_ok());
        }
    }

    #[test]
    fn changed_files_dont() {
        let dir = dir_of(NEW);
        let e = |t: &[u8]| read(t, &dir, true).unwrap_err();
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
            let s = read(&t, &dir, true).unwrap();
            assert!(!s.contains_key("Evil-1.0.tar.gz"));
        }
    }

    #[test]
    fn another_authors_file() {
        for required in [true, false] {
            assert!(read(NEW, "A/AU/AUTHOR", required).unwrap_err().contains("another directory"));
        }
    }

    #[test]
    fn not_required() {
        let dir = dir_of(NEW);
        let forged = replaced(NEW, "'sha256' => '", "'sha256' => 'f");
        assert!(read(&forged, &dir, false).is_ok());
        assert!(read(b"$cksum = { 'Foo-1.0.tar.gz' => { 'sha256' => 'ab' } };\n", &dir, false).is_ok());
        assert!(read(b"<html>login</html>", &dir, false).is_err());
    }

    #[test]
    fn unknown_keys() {
        // the issuer fingerprint and key ID of another key
        let t = std::str::from_utf8(NEW).unwrap();
        let (head, armor) = t.split_once("-----BEGIN PGP SIGNATURE-----\n").unwrap();
        let lines: Vec<&[u8]> = armor.lines().take_while(|l| !l.starts_with("-----")).map(str::as_bytes).collect();
        let good = dearmor(&lines).unwrap();
        let mut p = good.clone();
        let at = KEYS.iter().find_map(|k| p.windows(20).position(|w| w == unhex(k.fingerprint).unwrap())).unwrap();
        p[at + 19] ^= 1;
        let b64 = |b: &[u8]| -> String {
            const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            b.chunks(3).flat_map(|c| { let v = (0..3).fold(0u32, |a, i| a << 8 | u32::from(*c.get(i).unwrap_or(&0))); (0..=c.len()).map(move |i| A[(v >> (18 - 6 * i) & 63) as usize] as char) }).collect()
        };
        let signed_by = |p: &[u8]| read(format!("{head}-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n", b64(p)).as_bytes(), &dir_of(NEW), true);
        assert!(signed_by(&good).is_ok());
        let e = signed_by(&p).err().unwrap();
        assert!(e.contains("a signing key this Caravan doesn't know"), "{e}");
        // another kind of key (22: EdDSA)
        let mut p = good.clone();
        let alg = p.windows(3).position(|w| w == [4, 1, 1]).unwrap() + 2;
        p[alg] = 22;
        assert!(signed_by(&p).unwrap_err().contains("of a kind this Caravan can't check"));
    }
}
