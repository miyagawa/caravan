//! Which services a run may contact, by mode (PER-155). The project's own mirror is always
//! fine; the public services aren't, under mirror-only (a DarkPAN's package names stay off
//! them) or `--cached` (offline: vendor/cache has what it has).
//!
//! | service                                   | normal | mirror-only               | --cached          |
//! |-------------------------------------------|--------|---------------------------|-------------------|
//! | the project mirror (02packages, archives) | yes    | yes                       | vendor/cache only |
//! | public CPAN's 02packages and archives     | yes    | no                        | no                |
//! | cpanmetadb (lookups, release history)     | yes    | release data*             | no                |
//! | MetaCPAN (lookups, release dates, perl)   | yes    | release data*             | no                |
//! | the CPANSA advisory feeds                 | yes    | yes (sends no names)      | cached copy only  |
//! | GitHub API (relocatable-perl releases)    | yes    | yes (sends no names)      | no                |
//!
//! *Release data (the cooldown's dates, the perl a release needs, a module's release
//! history) for a mirror that is public CPAN itself, whose names are public anyway: the
//! cooldown still dates its releases. Never for a DarkPAN. Finding a release stays on the
//! mirror in every case, as the engine's lookups do (`Engine::lookups`).
//!
//! Mirror-only with no project mirror is normal mode: there's nothing to keep to.
//!
//! The mode in effect is process-wide (`restrict`, `current`): the cooldown's and the perl
//! ceiling's MetaCPAN requests deep down consult it. It only ever gets stricter.

use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// the project mirror only: BEAD_MIRROR_ONLY=1, `--mirror-only`, Carton's `--cached`
    MirrorOnly,
    /// `bead install --cached`: vendor/cache only, no network
    Offline,
}

/// The services past the project mirror (always allowed: vendor/cache under --cached)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Service {
    /// public CPAN's 02packages, and its archives, as a fallback past the project mirror
    CpanIndex,
    /// cpanmetadb.plackperl.org: package lookups
    MetaDB,
    /// fastapi.metacpan.org: package lookups
    MetaCPAN,
    /// release data from MetaCPAN and cpanmetadb: dates, the perl a release needs, history
    ReleaseData,
    /// the CPANSA advisory feeds
    Cpansa,
    /// api.github.com and its release downloads (relocatable perls)
    GitHub,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub mode: Mode,
    /// the project mirror is public CPAN (`cooldown::public_cpan`)
    public_mirror: bool,
}

impl Sources {
    /// `mode` for a project whose mirror is `mirror` (None: none, so public CPAN)
    pub fn new(mode: Mode, mirror: Option<&str>) -> Sources {
        Sources::for_mirrors(mode, &mirror.into_iter().collect::<Vec<_>>())
    }

    /// `mode` with these mirrors (all public CPAN, or not)
    pub fn for_mirrors(mode: Mode, mirrors: &[&str]) -> Sources {
        let mode = match mode {
            Mode::MirrorOnly if mirrors.is_empty() => Mode::Normal,
            m => m,
        };
        Sources { mode, public_mirror: !mirrors.is_empty() && mirrors.iter().all(|m| crate::cooldown::public_cpan(m)) }
    }

    pub fn allows(&self, s: Service) -> bool {
        match (self.mode, s) {
            (Mode::Normal, _) => true,
            (Mode::MirrorOnly, Service::Cpansa | Service::GitHub) => true,
            (Mode::MirrorOnly, Service::ReleaseData) => self.public_mirror,
            _ => false,
        }
    }

    /// Why a lookup stopped short, for "not on the mirror, and ..." messages
    pub fn why(&self) -> &'static str {
        match self.mode {
            Mode::Normal => "",
            Mode::MirrorOnly => "mirror-only is set",
            Mode::Offline => "--cached installs from vendor/cache only",
        }
    }
}

static CURRENT: Mutex<Sources> = Mutex::new(Sources { mode: Mode::Normal, public_mirror: false });

/// Make `s` the run's mode, unless the one in effect is already stricter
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

/// The mode in effect
pub fn current() -> Sources {
    CURRENT.lock().unwrap().clone()
}

/// `s` is allowed by the mode in effect; traced when not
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
        // mirror-only with no mirror has nothing to keep to
        assert_eq!(Sources::new(Mode::MirrorOnly, None).mode, Mode::Normal);
    }
}
