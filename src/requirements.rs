//! CPAN::Meta::Requirements-style version requirements: "1.2" (>= 1.2), "== 1.2",
//! ">= 1.0, < 2.0, != 1.5", and merging of several requirements for one module.

use crate::version::Version;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Ge,
    Gt,
    Le,
    Lt,
    Eq,
    Ne,
}

#[derive(Clone, Debug)]
pub struct Constraint {
    pub op: Op,
    pub version: Version,
}

#[derive(Clone, Debug, Default)]
pub struct Requirement {
    pub constraints: Vec<Constraint>,
}

impl Requirement {
    pub fn any() -> Requirement {
        Requirement::default()
    }

    /// Parse a requirement string. "" / "0" / undef mean any version.
    pub fn parse(s: &str) -> Result<Requirement, String> {
        let s = s.trim();
        let mut req = Requirement::default();
        if s.is_empty() || s == "0" || s == "undef" {
            return Ok(req);
        }
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (op, rest) = if let Some(r) = part.strip_prefix(">=") {
                (Op::Ge, r)
            } else if let Some(r) = part.strip_prefix("<=") {
                (Op::Le, r)
            } else if let Some(r) = part.strip_prefix("==") {
                (Op::Eq, r)
            } else if let Some(r) = part.strip_prefix("!=") {
                (Op::Ne, r)
            } else if let Some(r) = part.strip_prefix('>') {
                (Op::Gt, r)
            } else if let Some(r) = part.strip_prefix('<') {
                (Op::Lt, r)
            } else {
                (Op::Ge, part)
            };
            let version = Version::parse(rest.trim()).ok_or_else(|| format!("invalid version '{}' in requirement '{}'", rest.trim(), s))?;
            if op == Op::Ge && version.is_zero() {
                continue;
            }
            req.constraints.push(Constraint { op, version });
        }
        Ok(req)
    }

    pub fn is_any(&self) -> bool {
        self.constraints.is_empty()
    }

    /// Is this a plain minimum (or no) requirement, i.e. "1.2" or "0"?
    pub fn is_simple(&self) -> bool {
        self.constraints.iter().all(|c| c.op == Op::Ge)
    }

    pub fn exact(&self) -> Option<&Version> {
        self.constraints.iter().find(|c| c.op == Op::Eq).map(|c| &c.version)
    }

    pub fn accepts(&self, v: &Version) -> bool {
        self.constraints.iter().all(|c| match c.op {
            Op::Ge => v >= &c.version,
            Op::Gt => v > &c.version,
            Op::Le => v <= &c.version,
            Op::Lt => v < &c.version,
            Op::Eq => v == &c.version,
            Op::Ne => v != &c.version,
        })
    }

    pub fn accepts_str(&self, v: &str) -> bool {
        match Version::parse(v) {
            Some(v) => self.accepts(&v),
            None => self.is_any(),
        }
    }

    pub fn merge(&mut self, other: &Requirement) {
        for c in &other.constraints {
            // keep only the highest minimum
            if c.op == Op::Ge {
                if let Some(existing) = self.constraints.iter_mut().find(|e| e.op == Op::Ge) {
                    if c.version > existing.version {
                        existing.version = c.version.clone();
                    }
                    continue;
                }
            }
            self.constraints.push(c.clone());
        }
    }

    /// Render like CPAN::Meta::Requirements->requirements_for_module.
    pub fn as_string(&self) -> String {
        if self.constraints.is_empty() {
            return "0".into();
        }
        if self.constraints.len() == 1 && self.constraints[0].op == Op::Ge {
            return self.constraints[0].version.canonical();
        }
        self.constraints
            .iter()
            .map(|c| {
                let op = match c.op {
                    Op::Ge => ">=",
                    Op::Gt => ">",
                    Op::Le => "<=",
                    Op::Lt => "<",
                    Op::Eq => "==",
                    Op::Ne => "!=",
                };
                format!("{} {}", op, c.version.canonical())
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// module => requirement, in a stable order.
#[derive(Clone, Debug, Default)]
pub struct Requirements {
    pub map: BTreeMap<String, String>,
}

impl Requirements {
    pub fn add(&mut self, module: &str, req: &str) {
        match self.map.get_mut(module) {
            None => {
                self.map.insert(module.to_string(), req.to_string());
            }
            Some(existing) => {
                let mut a = Requirement::parse(existing).unwrap_or_default();
                let b = Requirement::parse(req).unwrap_or_default();
                a.merge(&b);
                *existing = a.as_string();
            }
        }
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

    #[test]
    fn merge() {
        let mut r = Requirement::parse("1.0").unwrap();
        r.merge(&Requirement::parse("1.5").unwrap());
        assert_eq!(r.as_string(), "1.5");
        r.merge(&Requirement::parse("< 2").unwrap());
        assert_eq!(r.as_string(), ">= 1.5, < 2");
        assert_eq!(Requirement::parse(">=1.44").unwrap().as_string(), "1.44");
        assert_eq!(Requirement::parse("==0.45").unwrap().as_string(), "== 0.45");
        assert_eq!(Requirement::parse("2.2.2").unwrap().as_string(), "v2.2.2");
    }
}

/// Merge two requirement strings (as CPAN::Meta::Requirements::add_string_requirement).
pub fn merge_strings(a: &str, b: &str) -> String {
    match (Requirement::parse(a), Requirement::parse(b)) {
        (Ok(mut x), Ok(y)) => {
            x.merge(&y);
            x.as_string()
        }
        _ => format!("{}, {}", a, b),
    }
}
