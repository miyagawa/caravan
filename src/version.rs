//! Perl version semantics (version.pm): decimal versions ("1.23"), dotted versions
//! ("v1.2.3", "1.2.3"), alpha versions ("1.23_01"), and comparison between them.

use std::cmp::Ordering;
use std::fmt;

/// A version as something to compare with: none is 0
pub fn or_zero(v: &str) -> &str {
    if v.is_empty() { "0" } else { v }
}

#[derive(Clone, Debug)]
pub struct Version {
    original: String,
    parts: Vec<u64>,
}

impl Version {
    /// Parse a version string the way version->parse does, leniently: leading/trailing
    /// spaces are ignored, "undef" or "" is 0 ("undef" prints as 0 too), and trailing garbage after a valid prefix is
    /// dropped ("1.23-TRIAL" is 1.23, where version.pm dies: `is_lax` is its check).
    pub fn parse(s: &str) -> Option<Version> {
        let orig = s.trim();
        let mut s = orig;
        if s.is_empty() {
            return Some(Version { original: orig.to_string(), parts: vec![0] });
        }
        // version->new("undef") is 0, and prints as 0
        if s == "undef" {
            return Some(Version::zero());
        }
        let dotted_v = s.starts_with('v');
        if dotted_v {
            s = &s[1..];
        }
        let s: String = s.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_').collect();
        if s.is_empty() || !s.chars().next().map(|c| c.is_ascii_digit() || c == '.').unwrap_or(false) {
            return None;
        }
        let s = s.trim_end_matches(['.', '_']);
        let dots = s.matches('.').count();
        let parts = if dotted_v || dots >= 2 {
            // dotted-decimal: each component is an integer; an alpha's '_' is dropped, as
            // version.pm (0.9913+) does: v1.2_3 is v1.23
            s.replace('_', "").split('.').map(component).collect()
        } else {
            // decimal: integer part, then the fraction in groups of three digits
            let s = s.replace('_', "");
            let (int, frac) = match s.split_once('.') {
                Some((i, f)) => (i.to_string(), f.to_string()),
                None => (s.clone(), String::new()),
            };
            let mut parts = vec![component(&int)];
            let mut frac = frac;
            while frac.len() % 3 != 0 {
                frac.push('0');
            }
            for chunk in frac.as_bytes().chunks(3) {
                parts.push(std::str::from_utf8(chunk).unwrap().parse::<u64>().unwrap_or(0));
            }
            parts
        };
        Some(Version { original: orig.to_string(), parts })
    }

    pub fn zero() -> Version {
        Version { original: "0".into(), parts: vec![0] }
    }

    /// The form CPAN::Meta::Requirements prints: a dotted version as ->normal (v1.2 is
    /// v1.2.0, 1.02.03 is v1.2.3, v1.2_3 is v1.23.0), a decimal as written, with a 0 before
    /// a leading '.'.
    pub fn canonical(&self) -> String {
        let o = self.original.as_str();
        if o.starts_with('v') || o.matches('.').count() >= 2 {
            let mut p = self.parts.clone();
            while p.len() < 3 {
                p.push(0);
            }
            format!("v{}", p.iter().map(u64::to_string).collect::<Vec<_>>().join("."))
        } else if o.starts_with('.') {
            format!("0{o}")
        } else {
            o.to_string()
        }
    }

    /// The numeric components it compares by (decimal fractions in groups of three)
    pub fn parts(&self) -> &[u64] {
        &self.parts
    }

    pub fn is_zero(&self) -> bool {
        self.parts.iter().all(|p| *p == 0)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.parts.len().max(other.parts.len());
        for i in 0..n {
            let a = self.parts.get(i).copied().unwrap_or(0);
            let b = other.parts.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => continue,
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.original)
    }
}

/// A version component: past 2^31-1 it's clamped there, as version.pm does (and not 0 past
/// u64); an empty one is 0.
fn component(p: &str) -> u64 {
    if p.is_empty() {
        return 0;
    }
    p.parse::<u64>().unwrap_or(u64::MAX).min(0x7FFF_FFFF)
}

