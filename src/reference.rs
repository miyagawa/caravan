//! The settings Caravan reads from the environment and from caravan.toml, in one table: rendered
//! into caravan-env(7) and caravan-toml(5) (`caravan generate man DIR`), and checked against the
//! code by the tests below (every CARAVAN_ variable the code reads is here, and every one here
//! is read; caravan.toml's keys are caravan_toml's).

/// Who a setting is for
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// In caravan-env(7) and caravan-toml(5)
    User,
    /// For Caravan's own tests and debugging: docs/DESIGN.md has them, not the man pages
    Internal,
    /// Gone: Caravan says what replaces it when it's set
    Removed,
}

pub(crate) struct Setting {
    /// The environment variable, if it has one
    pub env: Option<&'static str>,
    /// The caravan.toml key (`install.cooldown`, `index.url`), if it has one
    pub toml: Option<&'static str>,
    /// The command-line options that override it
    pub flags: &'static str,
    /// The value it has when nothing sets it
    pub default: &'static str,
    pub doc: &'static str,
    pub kind: Kind,
}

const fn user(env: Option<&'static str>, toml: Option<&'static str>, flags: &'static str, default: &'static str, doc: &'static str) -> Setting {
    Setting { env, toml, flags, default, doc, kind: Kind::User }
}

const fn internal(env: &'static str, doc: &'static str) -> Setting {
    Setting { env: Some(env), toml: None, flags: "", default: "", doc, kind: Kind::Internal }
}

