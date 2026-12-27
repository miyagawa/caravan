//! CPAN::Meta::Requirements-style version requirements: "1.2" (>= 1.2), "== 1.2",
//! ">= 1.0, < 2.0, != 1.5", and merging of several requirements for one module.

use crate::version::Version;
use std::collections::BTreeMap;

/// A version range, modeled on CPAN::Meta::Requirements' _Range::Range / _Range::Exact:
/// a minimum (>=), a maximum (<=), exclusions (!=), or one exact version (==).
/// `> x` is stored as minimum x plus exclusion x (and `< x` likewise), as CMR does.
#[derive(Clone, Debug, Default)]
pub struct Requirement {
    pub minimum: Option<Version>,
    pub maximum: Option<Version>,
    pub exclusions: Vec<Version>,
    pub exact: Option<Version>,
}

impl Requirement {

    /// Parse a requirement string. "" / "0" / undef mean any version.
    pub fn parse(s: &str) -> Result<Requirement, String> {
        let mut req = Requirement::default();
        req.add_string(s)?;
        Ok(req)
    }

    /// add_string_requirement: merge a requirement string into this one.
    pub fn add_string(&mut self, s: &str) -> Result<(), String> {
        let s = s.trim();
        if s.is_empty() || s == "undef" {
            return self.add_minimum(Version::zero());
        }
        // split /\s*,\s*/: trailing empty fields go, any other empty one is an error (CMR)
        let mut parts: Vec<&str> = s.split(',').map(str::trim).collect();
        while parts.last().is_some_and(|p| p.is_empty()) {
            parts.pop();
        }
        for part in parts {
            if part.is_empty() {
                return Err(format!("illegal requirement string: '{s}'"));
            }
            let (op, rest) = if let Some(r) = part.strip_prefix(">=") {
                (">=", r)
            } else if let Some(r) = part.strip_prefix("<=") {
                ("<=", r)
            } else if let Some(r) = part.strip_prefix("==") {
                ("==", r)
            } else if let Some(r) = part.strip_prefix("!=") {
                ("!=", r)
            } else if let Some(r) = part.strip_prefix('>') {
                (">", r)
            } else if let Some(r) = part.strip_prefix('<') {
                ("<", r)
            } else {
                (">=", part)
            };
            if rest.trim().is_empty() {
                return Err(format!("no version after '{op}' in requirement '{s}'"));
            }
            let v = Version::parse(rest.trim()).ok_or_else(|| format!("invalid version '{}' in requirement '{}'", rest.trim(), s))?;
            match op {
                ">=" => self.add_minimum(v)?,
                "<=" => self.add_maximum(v)?,
                "==" => self.add_exact(v)?,
                "!=" => self.add_exclusion(v)?,
                ">" => {
                    self.add_minimum(v.clone())?;
                    self.add_exclusion(v)?;
                }
                _ => {
                    self.add_maximum(v.clone())?;
                    self.add_exclusion(v)?;
                }
            }
        }
        Ok(())
    }

    pub fn add_minimum(&mut self, v: Version) -> Result<(), String> {
        if let Some(e) = &self.exact {
            return if &v <= e { Ok(()) } else { Err(format!("illegal requirements: minimum {v} exceeds exact specification {e}")) };
        }
        // on a tie the new one wins, as CMR's (stable) sort keeps it first
        match &self.minimum {
            Some(m) if m > &v => {}
            _ => self.minimum = Some(v),
        }
        self.simplify()
    }

    pub fn add_maximum(&mut self, v: Version) -> Result<(), String> {
        if let Some(e) = &self.exact {
            return if &v >= e { Ok(()) } else { Err(format!("illegal requirements: maximum {v} below exact specification {e}")) };
        }
        match &self.maximum {
            Some(m) if m < &v => {}
            _ => self.maximum = Some(v),
        }
        self.simplify()
    }

    pub fn add_exclusion(&mut self, v: Version) -> Result<(), String> {
        if let Some(e) = &self.exact {
            return if &v != e { Ok(()) } else { Err(format!("illegal requirements: excluded exact specification {e}")) };
        }
        // in the order given, the same string once (CMR's %seen): != 1.0 and != 1 both stay
        if !self.exclusions.iter().any(|x| x.canonical() == v.canonical()) {
            self.exclusions.push(v);
        }
        self.simplify()
    }

    pub fn add_exact(&mut self, v: Version) -> Result<(), String> {
        if let Some(e) = &self.exact {
            return if &v == e { Ok(()) } else { Err(format!("illegal requirements: can't be exactly {v} when exact requirement is already {e}")) };
        }
        if !self.accepts(&v) {
            return Err(format!("illegal requirements: exact specification {} outside of range '{}'", v, self.as_string()));
        }
        *self = Requirement { exact: Some(v), ..Default::default() };
        Ok(())
    }

