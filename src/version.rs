//! Perl version semantics (version.pm): decimal versions ("1.23"), dotted versions
//! ("v1.2.3", "1.2.3"), alpha versions ("1.23_01"), and comparison between them.

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug)]
pub struct Version {
    original: String,
    parts: Vec<u64>,
}

impl Version {
    /// Parse a version string the way version->parse does, leniently: leading/trailing
    /// spaces are ignored, "undef" or "" is 0, and trailing garbage after a valid prefix is
    /// dropped (as version.pm does for e.g. "1.23-TRIAL" in lax mode).
    pub fn parse(s: &str) -> Option<Version> {
        let orig = s.trim();
        let mut s = orig;
        if s.is_empty() || s == "undef" {
            return Some(Version { original: orig.to_string(), parts: vec![0] });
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
            // dotted-decimal: each component is an integer; '_' is a separator for alpha
            s.split(['.', '_']).map(|p| p.parse::<u64>().unwrap_or(0)).collect()
        } else {
            // decimal: integer part, then the fraction in groups of three digits
            let s = s.replace('_', "");
            let (int, frac) = match s.split_once('.') {
                Some((i, f)) => (i.to_string(), f.to_string()),
                None => (s.clone(), String::new()),
            };
            let mut parts = vec![int.parse::<u64>().unwrap_or(0)];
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

    pub fn as_str(&self) -> &str {
        &self.original
    }

    /// The form CPAN::Meta::Requirements prints: dotted versions get a leading 'v'.
    pub fn canonical(&self) -> String {
        let o = self.original.as_str();
        if !o.starts_with('v') && o.matches('.').count() >= 2 {
            format!("v{}", o)
        } else {
            o.to_string()
        }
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

/// Compare two version strings; unparsable strings compare as 0.
pub fn cmp_str(a: &str, b: &str) -> Ordering {
    let a = Version::parse(a).unwrap_or_else(Version::zero);
    let b = Version::parse(b).unwrap_or_else(Version::zero);
    a.cmp(&b)
}

#[cfg(test)]
mod tests {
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
        assert!(v("2") > v("1.999"));
        assert!(v("v0.0.4") == v("0.000004"));
        assert!(v("undef") == v("0"));
        assert!(v("1.0") == v("1"));
        assert!(v("5.010001") == v("v5.10.1"));
    }
}