/// version.pm's `is_lax` (its LAX regex), on the string with surrounding spaces removed as
/// version->new does: what version->new accepts without dying.
pub fn is_lax(s: &str) -> bool {
    let s = s.trim();
    if s == "undef" {
        return true;
    }
    fn digits(b: &[u8], i: &mut usize) -> bool {
        let st = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > st
    }
    // a run of `.digits`; returns how many
    fn dotted(b: &[u8], i: &mut usize) -> usize {
        let mut n = 0;
        while *i < b.len() && b[*i] == b'.' {
            let mut j = *i + 1;
            if !digits(b, &mut j) {
                break;
            }
            *i = j;
            n += 1;
        }
        n
    }
    fn alpha(b: &[u8], i: &mut usize) {
        if *i < b.len() && b[*i] == b'_' {
            let mut j = *i + 1;
            if digits(b, &mut j) {
                *i = j;
            }
        }
    }
    let b = s.as_bytes();
    // LAX_DOTTED_DECIMAL: v INT (DOTTED+ ALPHA?)? | INT? DOTTED{2,} ALPHA?
    if b.first() == Some(&b'v') {
        let mut i = 1;
        if digits(b, &mut i) {
            if dotted(b, &mut i) > 0 {
                alpha(b, &mut i);
            }
            if i == b.len() {
                return true;
            }
        }
    }
    {
        let mut i = 0;
        digits(b, &mut i);
        if dotted(b, &mut i) >= 2 {
            alpha(b, &mut i);
            if i == b.len() {
                return true;
            }
        }
    }
    // LAX_DECIMAL_VERSION: INT (\. | FRACTION ALPHA?)? | FRACTION ALPHA?
    let mut i = 0;
    if digits(b, &mut i) {
        if i < b.len() && b[i] == b'.' {
            let mut j = i + 1;
            if digits(b, &mut j) {
                i = j;
                alpha(b, &mut i);
            } else {
                i += 1;
            }
        }
        return i == b.len();
    }
    if b.first() == Some(&b'.') {
        let mut i = 1;
        if digits(b, &mut i) {
            alpha(b, &mut i);
            return i == b.len();
        }
    }
    false
}

#[cfg(test)]
mod tests {

    #[test]
    fn lax_as_version_pm() {
        for v in ["1", "1.2", "0.", "1.", ".5", "v1", "v1.2.3_4", "1.2.3", "5.008_001", "010", " 1.2 ", "undef"] {
            assert!(is_lax(v), "{v}");
        }
        for v in ["1.23-TRIAL", "2.0RC1", "1_001", "1..2", "1.2_", "+1", "1e3", "0x10", "v", "V1.2", "_1", ""] {
            assert!(!is_lax(v), "{v}");
        }
    }

    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn decimal_and_dotted() {
        assert!(v("1.10") < v("1.9")); // decimal: 1.100 vs 1.900
        assert!(v("1.002003") == v("v1.2.3"));
        assert!(v("1.2.3") == v("v1.2.3"));
        assert!(v("0.01") < v("0.1"));
        assert!(v("1.23_01") > v("1.23"));
        // a core copy patched in perl (MIME::Base64 3.16_01 in 5.44) is newer than CPAN's 3.16
        assert!(v("3.16_01") > v("3.16") && v("3.16_01") < v("3.17"));
        assert!(crate::engine::satisfy_version("3.16_01", "3.16") && !crate::engine::satisfy_version("3.16", "3.16_01"));
        assert!(v("2") > v("1.999"));
        assert!(v("v0.0.4") == v("0.000004"));
        assert!(v("undef") == v("0"));
        assert!(v("1.0") == v("1"));
        assert!(v("5.010001") == v("v5.10.1"));
        assert!(v("v3.2_1") == v("v3.21"));
        // version->new("undef") stringifies as 0
        assert_eq!(v("undef").to_string(), "0");
        assert_eq!(v("undef").canonical(), "0");
        assert!(v("1.2.3_4") == v("v1.2.34"));
    }
}