    fn simplify(&mut self) -> Result<(), String> {
        if let (Some(min), Some(max)) = (&self.minimum, &self.maximum)
            && min > max {
                return Err(format!("illegal requirements: minimum {min} exceeds maximum {max}"));
            }
        let (min, max) = (self.minimum.clone(), self.maximum.clone());
        self.exclusions.retain(|e| min.as_ref().map(|m| e >= m).unwrap_or(true) && max.as_ref().map(|m| e <= m).unwrap_or(true));
        if let (Some(min), Some(max)) = (&self.minimum, &self.maximum)
            && min == max {
                if self.exclusions.contains(min) {
                    return Err(format!("illegal requirements: excluded all values ({min})"));
                }
                self.exact = Some(min.clone());
                self.minimum = None;
                self.maximum = None;
                self.exclusions.clear();
            }
        Ok(())
    }

    pub fn is_any(&self) -> bool {
        self.exact.is_none() && self.maximum.is_none() && self.exclusions.is_empty() && self.minimum.as_ref().map(|m| m.is_zero()).unwrap_or(true)
    }

    pub fn accepts(&self, v: &Version) -> bool {
        if let Some(e) = &self.exact {
            return v == e;
        }
        self.minimum.as_ref().map(|m| v >= m).unwrap_or(true)
            && self.maximum.as_ref().map(|m| v <= m).unwrap_or(true)
            && !self.exclusions.contains(v)
    }

    pub fn accepts_str(&self, v: &str) -> bool {
        match Version::parse(v) {
            Some(v) => self.accepts(&v),
            None => self.is_any(),
        }
    }

    /// Merge `other` in (CPAN::Meta::Requirements' add_requirements): Err on a conflict
    /// (`== 1` and `>= 2`, `== 1` and `== 2`, `>= 3` and `< 2`), leaving this one unchanged.
    /// Ranges that only narrow (`>= 1` and `< 3`) merge.
    pub fn try_merge(&mut self, other: &Requirement) -> Result<(), String> {
        let mut r = self.clone();
        if let Some(e) = &other.exact {
            r.add_exact(e.clone())?;
        }
        if let Some(m) = &other.minimum {
            r.add_minimum(m.clone())?;
        }
        if let Some(m) = &other.maximum {
            r.add_maximum(m.clone())?;
        }
        for x in &other.exclusions {
            r.add_exclusion(x.clone())?;
        }
        *self = r;
        Ok(())
    }

    /// Render like CPAN::Meta::Requirements->requirements_for_module.
    pub fn as_string(&self) -> String {
        if let Some(e) = &self.exact {
            return format!("== {}", e.canonical());
        }
        let mut exclusions = self.exclusions.clone();
        let mut parts: Vec<(&str, String)> = vec![];
        for (op, e_op, val) in [(">=", ">", &self.minimum), ("<=", "<", &self.maximum)] {
            if let Some(v) = val {
                let before = exclusions.len();
                exclusions.retain(|x| x != v);
                parts.push((if exclusions.len() == before { op } else { e_op }, v.canonical()));
            }
        }
        for x in exclusions {
            parts.push(("!=", x.canonical()));
        }
        if parts.is_empty() {
            return "0".into();
        }
        if parts.len() == 1 && parts[0].0 == ">=" {
            return parts[0].1.clone();
        }
        // CMR drops a ">= 0" (the string '0') from a longer one
        parts.retain(|(op, v)| !(*op == ">=" && v == "0"));
        parts.iter().map(|(op, v)| format!("{op} {v}")).collect::<Vec<_>>().join(", ")
    }
}

/// module => requirement, in a stable order.
#[derive(Clone, Debug, Default)]
pub struct Requirements {
    pub map: BTreeMap<String, String>,
}

impl Requirements {
    /// add_string_requirement; Err on a conflict or an unparsable requirement (the map is
    /// left unchanged).
    pub fn try_add(&mut self, module: &str, req: &str) -> Result<(), String> {
        try_add_to(&mut self.map, module, req)
    }

    pub fn get(&self, module: &str) -> Option<&str> {
        self.map.get(module).map(|s| s.as_str())
    }

    pub fn accepts_module(&self, module: &str, version: &str) -> bool {
        match self.map.get(module) {
            Some(r) => Requirement::parse(r).map(|r| r.accepts_str(version)).unwrap_or(true),
            None => true,
        }
    }