pub(crate) const SETTINGS: &[Setting] = &[
    // where Caravan keeps things
    user(Some("CARAVAN_HOME"), None, "", "`~/.caravan`", "caravan's home: builds, perls, script and tool environments, caches. A relative path is taken against the directory Caravan starts in; empty is unset."),
    user(Some("CARAVAN_CACHE_DIR"), None, "", "`$CARAVAN_HOME/cache`", "Downloads and indexes. Relative and empty as for CARAVAN_HOME. Caravan keeps each downloaded CPAN archive in `dists/` and doesn't download it again unless the copy fails its checksum or doesn't unpack: on CPAN, a file name such as `MIYAGAWA/Plack-1.0057.tar.gz` always means the same file. If a private mirror replaces an archive with a different file of the same name, delete that file (or the whole `dists/` directory) and run caravan lib install --reinstall MODULE with the same index (until then, Caravan reuses its build of the old archive). In a project, cpanfile.snapshot.sha256 still has the old checksum, so caravan install refuses the new archive and names it: once you've checked the archive, delete its line from cpanfile.snapshot.sha256 and run caravan install again."),
    user(Some("CARAVAN_LOG_DIR"), None, "", "the run's work directory, `$CARAVAN_HOME/work/<run>`", "Where each run's build logs go: a directory of the run's own in it, with build.log (the run's header and timeline) and a log for each distribution it builds (`Foo-1.0.log`). For CI to keep as artifacts; Caravan never removes them, unlike the work directories it removes after 7 days. Relative and empty as for CARAVAN_HOME."),
    user(Some("CARAVAN_TOOL_BIN_DIR"), None, "", "`$CARAVAN_HOME/bin` when CARAVAN_HOME is set, else `$XDG_BIN_HOME`, else `~/.local/bin`", "Where caravan tool install puts the tools' commands."),
    user(Some("CARAVAN_CPANFILE"), None, "--cpanfile", "`cpanfile`", "The cpanfile for the project commands (install, add, remove, update, prune, exec, run, list, tree, info, look, audit, diff, package, test-deps), as --cpanfile names it: `FILE.snapshot` is its snapshot. A relative path is from the current directory, and Caravan doesn't look for it in parent directories: to run commands from a subdirectory, export an absolute path (`export CARAVAN_CPANFILE=\"$PWD/cpanfile.linux\"`). If you pass --cpanfile, it wins; an empty value is unset. When the cpanfile comes from the variable, install, add, remove, update, prune, audit and package print `Using FILE (from CARAVAN_CPANFILE)` on stderr (the path, if it isn't in the current directory), unless you pass `-q` to the ones that take it. If you pass --cpanfile, they don't. If the file isn't there, the command fails. If the variable is set, a command that caravan exec or caravan run starts gets it as the absolute path of the cpanfile the run used (--cpanfile's, if you pass it), so a caravan it runs uses the same cpanfile from any directory. If it isn't set, they don't set it. caravan run --script and a script whose `#!` line runs caravan run --script ignore it. The main CLI only: the aliases (caravan carton, carmel, cpm, cpanm) don't read it, as the tools they stand for don't."),
    // perl
    user(Some("CARAVAN_PERL"), None, "--perl", ".perl-version, else the perl on PATH", "The perl to use, as a version (`5.44`) or a path."),
    user(Some("CARAVAN_NO_PERL_DOWNLOAD"), Some("perl.download"), "", "downloads allowed", "If you set `CARAVAN_NO_PERL_DOWNLOAD=1` (`download = false`), Caravan never downloads a perl on its own: a missing perl, or a `requires 'perl'` no installed perl meets, is an error, and Caravan doesn't ask GitHub for the list of perls. caravan perl install still works. Set it to `0` to override caravan.toml."),
    user(Some("CARAVAN_GITHUB_TOKEN"), None, "", "none", "A GitHub token for GitHub's API, which Caravan asks for the list of ready-to-use perls: for CI that hits GitHub's limit for anonymous requests. Caravan sends it only to `api.github.com`, and never sends GITHUB_TOKEN or GH_TOKEN."),
    // package indexes
    user(Some("CARAVAN_INDEX"), Some("index.url"), "-i, --index", "none", "Package indexes to ask before the default, each a CPAN-style mirror or a directory with `modules/02packages.details.txt.gz`: comma-separated URLs or directories in the environment, an `[[index]]` entry each in caravan.toml. A cpanfile's `mirror 'URL';` line adds one too. The command line's, the environment's, the cpanfile's and caravan.toml's join one list, in that order. If a private index lists a module, it owns it: if that index doesn't have the version you asked for, Caravan fails instead of trying public CPAN. If public CPAN is the default and no index lists a module, Caravan looks it up on public CPAN services, so its name leaves the machine. Caravan keeps a copy of each index. On a run that looks modules up, it asks the server whether the index has changed (see CARAVAN_INDEX_MAX_AGE), which takes a few milliseconds when nothing changed, so it finds a module published a moment ago. The main CLI only."),
    user(Some("CARAVAN_DEFAULT_INDEX"), Some("index.default"), "--default-index", "public CPAN", "The index that replaces public CPAN (in caravan.toml: an `[[index]]` with `default = true`). With it, no module or release name goes to cpanmetadb or MetaCPAN. The main CLI only."),
    user(None, Some("index.name"), "", "", "An `[[index]]` entry's name, for `[sources]` to refer to."),
    user(None, Some("index.explicit"), "", "`false`", "If `true`, Caravan asks the index only for the modules `[sources]` pins to it, such as a vendor's index for one SDK: `\"Vendor::SDK\" = { index = \"vendor\" }` in `[sources]`."),
    user(None, Some("sources"), "", "", "Modules that come from one index alone: `\"Corp::Util\" = { index = \"corp\" }`."),
    Setting { env: Some("CARAVAN_MIRROR"), toml: None, flags: "", default: "", doc: "Use CARAVAN_INDEX or CARAVAN_DEFAULT_INDEX.", kind: Kind::Removed },
    Setting { env: Some("CARAVAN_MIRROR_ONLY"), toml: None, flags: "", default: "", doc: "Use CARAVAN_DEFAULT_INDEX.", kind: Kind::Removed },
    // what to install
    user(Some("CARAVAN_COOLDOWN"), Some("install.cooldown"), "--cooldown", "none", "Skip releases younger than this, to lower the risk of a compromised upload: `90s`, `30m`, `12h` or `3d` (up to `7d`). A bare number is days. If you set it to `0`, Caravan turns caravan.toml's cooldown off; set but empty is the same as unset. Caravan applies it in install, add, remove, update, prune, list --outdated, audit fix, test-deps, lib install and the aliases. Caravan doesn't hold back the versions already in the snapshot, exact pins (`== 0.30`), `dist`, `url` and `git` sources, or a DarkPAN's releases, which have no known upload date. If Caravan can't find a public CPAN release's upload date, it holds the release back."),
    user(Some("CARAVAN_COOLDOWN_EXEMPT"), Some("install.cooldown-exempt"), "--cooldown-exempt", "none", "Modules or distributions the cooldown doesn't hold back (comma-separated in the environment, a list in caravan.toml). Empty exempts nothing."),
    user(Some("CARAVAN_FEATURES"), Some("install.features"), "--feature, --all-features, --no-features", "none", "The cpanfile features to install (comma-separated in the environment). Empty selects none. The main CLI's project commands only."),
    Setting { env: Some("CARAVAN_TEST"), toml: None, flags: "", default: "", doc: "Project installs don't run dependencies' tests. Run caravan test-deps.", kind: Kind::Removed },
    user(Some("CARAVAN_PURE_PERL"), Some("install.pure-perl"), "--pure-perl, --no-pure-perl", "off, unless `PUREPERL_ONLY=1` is in PERL_MM_OPT", "If `1` (`true`), Caravan builds without compiled XS where a distribution can. It overrides `PUREPERL_ONLY=1` in PERL_MM_OPT (or `--pureperl-only` in PERL_MB_OPT): if it's unset and one of those is there, Caravan builds pure-Perl. The main CLI's project commands only."),
    user(Some("CARAVAN_LOCK_TEST_DEPS"), Some("install.lock-test-deps"), "", "off", "If `1` (`true`), caravan install and caravan update pin what the dependencies' tests need in cpanfile.snapshot, for caravan test-deps to run their suites with. If `0` (`false`), they don't, and the next install drops those entries. Set it in caravan.toml, so everyone who installs the project agrees; the variable is for one CI job. --frozen installs skip the test-only modules. The main CLI's project commands only."),
    // building
    user(Some("CARAVAN_DISTROPREFS"), Some("install.distroprefs"), "", "`vendor/prefs` only", "More directories of CPAN.pm distroprefs, read after the project's `vendor/prefs`: colon-separated in the environment (such as `~/.cpan/prefs`), a list relative to caravan.toml's directory in caravan.toml."),
    user(Some("CARAVAN_DISABLE"), Some("install.disable"), "", "none", "Build shortcuts to turn off, to find out whether one of them breaks a build: comma-separated in the environment, a list in caravan.toml. `all` turns them all off. If the variable is set but empty, it clears caravan.toml's list. If a name isn't one of the names below, Caravan warns and ignores it."),
    user(Some("CARAVAN_ENABLE"), Some("install.enable"), "", "none", "Build shortcuts to turn on that are off by default, because they are new: comma-separated in the environment, a list in caravan.toml. `all` turns them all on. If the variable is set but empty, it clears caravan.toml's list. If CARAVAN_DISABLE (`install.disable`) names a shortcut too, or `all`, it stays off. If a name isn't one of the names below, Caravan warns and ignores it."),
    user(Some("CARAVAN_SHOW_LOGS"), Some("install.show-logs"), "--show-logs, --no-show-logs", "on when stderr isn't a terminal, and for the main CLI", "If `1` (`true`), Caravan shows the end of a failed build's log; if `0` (`false`), it hides it. caravan cpanm shows it only when this is `1`, and otherwise says where build.log is, as cpanm does."),
    user(Some("CARAVAN_CONFIGURE_TIMEOUT"), Some("install.configure-timeout"), "", "`300`", "Seconds a configure step may go without output before Caravan stops it; `0` means no limit."),
    user(Some("CARAVAN_BUILD_TIMEOUT"), Some("install.build-timeout"), "", "`3600`", "Seconds a build step may go without output before Caravan stops it; `0` means no limit."),
    user(Some("CARAVAN_TEST_TIMEOUT"), Some("install.test-timeout"), "", "`1800`", "Seconds a test step may go without output before Caravan stops it; `0` means no limit. For caravan lib install -t, and for each suite caravan test-deps runs (its --timeout wins)."),
    user(Some("CARAVAN_RETRIES"), Some("install.retries"), "", "`2`", "How many more times Caravan tries a download or index fetch that failed in a way that can pass (a 5xx or 429 answer, a timeout, a dropped connection). If `0`, Caravan never tries again."),
    user(Some("CARAVAN_INDEX_MAX_AGE"), Some("install.index-max-age"), "", "`0`", "How long Caravan uses its copy of a package index (a mirror's 02packages) without asking the server whether it has changed: a time such as `30m` or `1h`, or a number of seconds. If `0`, Caravan asks on every run that looks modules up, with a conditional request that downloads the index only when it changed. When the server can't be reached, Caravan uses the copy it has and says so."),
    // checks
    user(Some("CARAVAN_NO_INTEGRITY"), None, "", "checks on", "If `1`, Caravan skips the archive checksum checks and updates. caravan.toml can't turn them off."),
    user(Some("CARAVAN_VERIFY_PAUSE_SIGNATURES"), Some("install.verify-pause-signatures"), "", "`false`", "Whether a new archive from public CPAN must be listed in a CHECKSUMS file signed by PAUSE. If `true`, Caravan refuses an archive that isn't, such as a release deleted from CPAN. The keys are built into Caravan, so you don't need gpg. PAUSE changes its signing key about once a year, so update Caravan regularly. PAUSE signs an author's whole CHECKSUMS file again when it changes, so once the author uploads something, Caravan refuses their older releases too until you update. If `false`, Caravan compares a new archive with the CHECKSUMS file on `www.cpan.org` without checking the signature, and refuses it if the checksum is different. Either way, if cpanfile.snapshot.sha256 already has an archive's checksum, Caravan checks the archive against that alone. Caravan doesn't check archives from other package indexes against CHECKSUMS. If `true`, caravan audit checks the recorded checksums too. caravan help install says what to do when Caravan doesn't know the signing key."),
    user(Some("CARAVAN_NO_AUDIT"), None, "", "checks on", "If `1`, Caravan skips the security advisory checks of caravan update, caravan list --outdated and caravan diff. caravan audit still runs. caravan.toml can't turn them off."),
    user(None, Some("audit.ignore.id"), "", "", "An `[[audit.ignore]]` entry acknowledges one security advisory: its `id`, or one of its CVEs. `caravan audit ack ID --reason TEXT [--until DATE]` adds an entry for each advisory the id, a CVE or a pattern such as `CPANSA-Net-Server-*` names that has none yet, by the advisory's own id."),
    user(None, Some("audit.ignore.reason"), "", "", "Why the advisory doesn't apply (required)."),
    user(None, Some("audit.ignore.until"), "", "no end", "A date (`YYYY-MM-DD`): from then on the advisory is reported again."),
    // running
    user(Some("CARAVAN_KEEP_PERL5LIB"), Some("exec.keep-perl5lib"), "", "off", "If `1` (`true`), caravan exec and caravan run keep the shell's PERL5LIB after the project's modules. Set it to `0` to override caravan.toml."),
    // other programs' variables Caravan reads
    user(Some("PERL_CARMEL_CPANFILE"), None, "--cpanfile", "the nearest cpanfile", "caravan carmel only: the cpanfile its commands use, as --cpanfile FILE. A relative path is from the current directory."),
    user(Some("PERL_CARTON_CPANFILE"), None, "--cpanfile", "the nearest cpanfile", "caravan carton only: the cpanfile its commands use, as --cpanfile FILE. A relative path is from the current directory."),
    user(Some("https_proxy"), None, "", "none", "The proxy for `https://` URLs (HTTPS_PROXY works too; lower case wins): `http://[user:password@]host:port`, or a SOCKS proxy (`socks5://`, `socks5h://`, `socks4://`, `socks4a://`). Caravan doesn't support `https://` proxies."),
    user(Some("http_proxy"), None, "", "none", "The proxy for `http://` URLs (HTTP_PROXY works too)."),
    user(Some("all_proxy"), None, "", "none", "The proxy for both when the other two are unset (ALL_PROXY works too)."),
    user(Some("no_proxy"), None, "", "none", "Comma-separated hosts reached without the proxy: a name covers its subdomains, an IP or CIDR block (`10.0.0.0/8`) its addresses, `host:port` that port only, `*` every host."),
    user(Some("NETRC"), None, "", "`~/.netrc`", "The `.netrc` file with logins for private indexes and mirrors, to keep credentials out of the cpanfile and caravan.toml. A line such as `machine darkpan.example.com login alice password s3cret` gives one host's login. Caravan sends the first matching `machine` entry that has a password as HTTP Basic auth; a password in the URL wins. Unlike curl, Caravan ignores `default` entries, so the login doesn't go to every host. If group or others can read the file, Caravan ignores it (`chmod 600 ~/.netrc`). Caravan never writes passwords to build.log. Use `https://` URLs: over plain http the password is sent unencrypted (Caravan warns)."),
    user(Some("SSL_CERT_FILE"), None, "", "the system's certificates", "A PEM file of CA certificates to trust besides Caravan's built-in ones (a company's, a TLS-inspecting proxy's). With it or SSL_CERT_DIR set, Caravan doesn't read the system's certificate store."),
    user(Some("SSL_CERT_DIR"), None, "", "the system's certificates", "Directories of PEM CA certificates, colon-separated, trusted as SSL_CERT_FILE's are."),
    // Caravan's own debugging and tests: docs/DESIGN.md
    internal("CARAVAN_TRACE", "1 prints a timeline of each build on stderr, and each caravan.toml setting in effect with where it came from."),
    internal("CARAVAN_EVENTS", "json prints progress as one JSON object per line instead of the usual output; json:FILE also appends it to FILE."),
    internal("CARAVAN_STATS", "Prints counters at exit."),
    internal("CARAVAN_MAKE_STATS", "Prints how many of a Makefile's commands caravan make ran itself, started without a shell, and gave to the shell. 2 also lists the ones it started."),
    internal("CARAVAN_SYSTEM_MAKE", "Set by Caravan for its own make: the system make's name, which is $(MAKE) in a Makefile that doesn't set it, and the make that runs a Makefile caravan make refuses."),
    internal("CARAVAN_MAKE_NO_FALLBACK", "Test hook: caravan make never goes to the system make. It fails on a Makefile it would leave to it (at once, or part-way under -j), and runs a Makefile from any ExtUtils::MakeMaker version."),
    internal("CARAVAN_MAKE_TESTING", "Test hook: lets caravan make run from the command line, with make's own arguments. Without it the command fails."),
    internal("CARAVAN_MAKE_PROBE", "Set by caravan make for a make it starts in its own process only to check that it could run the Makefile. Nothing runs."),
    internal("CARAVAN_MAKE_WHOLE_SECONDS", "Test hook: caravan make compares file times by the second, as a make without sub-second times does."),
    internal("CARAVAN_HIDE_INC", "Set by Caravan for the perls it runs: the @INC directories Caravan::Isolate hides."),
    internal("CARAVAN_SERIAL_ROOTS", "Test hook: resolves the roots one at a time."),
    internal("CARAVAN_NO_SPLIT_DEPS", "Test hook: no split of a dist's dependencies into early and late ones."),
    internal("CARAVAN_NO_CC_CACHE", "Test hook: no compiler probe cache."),
    internal("CARAVAN_CHECKER_VERIFY", "Test hook: checks the module checker's answers against perl's."),
    internal("CARAVAN_COOLDOWN_NOW", "Test hook: the time the cooldown counts from."),
    internal("CARAVAN_AUDIT_FEED_URL", "Test hook: where the advisory feed comes from."),
    internal("CARAVAN_AUDIT_RELEASE_URL", "Test hook: where the advisory release comes from."),
    internal("CARAVAN_TEST_PAUSE_KEY", "Test hook: the key (fingerprint and RSA modulus, in hex) that stands in for PAUSE's."),
    internal("CARAVAN_TEST_WEB", "Test hook: a directory of files standing in for MetaCPAN, cpanmetadb and CPAN."),
    internal("CARAVAN_TEST_SITE_DIR", "Test hook: an install base standing in for every perl's site library."),
    internal("CARAVAN_TEST_CC_PROBE_DIR", "Test hook: where the compiler probe's answer is kept, shared by tests with caches of their own."),
    internal("CARAVAN_TEST_HOLD_RESOLVE", "Test hook: holds a module's lookup open."),
    internal("CARAVAN_TEST_PANIC_INSTALL", "Test hook: a task that panics."),
    internal("CARAVAN_TEST_PANIC_DONE", "Test hook: a panic between a task's steps."),
    internal("CARAVAN_TEST_02PACKAGES", "Test hook: a real 02packages file for a unit test."),
    internal("CARAVAN_UNPACK_BENCH", "Test hook: a directory of archives for the unpack benchmark."),
];

