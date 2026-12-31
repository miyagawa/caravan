//! Which services a run may contact, by mode, so a DarkPAN's package names stay off the public
//! ones. docs/DESIGN.md has the table.
//! The mode is process-wide, as the cooldown's MetaCPAN requests deep down consult it. It only
//! ever gets stricter.

use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// the run's indexes only
    MirrorOnly,
    /// vendor/cache only, no network
    Offline,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Service {
    /// public CPAN's 02packages, and its archives, as a fallback past the project mirror
    CpanIndex,
    MetaDB,
    MetaCPAN,
    /// dates, the perl a release needs, history; from MetaCPAN and cpanmetadb
    ReleaseData,
    Cpansa,
    GitHub,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub mode: Mode,
    public_mirror: bool,
    default_index: bool,
}

impl Sources {
    pub fn new(mode: Mode, mirror: Option<&str>) -> Sources {
        Sources::for_mirrors(mode, &mirror.into_iter().collect::<Vec<_>>())
    }

    /// Mirror-only with no mirrors keeps to none: nothing public is asked
    pub fn for_mirrors(mode: Mode, mirrors: &[&str]) -> Sources {
        Sources { mode, public_mirror: !mirrors.is_empty() && mirrors.iter().all(|m| crate::indexes::public_cpan(m)), default_index: false }
    }

    /// Normal unless a default index replaces public CPAN: a private index's names may reach
    /// cpanmetadb and MetaCPAN, for history and dates.
    pub fn for_indexes(set: &crate::indexes::IndexSet) -> Sources {
        if set.replaces_cpan() {
            Sources { mode: Mode::MirrorOnly, public_mirror: false, default_index: true }
        } else {
            Sources::default()
        }
    }

    pub fn allows(&self, s: Service) -> bool {
        match (self.mode, s) {
            (Mode::Normal, _) => true,
            (Mode::MirrorOnly, Service::Cpansa | Service::GitHub) => true,
            (Mode::MirrorOnly, Service::ReleaseData) => self.public_mirror,
            _ => false,
        }
    }

    pub fn why(&self) -> &'static str {
        match self.mode {
            Mode::Normal => "",
            Mode::MirrorOnly if self.default_index => "the default index replaces public CPAN",
            Mode::MirrorOnly => "mirror-only is set",
            Mode::Offline => "--cached installs from vendor/cache only",
        }
    }
}

static CURRENT: Mutex<Sources> = Mutex::new(Sources { mode: Mode::Normal, public_mirror: false, default_index: false });

/// Does nothing when the mode in effect is already stricter
pub fn restrict(s: &Sources) {
    let mut cur = CURRENT.lock().unwrap();
    let stricter = match (s.mode.cmp(&cur.mode), s.mode) {
        (std::cmp::Ordering::Greater, _) => true,
        // a DarkPAN's mirror-only is stricter than public CPAN's
        (std::cmp::Ordering::Equal, Mode::MirrorOnly) => cur.public_mirror && !s.public_mirror,
        _ => false,
    };
    if stricter {
        crate::trace::mark(|| format!("sources: {:?}{}", s.mode, if s.public_mirror { " (public CPAN mirror)" } else { "" }));
        *cur = s.clone();
    }
}

pub fn current() -> Sources {
    CURRENT.lock().unwrap().clone()
}

pub fn allowed(s: Service) -> bool {
    let ok = current().allows(s);
    if !ok {
        crate::trace::mark(|| format!("sources: not asking {s:?}: {}", current().why()));
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table() {
        use Service::*;
        let all = [CpanIndex, MetaDB, MetaCPAN, ReleaseData, Cpansa, GitHub];
        let normal = Sources::new(Mode::Normal, Some("https://darkpan.example.com/"));
        assert!(all.iter().all(|s| normal.allows(*s)));
        let dark = Sources::new(Mode::MirrorOnly, Some("https://darkpan.example.com/"));
        assert_eq!(all.map(|s| dark.allows(s)), [false, false, false, false, true, true]);
        let public = Sources::new(Mode::MirrorOnly, Some("https://www.cpan.org/"));
        assert_eq!(all.map(|s| public.allows(s)), [false, false, false, true, true, true]);
        let offline = Sources::new(Mode::Offline, Some("file:///p/vendor/cache"));
        assert_eq!(all.map(|s| offline.allows(s)), [false; 6]);
        // as normal, it would let a DarkPAN's names out
        assert_eq!(Sources::new(Mode::MirrorOnly, None).mode, Mode::MirrorOnly);
        assert_eq!(all.map(|s| Sources::new(Mode::MirrorOnly, None).allows(s)), [false, false, false, false, true, true]);
        let mut set = crate::indexes::IndexSet::default();
        assert_eq!(Sources::for_indexes(&set).mode, Mode::Normal);
        set.list.push(crate::indexes::Index::new("https://pan.corp/", "--index"));
        assert_eq!(Sources::for_indexes(&set).mode, Mode::Normal, "a private index with public CPAN as the default");
        set.default = Some(crate::indexes::Index::new("https://cpan.corp/", "--default-index"));
        let s = Sources::for_indexes(&set);
        assert_eq!(all.map(|x| s.allows(x)), [false, false, false, false, true, true]);
        assert_eq!(s.why(), "the default index replaces public CPAN");
        set.default = Some(crate::indexes::Index::new("https://cpan.metacpan.org/", "--default-index"));
        assert_eq!(Sources::for_indexes(&set).mode, Mode::Normal, "public CPAN as the default replaces nothing");
    }
}