    /// The lenient [`try_add`](Self::try_add), for sets gathered across dists or from built
    /// artifacts (Carmel's missing requirements, a snapshot's, a built artifact's phases),
    /// where two dists asking for different ranges is the resolver's to report, as cpanm's
    /// merge_with warns and leaves it to CPAN::Meta::Check: a conflicting or unparsable
    /// requirement leaves the one already there (an unparsable one is kept as written when
    /// it's the only one, and a parsable one replaces it). One dist's own requirements and
    /// the user's cpanfile are merged strictly (Prereqs::merged_requirements, with_features).
    pub fn add(&mut self, module: &str, req: &str) {
        let Ok(new) = Requirement::parse(req) else {
            self.map.entry(module.to_string()).or_insert_with(|| req.to_string());
            return;
        };
        let merged = match self.map.get(module).map(|e| Requirement::parse(e)) {
            Some(Ok(mut old)) => match old.try_merge(&new) {
                Ok(()) => old,
                Err(_) => return,
            },
            _ => new,
        };
        self.map.insert(module.to_string(), merged.as_string());
    }
}

/// add_string_requirement into a module => requirement map: Err on a conflict or an
/// unparsable requirement, with the map left unchanged.
pub fn try_add_to(map: &mut BTreeMap<String, String>, module: &str, req: &str) -> Result<(), String> {
    let mut r = match map.get(module) {
        Some(existing) => Requirement::parse(existing)?,
        None => Requirement::default(),
    };
    r.add_string(req)?;
    map.insert(module.to_string(), r.as_string());
    Ok(())
}

/// Err unless each version in a requirement string is one version.pm reads (its LAX form),
/// as CPAN::Meta::Requirements needs: `1.x` or `1.2abc` die there, where
/// [`Version::parse`] reads their leading digits.
pub fn check_versions(req: &str) -> Result<(), String> {
    for part in req.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let v = part.trim_start_matches(['<', '>', '=', '!']).trim();
        if !v.is_empty() && !crate::version::is_lax(v) {
            return Err(format!("invalid version '{v}' in requirement '{}'", req.trim()));
        }
    }
    Ok(())
}

/// A requirement as a message shows it: `>= 2` rather than CMR's bare `2`.
pub fn display(req: &str) -> String {
    let r = req.trim();
    if r.starts_with(['<', '>', '=', '!']) { r.to_string() } else { format!(">= {r}") }
}