/// The names CARAVAN_DISABLE (install.disable) takes besides `all`, and what Caravan does
/// unless the name turns it off: caravan-env(7) and caravan-toml(5) list them, Settings warns
/// about any other name, and a test checks that the code asks only for these
pub(crate) const DISABLE: &[(&str, &str)] = &[
    ("static", "If a distribution's META says `x_static_install: 1`, Caravan builds it without running Makefile.PL or Build.PL."),
    ("make-j", "Caravan passes `-jN` to make, from the build slots that are free."),
    ("split-deps", "Caravan starts a build while its runtime-only dependencies are still installing."),
    ("config-first", "Caravan schedules first the dependencies that Makefile.PL or Build.PL needs to run."),
    ("discover-first", "Caravan runs configure steps before builds, except a long C build (see `long-first`)."),
    ("xs-first", "Caravan builds C and XS distributions before pure-Perl ones."),
    ("long-first", "Caravan estimates a C build's time from the size of its C sources. If they come to 3 MB or more, as DBD-SQLite's do, the build competes for a build slot with the configure steps instead of waiting for them. If you turn it off, Caravan estimates every C build by the mean of the C builds in the run."),
    ("efficiency-cores", "While a long C build runs (see `long-first`) on a Mac with efficiency cores, Caravan starts its other steps at utility QoS, so that macOS runs them mostly on the efficiency cores and leaves the performance cores to the long build. If `long-first` is off, this does nothing."),
    ("chain-first", "Within a priority level, Caravan runs first the step with the longest estimated chain of dependents waiting on it."),
    ("static-early", "If a distribution's META says `dynamic_config: 0`, Caravan starts its dependencies as soon as it unpacks it."),
    ("lookahead", "While builds run, Caravan fetches and unpacks, on 8 threads, the distributions that META files list as requirements."),
    ("cc-probe", "Caravan caches whether a C compiler works, for each perl and compiler."),
    ("mm-shell", "Caravan has MakeMaker make directories with `mkdir -p` instead of perl. If you turn it off, `mm-dirs` and `mm-noop` are off too. Unix only, as are `mm-dirs` and `mm-noop`. All three are for the system make: they do nothing unless `caravan-make` is off."),
    ("mm-dirs", "If a Makefile's rules for the blib directories are exactly MakeMaker's, Caravan makes the directories and their `.exists` files before make."),
    ("mm-noop", "If a Makefile uses `$(NOOP)` only as a recipe line of its own, Caravan passes `NOOP=` to make."),
    ("mm-perl", "Caravan tells MakeMaker which perl runs Makefile.PL (`PERL=` in PERL_MM_OPT), so that it doesn't start that perl again to check it."),
    ("mm-make", "If gmake or gnumake is the same version of GNU make as make, Caravan runs Makefile.PL with MAKE set to that name, so that MakeMaker doesn't run `make -v` to find out which make it is. Unix only."),
    ("quiet-cc", "Caravan hides clang's repeated warnings about perl's own headers."),
    ("par-unpack", "Caravan writes an archive's files in parallel when it unpacks it."),
    ("par-rollout", "Caravan copies builds into the install directory in parallel."),
    ("distroprefs", "Caravan applies CPAN.pm distroprefs from `vendor/prefs` and CARAVAN_DISTROPREFS."),
    ("plenv-shim", "If perl on PATH is a plenv shim, caravan exec and caravan run put the bin directory of the perl plenv would pick ahead of it."),
];

/// The names CARAVAN_ENABLE (install.enable) takes besides `all`, and what Caravan does when
/// the name turns it on: listed, warned about and checked as `DISABLE` is
pub(crate) const ENABLE: &[(&str, &str)] = &[
    ("static-guess", "Caravan installs a pure-Perl distribution without running its Makefile.PL or Build.PL when the file is exactly Dist::Zilla's [MakeMaker] template (with dynamic_config 0) or a plain Module::Build::Tiny Build.PL, as if it said x_static_install: 1. Caravan copies the files ExtUtils::MakeMaker or Module::Build::Tiny would, and copies META.json to MYMETA.json. If the distribution has XS or C files, *.PL generators, AutoLoader modules or anything else the template doesn't, or ExtUtils::MakeMaker is older than 7.44, Caravan runs its build tool. Unix only."),
    ("caravan-make", "Caravan runs a Makefile that ExtUtils::MakeMaker wrote with its own make, in the same process, instead of the system make. If its make can't run a Makefile, or the Makefile is from an ExtUtils::MakeMaker version it isn't checked with, Caravan runs the system make. Unix only."),
];

/// The setting's list of names, for its page: indented "name  description" lines, which the
/// man pages and the website show as a two-column list
fn names_list(s: &Setting) -> Option<String> {
    let names = match s.env {
        Some("CARAVAN_DISABLE") => DISABLE,
        Some("CARAVAN_ENABLE") => ENABLE,
        _ => return None,
    };
    let w = names.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    Some(names.iter().map(|(n, d)| format!("  {n:w$}  {d}\n")).collect())
}