/// Merge two requirement strings (as CPAN::Meta::Requirements::add_string_requirement).
pub fn merge_strings(a: &str, b: &str) -> String {
    match (Requirement::parse(a), Requirement::parse(b)) {
        (Ok(mut x), Ok(y)) => {
            // a conflict keeps the first
            let _ = x.try_merge(&y);
            x.as_string()
        }
        _ => format!("{a}, {b}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let r = Requirement::parse(">= 1.0, < 2.0, != 1.5").unwrap();
        assert!(r.accepts_str("1.0"));
        assert!(r.accepts_str("1.9"));
        assert!(!r.accepts_str("1.5"));
        assert!(!r.accepts_str("2.0"));
        assert!(Requirement::parse("0").unwrap().accepts_str("undef"));
        assert!(Requirement::parse("== 0.11").unwrap().accepts_str("0.11"));
        assert!(!Requirement::parse("== 0.11").unwrap().accepts_str("0.12"));
        assert!(!Requirement::parse("> 2").unwrap().accepts_str("1.200"));
    }

    /// `undef` in a list is version->new("undef"): 0, as CPAN::Meta::Requirements prints it
    #[test]
    fn undef_in_a_list_prints_as_zero() {
        for (req, shown) in [("undef,", "0"), ("undef, 1", "1"), ("undef", "0"), (">= undef, < 2", "< 2"), ("== undef", "== 0")] {
            assert_eq!(Requirement::parse(req).unwrap().as_string(), shown, "{req}");
        }
    }

    #[test]
    fn merge() {
        let mut r = Requirement::parse("1.0").unwrap();
        r.try_merge(&Requirement::parse("1.5").unwrap()).unwrap();
        assert_eq!(r.as_string(), "1.5");
        r.try_merge(&Requirement::parse("< 2").unwrap()).unwrap();
        assert_eq!(r.as_string(), ">= 1.5, < 2");
        assert_eq!(Requirement::parse(">=1.44").unwrap().as_string(), "1.44");
        assert_eq!(Requirement::parse("==0.45").unwrap().as_string(), "== 0.45");
        assert_eq!(Requirement::parse("2.2.2").unwrap().as_string(), "v2.2.2");
        assert_eq!(Requirement::parse("> 1, < 2").unwrap().as_string(), "> 1, < 2");
        assert_eq!(Requirement::parse(">= 1, <= 1").unwrap().as_string(), "== 1");
        let mut x = Requirement::parse("== 1.0").unwrap();
        assert!(x.try_merge(&Requirement::parse("2").unwrap()).is_err());
        assert!(x.try_merge(&Requirement::parse("0.5").unwrap()).is_ok());
        assert_eq!(x.as_string(), "== 1.0");
    }

    #[test]
    fn conflicts_fail_and_narrowing_merges() {
        // as CPAN::Meta::Requirements 2.145: these croak
        for (a, b) in [("== 1.00", ">= 2"), ("== 1", "== 2"), (">= 3", "< 2"), ("== 1", "!= 1"), ("< 1", "== 2")] {
            let mut x = Requirement::parse(a).unwrap();
            assert!(x.try_merge(&Requirement::parse(b).unwrap()).is_err(), "{a} + {b}");
            assert_eq!(x.as_string(), Requirement::parse(a).unwrap().as_string(), "{a} unchanged");
            let mut r = Requirements::default();
            r.try_add("M", a).unwrap();
            assert!(r.try_add("M", b).is_err(), "{a} + {b}");
            assert_eq!(r.get("M"), Some(Requirement::parse(a).unwrap().as_string().as_str()));
        }
        // and these narrow
        for (a, b, want) in [(">= 1", "< 3", ">= 1, < 3"), ("== 1.00", ">= 0.5", "== 1.00"), ("1", "2", "2"), (">= 1, < 3", "!= 2", ">= 1, < 3, != 2")] {
            let mut r = Requirements::default();
            r.try_add("M", a).unwrap();
            r.try_add("M", b).unwrap();
            assert_eq!(r.get("M"), Some(want), "{a} + {b}");
        }
    }

    #[test]
    fn unparsable_requirements() {
        let mut r = Requirements::default();
        assert!(r.try_add("M", "== ").is_err());
        assert!(r.try_add("M", ">= 1,,2").is_err());
        assert_eq!(r.get("M"), None);
        for bad in ["1.x", ">= 1.2abc", "1.0, < 2.x", "1_2", "1.2-TRIAL"] {
            assert!(check_versions(bad).is_err(), "{bad}");
        }
        for good in ["0", "", "1.02_03", "v1.2.3", ">= 1, < 2, != 1.5", "== v5.10.0", ".5", "1."] {
            assert!(check_versions(good).is_ok(), "{good}");
        }
        assert_eq!(check_versions(">= 1.x").unwrap_err(), "invalid version '1.x' in requirement '>= 1.x'");
    }

    #[test]
    fn lenient_add_keeps_what_it_has() {
        // a dist's META: a conflict keeps the first, never "any"
        let mut r = Requirements::default();
        r.add("M", "== 1.00");
        r.add("M", ">= 2");
        assert_eq!(r.get("M"), Some("== 1.00"));
        r.add("M", "garbage ==");
        assert_eq!(r.get("M"), Some("== 1.00"));
        // an unparsable one alone is kept as written; a parsable one replaces it
        r.add("N", "== ");
        assert_eq!(r.get("N"), Some("== "));
        r.add("N", "1.5");
        assert_eq!(r.get("N"), Some("1.5"));
    }

    #[test]
    fn display() {
        assert_eq!(super::display("2"), ">= 2");
        assert_eq!(super::display("== 1.00"), "== 1.00");
        assert_eq!(super::display(">= 1, < 3"), ">= 1, < 3");
        assert_eq!(super::display("!= 1"), "!= 1");
    }

    #[test]
    fn strings_as_cmr_prints_them() {
        // checked against CPAN::Meta::Requirements 2.145 (tests/version-diff/strings)
        let s = |r: &str| Requirement::parse(r).map(|r| r.as_string()).unwrap_or_else(|_| "ERR".into());
        assert_eq!(s("v1.2"), "v1.2.0");
        assert_eq!(s("1.02.03"), "v1.2.3");
        assert_eq!(s("v1.2_3"), "v1.23.0");
        assert_eq!(s(".5"), "0.5");
        assert_eq!(s(">= 0, != 1.25"), "!= 1.25");
        assert_eq!(s("!= 2, != 1"), "!= 2, != 1");
        assert_eq!(s("!= 1.0, != 1"), "!= 1.0, != 1");
        assert_eq!(s(">= 1.0, >= 1"), "1");
        for bad in [">=", "== ", "1,,2", ",1"] {
            assert_eq!(s(bad), "ERR", "{bad}");
        }
        assert_eq!(s("1, "), "1");
        assert_eq!(s("1.2.99999999999"), "v1.2.2147483647");
        let mut r = Requirements::default();
        r.add("M", "0.90");
        r.add("M", "0.9");
        assert_eq!(r.get("M"), Some("0.9"));
    }
}