/// The settings a man page shows
fn shown() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter().filter(|s| s.kind == Kind::User)
}

/// A settings page (caravan-env(7), caravan-toml(5)), for its man page and the website
pub(crate) struct RefPage {
    pub(crate) title: &'static str,
    pub(crate) section: &'static str,
    pub(crate) name: &'static str,
    pub(crate) intro: &'static str,
    /// (key or variable, its description)
    pub(crate) entries: Vec<(String, String)>,
    pub(crate) see_also: &'static str,
}

impl RefPage {
    /// The page in roff
    pub(crate) fn roff(&self) -> String {
        use clap_mangen::roff::{bold, roman, Roff};
        let mut r = Roff::new();
        r.control("SH", ["NAME"]);
        r.text([roman(self.name)]);
        r.control("SH", ["DESCRIPTION"]);
        crate::help::text_to_roff(&mut r, self.intro);
        r.control("SH", [if self.section == "5" { "KEYS" } else { "VARIABLES" }]);
        for (head, body) in &self.entries {
            r.control("TP", []);
            r.text([bold(head.as_str())]);
            // the body's first paragraph, then any "  name  description" lines as a list
            let mut lines = body.lines();
            r.text([roman(lines.next().unwrap_or(""))]);
            let list: Vec<(&str, &str)> = lines.filter_map(|l| l.strip_prefix("  ")).filter_map(|l| l.split_once(' ')).map(|(n, d)| (n, d.trim_start())).collect();
            if !list.is_empty() {
                r.control("RS", []);
                for (n, d) in list {
                    r.control("TP", ["16"]);
                    r.text([bold(n)]);
                    r.text([roman(d)]);
                }
                r.control("RE", []);
            }
        }
        r.control("SH", ["SEE ALSO"]);
        r.text([roman(self.see_also)]);
        crate::help::copyright_sections(&mut r);
        crate::help::title_line(self.title, self.section) + &r.to_roff()
    }
}

/// `text` in lines of at most `width` columns, the first after `first` and the rest after
/// `rest` (a word longer than the line gets one of its own)
fn wrap(text: &str, first: &str, rest: &str, width: usize) -> String {
    let mut out = String::new();
    let mut line = first.to_string();
    let mut empty = true;
    for word in text.split_whitespace() {
        if !empty && line.chars().count() + 1 + word.chars().count() > width {
            out.push_str(line.trim_end());
            out.push('\n');
            line = rest.to_string();
            empty = true;
        }
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    out.push_str(line.trim_end());
    out.push('\n');
    out
}

impl RefPage {
    /// The page as plain text, for `caravan help env` and `caravan help toml` where man
    /// can't show it
    pub(crate) fn text(&self) -> String {
        let mut t = format!("{}\n\n{}\n\n{}:\n", self.name, self.intro, if self.section == "5" { "Keys" } else { "Variables" });
        for (head, body) in &self.entries {
            t.push_str(&format!("\n  {head}\n"));
            let mut lines = body.lines();
            t.push_str(&wrap(lines.next().unwrap_or(""), "      ", "      ", 80));
            let list: Vec<(&str, &str)> = lines.filter_map(|l| l.strip_prefix("  ")).filter_map(|l| l.split_once(' ')).map(|(n, d)| (n, d.trim_start())).collect();
            if !list.is_empty() {
                let w = list.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
                t.push('\n');
                for (n, d) in list {
                    t.push_str(&wrap(d, &format!("        {n:w$} "), &" ".repeat(9 + w), 80));
                }
            }
        }
        t.push_str(&format!("\nSee also: {}\n", self.see_also));
        t
    }
}

/// caravan-env(7)
pub(crate) fn env_page() -> String {
    env_doc().roff()
}

/// caravan-env(7)'s content
pub(crate) fn env_doc() -> RefPage {
    let entries = shown()
        .filter_map(|s| {
            let env = s.env?;
            let mut body = s.doc.to_string();
            if !s.default.is_empty() {
                body.push_str(&format!(" Default: {}.", s.default));
            }
            if let Some(t) = s.toml {
                body.push_str(&format!(" caravan.toml: `{t}`."));
            }
            if !s.flags.is_empty() {
                body.push_str(&format!(" Overridden by {}.", s.flags));
            }
            if let Some(l) = names_list(s) {
                body.push_str("\n\n");
                body.push_str(&l);
            }
            Some((env.to_string(), body))
        })
        .collect();
    RefPage {
        title: "CARAVAN-ENV",
        section: "7",
        name: "caravan-env - the environment variables Caravan reads",
        intro: "Each setting is taken on its own from the highest level that sets it: the
command line, then the environment, then the project's caravan.toml (see
caravan-toml(5)), then the default. A list replaces a lower level's list. A switch
set to `0` in the environment turns caravan.toml's off. Package indexes are the
exception: all the levels' join one list.

To use a setting across several commands, export it:

  export CARAVAN_DEFAULT_INDEX=https://cpan.corp.example/
  caravan install --frozen
  caravan tool install Perl::Critic",
        entries,
        see_also: "caravan(1), caravan-toml(5)",
    }
}

/// caravan-toml(5)
pub(crate) fn toml_page() -> String {
    toml_doc().roff()
}

/// caravan-toml(5)'s content
pub(crate) fn toml_doc() -> RefPage {
    let entries = shown()
        .filter_map(|s| {
            let key = s.toml?;
            let mut body = s.doc.to_string();
            if !s.default.is_empty() {
                body.push_str(&format!(" Default: {}.", s.default));
            }
            if let Some(e) = s.env {
                body.push_str(&format!(" Environment: `{e}`."));
            }
            if !s.flags.is_empty() {
                body.push_str(&format!(" Command line: {}.", s.flags));
            }
            if let Some(l) = names_list(s) {
                body.push_str("\n\n");
                body.push_str(&l);
            }
            Some((key.to_string(), body))
        })
        .collect();
    RefPage {
        title: "CARAVAN-TOML",
        section: "5",
        name: "caravan-toml - a project's shared settings for the main CLI",
        intro: "A caravan.toml next to the cpanfile gives everyone working on the project, and
CI, the same defaults for the main CLI's settings. Commit it with the project.

  [install]
  cooldown = \"3d\"
  cooldown-exempt = [\"My::Internal\"]
  features = [\"postgres\"]
  pure-perl = true
  lock-test-deps = true

  [[index]]
  name = \"corp\"
  url = \"https://pan.corp.example/\"

  [sources]
  \"Corp::Util\" = { index = \"corp\" }

To replace public CPAN with a mirror, add `default = true` to its `[[index]]`.
To use an index only for the modules `[sources]` names, add `explicit = true`.

  [perl]
  download = false

  [exec]
  keep-perl5lib = true

  [[audit.ignore]]
  id = \"CPANSA-Foo-2024-01\"
  reason = \"patched in our Foo 1.201\"
  until = \"2027-06-30\"

Only these keys: any other is an error naming the file and line, so a typo
can't switch a setting off. caravan.toml can't turn off integrity checks or the
security audit, or run commands. The cpanfile keeps the requirements, and
.perl-version the perl.

Caravan reads only the caravan.toml next to the project's cpanfile (or next to
--cpanfile FILE), never a parent directory's. Only the project commands read
it, including the aliases' (caravan carton, caravan carmel, caravan cpm install
with a cpanfile, caravan cpanm --installdeps .). Scripts' environments, caravan
lib, caravan tool and the aliases' other commands ignore it. The environment (caravan-env(7))
overrides it, and the command line overrides both.",
        entries,
        see_also: "caravan(1), caravan-env(7), caravan-install(1)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The quoted `"CARAVAN_..."` names in the sources but this file: all, and those outside
    /// the tests
    fn code_vars() -> (BTreeSet<String>, BTreeSet<String>) {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("reference.rs") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let re = regex::Regex::new(r#""(CARAVAN_[A-Z0-9_]+)""#).unwrap();
        let (mut vars, mut outside) = (BTreeSet::new(), BTreeSet::new());
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            vars.extend(re.captures_iter(&text).map(|c| c[1].to_string()));
            let code = text.split("#[cfg(test)]").next().unwrap();
            outside.extend(re.captures_iter(code).map(|c| c[1].to_string()));
        }
        (vars, outside)
    }

    /// The names the code asks `Settings::disabled` about (`disabled("make-j")`, and
    /// `off("mm-dirs")` in the MakeMaker shortcuts), outside the tests
    fn code_names(calls: &str) -> BTreeSet<String> {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let re = regex::Regex::new(&format!(r#"\b(?:{calls})\("([^"]*)"\)"#)).unwrap();
        let mut names = BTreeSet::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code = text.split("#[cfg(test)]").next().unwrap();
            names.extend(re.captures_iter(code).map(|c| c[1].to_string()));
        }
        names
    }

    #[test]
    fn the_text_pages_fit_80_columns_and_list_the_disable_names() {
        for page in [env_doc(), toml_doc()] {
            let text = page.text();
            let entries = text.split_once("\n\n").unwrap().1.split_once(page.intro).unwrap().1;
            assert!(entries.lines().all(|l| l.chars().count() <= 80 || !l.trim().contains(' ')), "{entries}");
            for (n, _) in DISABLE {
                assert!(text.lines().any(|l| l.trim_start().starts_with(&format!("{n} "))), "{n} in {}", page.name);
            }
        }
        assert_eq!(wrap("a bb ccc", "> ", "  ", 6), "> a bb\n  ccc\n");
    }

    #[test]
    fn disable_names_match_the_code() {
        let table: BTreeSet<String> = DISABLE.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(table.len(), DISABLE.len(), "a name twice in reference::DISABLE");
        let code = code_names("disabled|off");
        let missing: Vec<_> = code.difference(&table).collect();
        assert!(missing.is_empty(), "asked for by the code but not in reference::DISABLE: {missing:?}");
        let unread: Vec<_> = table.difference(&code).collect();
        assert!(unread.is_empty(), "in reference::DISABLE but nothing asks for it: {unread:?}");
    }

    #[test]
    fn enable_names_match_the_code() {
        let table: BTreeSet<String> = ENABLE.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(table.len(), ENABLE.len(), "a name twice in reference::ENABLE");
        assert!(ENABLE.iter().all(|(n, _)| !DISABLE.iter().any(|(d, _)| d == n)), "a name in both tables");
        assert_eq!(code_names(r"settings\.enabled"), table, "the code's enabled(..) names and reference::ENABLE");
        for page in [env_doc(), toml_doc()] {
            let (_, body) = page.entries.iter().find(|(k, _)| k == "CARAVAN_ENABLE" || k == "install.enable").unwrap();
            for (n, d) in ENABLE {
                assert!(body.lines().any(|l| l.starts_with(&format!("  {n} ")) && l.ends_with(d)), "{n} in {}", page.name);
            }
        }
    }

    #[test]
    fn the_pages_list_the_disable_names() {
        for page in [env_doc(), toml_doc()] {
            let (_, body) = page.entries.iter().find(|(k, _)| k == "CARAVAN_DISABLE" || k == "install.disable").unwrap();
            for (n, d) in DISABLE {
                assert!(body.lines().any(|l| l.starts_with(&format!("  {n} ")) && l.ends_with(d)), "{n} in {}", page.name);
            }
        }
        let roff = env_page();
        assert!(roff.contains(".RS\n.TP 16\n\\fBstatic\\fR"), "{roff}");
    }

    #[test]
    fn every_caravan_variable_is_in_the_table_and_read_by_the_code() {
        let table: BTreeSet<String> = SETTINGS.iter().filter_map(|s| s.env).filter(|e| e.starts_with("CARAVAN_")).map(String::from).collect();
        let (code, outside) = code_vars();
        let missing: Vec<_> = code.difference(&table).collect();
        assert!(missing.is_empty(), "read by the code but not in reference::SETTINGS: {missing:?}");
        let unread: Vec<_> = table.difference(&code).collect();
        assert!(unread.is_empty(), "in reference::SETTINGS but not read by the code: {unread:?}");
        // a user's variable is read by Caravan itself, not only by its tests
        let tests_only: Vec<_> = SETTINGS.iter().filter(|s| s.kind == Kind::User).filter_map(|s| s.env).filter(|e| e.starts_with("CARAVAN_") && !outside.contains(*e)).collect();
        assert!(tests_only.is_empty(), "named only in tests: {tests_only:?}");
    }

    #[test]
    fn the_readme_names_only_variables_in_the_table() {
        let readme = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
        let re = regex::Regex::new(r"\bCARAVAN_[A-Z0-9_]+\b").unwrap();
        let table: BTreeSet<&str> = SETTINGS.iter().filter_map(|s| s.env).collect();
        let unknown: BTreeSet<&str> = re.find_iter(&readme).map(|m| m.as_str()).filter(|v| !table.contains(v)).collect();
        assert!(unknown.is_empty(), "README.md names variables caravan doesn't read: {unknown:?}");
    }

    #[test]
    fn caravan_toml_keys_match_caravan_toml() {
        let mut code: BTreeSet<String> = BTreeSet::new();
        for (table, keys) in crate::caravan_toml::ENV {
            for (key, env) in keys.iter() {
                code.insert(format!("{table}.{key}"));
                let s = SETTINGS.iter().find(|s| s.toml == Some(&format!("{table}.{key}"))).unwrap_or_else(|| panic!("{table}.{key} isn't in reference::SETTINGS"));
                assert_eq!(s.env, Some(*env), "{table}.{key}'s variable");
            }
        }
        code.extend(crate::caravan_toml::INDEX_KEYS.iter().map(|k| format!("index.{k}")));
        code.insert("sources".to_string());
        code.extend(crate::caravan_toml::IGNORE_KEYS.iter().map(|k| format!("audit.ignore.{k}")));
        let table: BTreeSet<String> = SETTINGS.iter().filter_map(|s| s.toml).map(String::from).collect();
        assert_eq!(table, code);
    }

    fn default_of(env: &str) -> &'static str {
        SETTINGS.iter().find(|s| s.env == Some(env)).unwrap().default.trim_matches('`')
    }

    #[test]
    fn defaults_match_the_code() {
        let t = crate::settings::Timeouts::default();
        assert_eq!(default_of("CARAVAN_CONFIGURE_TIMEOUT"), t.configure.to_string());
        assert_eq!(default_of("CARAVAN_BUILD_TIMEOUT"), t.build.to_string());
        assert_eq!(default_of("CARAVAN_TEST_TIMEOUT"), t.test.to_string());
        assert_eq!(default_of("CARAVAN_RETRIES"), crate::settings::RETRIES.to_string());
        assert!(SETTINGS.iter().find(|s| s.env == Some("CARAVAN_COOLDOWN")).unwrap().doc.contains(&format!("up to `{}d`", crate::cooldown::MAX / 86400)));
    }

    #[test]
    fn flags_are_options_of_the_main_cli() {
        let mut options: BTreeSet<String> = BTreeSet::new();
        for (path, _) in crate::help::pages() {
            let p: Vec<&str> = path.iter().map(String::as_str).collect();
            options.extend(crate::help::options(&p));
        }
        for s in SETTINGS.iter().filter(|s| s.kind == Kind::User && !s.doc.starts_with("caravan carton only")) {
            for flag in s.flags.split(", ").filter(|f| f.starts_with("--")) {
                assert!(options.contains(flag), "{flag} ({:?}) isn't an option of any main-CLI command", s.env);
            }
        }
    }

    #[test]
    fn pages_list_the_user_settings_only() {
        let env = env_page();
        assert!(env.contains("CARAVAN_COOLDOWN") && env.contains("SSL_CERT_FILE"));
        assert!(!env.contains("CARAVAN_TEST_WEB") && !env.contains("CARAVAN_MIRROR"), "internal and removed ones stay out");
        let toml = toml_page();
        assert!(toml.contains("install.cooldown") && toml.contains("audit.ignore.until"));
    }
}
