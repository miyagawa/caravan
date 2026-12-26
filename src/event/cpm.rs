//! cpm's terminal output, for the cpm front end (src/cpm.rs), as App::cpm 1.1.7 prints it:
//! everything on stderr.
//!
//! - plain (stderr isn't a terminal, CI, -v, or `--progress plain`): one line per dist when
//!   it's built or tested ("DONE build Foo-1.0", "DONE test Foo-1.0"), or reused ("DONE fetch
//!   Foo-1.0 (using prebuilt)"), and one per failure with its phase ("FAIL configure
//!   Foo-1.0", "FAIL resolve Foo::Bar"); then "Installing distributions...";
//! - -v: every step's line, with the process id and the step's time ("51234 DONE configure
//!   (0.301sec) Foo-1.0"), and "DONE install Foo-1.0" for each dist installed;
//! - tty (`--progress tty`, or auto on a terminal): one line per worker redrawn in place
//!   ("| building    Foo-1.0") and "--- 3/12 ---", then "DONE install Foo-1.0" for each;
//!
//! and at the end the failures again ("FAIL install Foo-1.0"), "N distributions installed."
//! and, after a failure, where build.log is (or the log itself, --show-build-log-on-failure).
//! Colour: --color, or stdout on a terminal, as cpm decides; --no-color.
//!
//! The engine's events are read here as cpm's tasks: a job is one dist (or a module that
//! didn't resolve), its steps are fetch, configure and build (with its tests). build.log
//! keeps cpanm's text.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::{Done, Event, Level, Sink, Step, Via, print_to, term_width};

/// How the cpm front end prints, set once before the run
#[derive(Clone, Debug, Default)]
pub struct Mode {
    pub verbose: bool,
    /// the terminal progress (cpm's --progress tty)
    pub tty: bool,
    pub color: bool,
    /// --test: a dist's line is "DONE test", not "DONE build"
    pub test: bool,
    /// worker lines in the terminal progress
    pub workers: usize,
}

static MODE: OnceLock<Mode> = OnceLock::new();

/// The cpm front end prints cpm's lines from here on
pub fn set_mode(m: Mode) {
    let _ = MODE.set(m);
}

/// cpm's output is on: the front end is cpm
pub fn mode() -> Option<&'static Mode> {
    MODE.get()
}

/// cpm's --progress auto: the terminal progress on an interactive terminal at least 61
/// columns wide, outside CI, without -v
pub fn tty_default(verbose: bool) -> bool {
    let ci = ["CI", "AUTOMATED_TESTING", "AUTHOR_TESTING"].iter().any(|k| std::env::var(k).is_ok_and(|v| !v.is_empty() && v != "0"));
    !ci && !verbose && std::io::IsTerminal::is_terminal(&std::io::stderr()) && tty_width().is_some_and(|w| w > 60)
}

/// stderr's width, if it's a terminal that says
fn tty_width() -> Option<usize> {
    // SAFETY: TIOCGWINSZ fills a winsize, which is plain data
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    (unsafe { libc::ioctl(2, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0).then_some(ws.ws_col as usize)
}

/// A job as cpm's tasks see it
#[derive(Default)]
struct Job {
    /// the module it was asked for (resolving)
    module: Option<String>,
    /// its dist, once known
    dist: Option<String>,
    /// a target given as a path, a URL or a git repository: cpm names it by that
    uri: Option<String>,
    /// the resolver it was last looked up in, by cpm's name for it (MetaDB)
    from: Option<&'static str>,
    /// the step running, and since when
    step: Option<(&'static str, Instant)>,
    /// the phase of a step that failed or ended N/A (the job's failure comes next)
    bad: Option<&'static str>,
    /// its FAIL line is out
    failed: bool,
    /// no dist has its module
    unresolved: bool,
    /// its requirement is satisfied: the cpanm message that comes next isn't printed
    satisfied: bool,
    /// what the progress shows it doing ("building"), and its worker line
    ing: Option<&'static str>,
    slot: Option<usize>,
}

impl Job {
    /// what cpm calls it: its dist, or the URI it was given as
    fn name(&self) -> Option<String> {
        self.uri.clone().or_else(|| self.dist.clone())
    }
}

#[derive(Default)]
struct State {
    jobs: HashMap<u64, Job>,
    /// dists done (their DONE line is out), and those of them reused prebuilt
    done: BTreeSet<String>,
    prebuilt: BTreeSet<String>,
    /// a dist's name in cpm's lines, when it's not the dist (a URI)
    names: HashMap<String, String>,
    /// dists that failed or weren't built (a dependency failed), and modules that didn't resolve
    failed: BTreeSet<String>,
    unresolved: BTreeSet<String>,
    /// the terminal progress: its worker lines' jobs, whether it's on the terminal, its spinner
    slots: Vec<Option<u64>>,
    on: bool,
    drawn: usize,
    spin: usize,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static TICKER: AtomicBool = AtomicBool::new(false);

fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut g = STATE.lock().unwrap();
    f(g.get_or_insert_with(State::default))
}

/// "Foo-1.0.tar.gz", a URL or a path: "Foo-1.0"
fn dist_of(s: &str) -> String {
    let base = s.trim_end_matches('/').rsplit('/').next().unwrap_or(s);
    [".tar.gz", ".tgz", ".tar.bz2", ".zip", ".git"].iter().find_map(|x| base.strip_suffix(x)).unwrap_or(base).to_string()
}

fn mode_or_default() -> Mode {
    mode().cloned().unwrap_or_default()
}

const COLORS: &[(&str, u8)] = &[("FAIL", 31), ("DONE", 32), ("WARN", 33)];

/// One of cpm's lines (App::cpm::Logger): "DONE build Foo-1.0", "FAIL resolve Foo", or with
/// -v "51234 DONE build     (0.120sec) Foo-1.0"; `optional` in parentheses after it
fn line(m: &Mode, verbose: bool, result: &str, kind: Option<&str>, msg: &str, optional: Option<&str>) -> String {
    let paint = |s: &str, code: u8| if m.color { format!("\x1b[{code}m{s}\x1b[m") } else { s.to_string() };
    let res = match COLORS.iter().find(|(r, _)| *r == result) {
        Some((_, c)) => paint(result, *c),
        None => result.to_string(),
    };
    let opt = match optional {
        Some(o) if m.color => format!("\x1b[1;37m ({o})\x1b[m"),
        Some(o) => format!(" ({o})"),
        None => String::new(),
    };
    let msg = msg.trim_end_matches('\n');
    if verbose {
        let k = kind.unwrap_or("");
        let pad = " ".repeat(9usize.saturating_sub(k.len()));
        let k = if k.is_empty() { String::new() } else { paint(k, 36) };
        format!("{} {res} {k}{pad} {msg}{opt}\n", std::process::id())
    } else {
        let mut out = res;
        if let Some(k) = kind {
            out.push(' ');
            out.push_str(&paint(k, 36));
        }
        format!("{out} {msg}{opt}\n")
    }
}

/// A step's phase in cpm's words; a build that ran its tests failed in "test" when the
/// failed command was the tests
fn phase(step: &Step, log: Option<&str>) -> &'static str {
    match step {
        Step::Fetch(_) | Step::Clone(_) | Step::Checkout(_) => "fetch",
        Step::Configure(_) => "configure",
        Step::Build { test: true, .. } if log.and_then(|l| l.lines().next()).is_some_and(|c| c.split_whitespace().any(|w| w == "test")) => "test",
        Step::Build { .. } => "build",
    }
}

fn ing(step: &Step) -> &'static str {
    match step {
        Step::Fetch(_) | Step::Clone(_) | Step::Checkout(_) => "fetching",
        Step::Configure(_) => "configuring",
        Step::Build { .. } => "building",
    }
}

/// cpm's name for a resolver
fn resolver(via: &Via) -> &'static str {
    match via {
        Via::MetaDB => "MetaDB",
        Via::MetaCPAN => "MetaCPAN",
        Via::Pins(name) if name.contains("snapshot") => "Snapshot",
        Via::Pins(_) | Via::Mirror(_) | Via::File(_) => "02Packages",
    }
}

/// The engine's events, as cpm prints its tasks
pub struct Cpm {
    m: Mode,
}

impl Cpm {
    /// `run`: the engine's run, which the terminal progress shows (not a report after it)
    pub(super) fn new(run: bool) -> Cpm {
        let m = mode_or_default();
        if m.tty && run {
            with_state(|st| {
                st.on = true;
                if st.slots.is_empty() {
                    st.slots = vec![None; m.workers.max(1)];
                }
            });
            if !TICKER.swap(true, Ordering::Relaxed) {
                std::thread::spawn(|| {
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        let m = mode_or_default();
                        with_state(|st| {
                            if st.on {
                                draw(&m, st);
                            }
                        });
                    }
                });
            }
        }
        Cpm { m }
    }

    /// A line of the run: not while the terminal progress is on (cpm is silent then)
    fn say(&self, _st: &mut State, text: &str) {
        if !self.m.tty {
            print_to(text, true);
        }
    }

    /// A line the terminal progress doesn't hide (bead's own warnings): above the progress
    fn above(&self, st: &mut State, text: &str) {
        clear(st);
        print_to(text, true);
    }

    fn fail_line(&self, st: &mut State, job: u64, kind: &'static str) {
        let j = st.jobs.entry(job).or_default();
        if j.failed {
            return;
        }
        j.failed = true;
        let name = j.name().or_else(|| j.module.clone()).unwrap_or_default();
        st.failed.insert(name.clone());
        let text = line(&self.m, self.m.verbose, "FAIL", Some(kind), &name, None);
        self.say(st, &text);
    }

    fn release(st: &mut State, job: u64) {
        if let Some(j) = st.jobs.get_mut(&job) {
            j.ing = None;
            if let Some(s) = j.slot.take()
                && let Some(slot) = st.slots.get_mut(s)
            {
                *slot = None;
            }
        }
    }

    fn busy(st: &mut State, job: u64, what: &'static str) {
        let free = st.slots.iter().position(Option::is_none);
        let j = st.jobs.entry(job).or_default();
        j.ing = Some(what);
        if j.slot.is_none()
            && let Some(s) = free
        {
            j.slot = Some(s);
            st.slots[s] = Some(job);
        }
    }

    fn handle(&self, st: &mut State, job: u64, ev: &Event) {
        let m = &self.m;
        match ev {
            // a path, URL or git target (no dist name yet): cpm names it by its URI, a path
            // as an absolute file: URL; a CPAN URL by its dist; a cpanfile url or git by that, as written
            Event::Resolved { dist: "", uri: Some(uri), .. } => {
                st.jobs.entry(job).or_default().uri = Some(uri.to_string());
            }
            Event::Resolved { module, dist: "", .. } => {
                if !module.contains("/authors/id/") || module.contains(".git") {
                    // a path as cpm names it: absolute (maybe_abs), not file://./x
                    let uri = if module.contains("://") || module.starts_with("git@") {
                        module.to_string()
                    } else {
                        format!("file://{}", std::path::absolute(module).map(|p| p.display().to_string()).unwrap_or_else(|_| module.to_string()))
                    };
                    st.jobs.entry(job).or_default().uri = Some(uri);
                }
            }
            Event::Resolved { module, dist, .. } => {
                let j = st.jobs.entry(job).or_default();
                j.module = Some(module.to_string());
                j.dist = Some(dist.to_string());
                Self::release(st, job);
                if m.verbose {
                    let from = st.jobs.get(&job).and_then(|j| j.from).map(|f| format!("from {f}"));
                    let text = line(m, true, "DONE", Some("resolve"), &format!("{module} -> {dist}"), from.as_deref());
                    self.say(st, &text);
                }
            }
            Event::Working { module } => {
                st.jobs.entry(job).or_default().module.get_or_insert_with(|| module.to_string());
            }
            Event::Started(step) => {
                let j = st.jobs.entry(job).or_default();
                match step {
                    Step::Configure(d) | Step::Build { dist: d, .. } => j.dist = Some(d.clone()),
                    Step::Fetch(u) | Step::Clone(u) => {
                        j.dist.get_or_insert_with(|| dist_of(u));
                    }
                    Step::Checkout(_) => {}
                }
                j.step = Some((phase(step, None), Instant::now()));
                j.bad = None;
                Self::busy(st, job, ing(step));
            }
            Event::Ended { step, result } => {
                let j = st.jobs.entry(job).or_default();
                let started = j.step.take();
                Self::release(st, job);
                let Some(step) = step else { return };
                let j = st.jobs.entry(job).or_default();
                if *result != "OK" {
                    j.bad = Some(phase(step, None));
                    return;
                }
                if m.verbose {
                    let name = j.name().unwrap_or_else(|| dist_of(step.subject()));
                    let secs = started.map(|(_, t)| format!("({:.3}sec) ", t.elapsed().as_secs_f64())).unwrap_or_default();
                    let mut text = String::new();
                    match step {
                        Step::Build { test: true, .. } => {
                            text.push_str(&line(m, true, "DONE", Some("build"), &name, None));
                            text.push_str(&line(m, true, "DONE", Some("test"), &format!("{secs}{name}"), None));
                        }
                        _ => text.push_str(&line(m, true, "DONE", Some(phase(step, None)), &format!("{secs}{name}"), None)),
                    }
                    self.say(st, &text);
                }
            }
            Event::Failed { step, msg, always, log } => {
                Self::release(st, job);
                let j = st.jobs.entry(job).or_default();
                let running = j.step.take().map(|(k, _)| k);
                let kind = step.map(|s| phase(s, *log)).or(j.bad).or(running);
                if !*always {
                    // a retry, or what the job's failure says next
                    if let Some(k) = kind {
                        j.bad = Some(k);
                    }
                    return;
                }
                if let Some(module) = j.module.clone().filter(|_| j.unresolved && j.name().is_none()) {
                    st.unresolved.insert(module.clone());
                    if !std::mem::replace(&mut j.failed, true) {
                        let text = line(m, m.verbose, "FAIL", Some("resolve"), &module, None);
                        self.say(st, &text);
                    }
                } else if let Some(k) = kind {
                    self.fail_line(st, job, k);
                } else if let Some(d) = j.name() {
                    // a dependency failed: not built, and said at the end
                    st.failed.insert(d);
                } else if !j.failed {
                    j.failed = true;
                    let text = line(m, m.verbose, "FAIL", None, msg, None);
                    self.say(st, &text);
                }
            }
            Event::Finished { dist, how } => {
                Self::release(st, job);
                let name = st.jobs.get(&job).and_then(|j| j.uri.clone()).unwrap_or_else(|| dist.to_string());
                if name != *dist {
                    st.names.insert(dist.to_string(), name.clone());
                }
                st.failed.remove(&name);
                if !st.done.insert(name.clone()) {
                    return;
                }
                if matches!(how, Done::Prebuilt { .. }) {
                    st.prebuilt.insert(name.clone());
                }
                let dist = &name.as_str();
                let text = match how {
                    Done::Prebuilt { .. } => line(m, m.verbose, "DONE", Some("fetch"), dist, Some("using prebuilt")),
                    // with -v the step's lines said it
                    _ if m.verbose => return,
                    _ => line(m, false, "DONE", Some(if m.test { "test" } else { "build" }), dist, None),
                };
                self.say(st, &text);
            }
            // a lookup: the progress shows the job resolving; -v names the resolver
            Event::Resolving { module, via } => {
                let j = st.jobs.entry(job).or_default();
                j.from = Some(resolver(via));
                j.module.get_or_insert_with(|| module.to_string());
                if m.tty {
                    Self::busy(st, job, "resolving");
                }
            }
            Event::ResolveFailed { module } => {
                let j = st.jobs.entry(job).or_default();
                j.module.get_or_insert_with(|| module.to_string());
                j.unresolved = true;
            }
            // in build.log only (its message is cpanm's chat)
            Event::Satisfied { quiet: true, .. } => {}
            Event::Satisfied { module, version, latest, .. } => {
                st.jobs.entry(job).or_default().satisfied = true;
                let msg = if *latest { format!("{module} is up to date. ({version})") } else { format!("{module}, you already have {version}") };
                let text = line(m, m.verbose, "DONE", Some("install"), &msg, None);
                self.say(st, &text);
            }
            Event::Message { level: Level::Diag { always: true }, text } => {
                let t = text.trim_end_matches('\n');
                if st.jobs.get_mut(&job).is_some_and(|j| std::mem::take(&mut j.satisfied)) {
                    // cpanm's words for the Satisfied just said
                } else if !t.is_empty() {
                    // bead's own (distroprefs, a cooldown, a warning): as cpm's WARN when it's one
                    let text = match t.strip_prefix("! ") {
                        Some(w) if !w.contains('\n') => line(m, false, "WARN", None, w, None),
                        _ => format!("{t}\n"),
                    };
                    self.above(st, &text);
                }
            }
            Event::RolledOut { dists, .. } => {
                if !m.verbose && !m.tty {
                    print_to("Installing distributions...\n", true);
                }
                if m.verbose || m.tty {
                    let mut names: Vec<String> = dists.iter().map(|(d, _)| st.names.get(d).unwrap_or(d).clone()).collect();
                    names.sort();
                    let text: String = names.iter().map(|d| line(m, m.verbose, "DONE", Some("install"), d, st.prebuilt.contains(d).then_some("using prebuilt"))).collect();
                    print_to(&text, true);
                }
            }
            Event::Installed { n, .. } => {
                let mut text = String::new();
                for d in &st.failed {
                    text.push_str(&line(m, false, "FAIL", Some("install"), d, None));
                }
                for module in &st.unresolved {
                    text.push_str(&line(m, false, "FAIL", Some("resolve"), module, None));
                }
                text.push_str(&format!("{n} distribution{} installed.\n", if *n > 1 { "s" } else { "" }));
                print_to(&text, true);
            }
            _ => {}
        }
    }
}

impl Sink for Cpm {
    fn emit(&self, job: u64, ev: &Event) {
        with_state(|st| self.handle(st, job, ev));
    }

    fn finish(&self) {
        with_state(|st| {
            clear(st);
            st.on = false;
        });
    }
}

/// Take the terminal progress off the terminal (cpm: one "\e[1A\e[K" per line)
fn clear(st: &mut State) {
    if st.drawn > 0 {
        print_to(&"\x1b[1A\x1b[K".repeat(st.drawn), true);
        st.drawn = 0;
    }
}

const SPINNER: [&str; 4] = ["\\", "|", "/", "-"];

/// The terminal progress (App::cpm::Logger::Terminal): a line per worker, what it's doing
/// and to which dist, then how many dists are done of how many
fn draw(m: &Mode, st: &mut State) {
    st.spin = (st.spin + 1) % SPINNER.len();
    let width = term_width();
    let truncate = |s: &str| {
        let max = width.saturating_sub(14);
        if s.chars().count() <= max {
            s.to_string()
        } else if max <= 3 {
            ".".repeat(max)
        } else {
            format!("{}...", s.chars().take(max - 3).collect::<String>())
        }
    };
    let mut out = String::new();
    for slot in &st.slots {
        let j = slot.and_then(|id| st.jobs.get(&id)).filter(|j| j.ing.is_some());
        let (spin, what, name) = match j {
            Some(j) => (SPINNER[st.spin], j.ing.unwrap_or("idle"), j.name().or_else(|| j.module.clone()).unwrap_or_default()),
            None => (" ", "idle", String::new()),
        };
        let what = format!("{what:<11}");
        let what = if m.color { format!("\x1b[1;30m{what}\x1b[m") } else { what };
        out.push_str(&format!("{spin} {what} {}\n", truncate(&name)));
    }
    let all = st.jobs.values().filter(|j| j.dist.is_some()).count();
    let done = st.done.len() + st.failed.len();
    out.push_str(&format!("--- {}/{} ---\n", done.min(all.max(done)), all.max(done)));
    clear(st);
    print_to(&out, true);
    st.drawn = st.slots.len() + 1;
}

/// A dist that couldn't be installed into the lib: its FAIL line now, and at the end
pub fn install_failed(dist: &str) {
    let m = mode_or_default();
    let name = with_state(|st| {
        let name = st.names.get(dist).cloned().unwrap_or_else(|| dist.to_string());
        st.failed.insert(name.clone());
        name
    });
    print_to(&line(&m, m.verbose, "FAIL", Some("install"), &name, None), true);
}

/// Something failed in this run: a dist, a module, or the lib's install
pub fn any_failed() -> bool {
    with_state(|st| !st.failed.is_empty() || !st.unresolved.is_empty())
}

/// After a failure: where build.log is, or (`show`: --show-build-log-on-failure) the log
pub fn after_failure(log: &std::path::Path, show: bool) {
    if show {
        if let Ok(text) = std::fs::read(log) {
            let mut e = std::io::stderr();
            let _ = std::io::Write::write_all(&mut e, &text);
        }
    } else {
        print_to(
            &format!("See {} for details.\nYou may want to execute cpm with --show-build-log-on-failure,\nso that the build.log is automatically dumped on failure.\n", log.display()),
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the state after the events (the terminal progress mode prints nothing)
    fn run(m: Mode, events: &[(u64, Event)]) -> State {
        let mut st = State::default();
        let sink = Cpm { m };
        for (job, ev) in events {
            sink.handle(&mut st, *job, ev);
        }
        st
    }

    #[test]
    fn lines() {
        let m = Mode::default();
        assert_eq!(line(&m, false, "DONE", Some("build"), "Foo-1.0", None), "DONE build Foo-1.0\n");
        assert_eq!(line(&m, false, "DONE", Some("fetch"), "Foo-1.0", Some("using prebuilt")), "DONE fetch Foo-1.0 (using prebuilt)\n");
        assert_eq!(line(&m, false, "WARN", None, "careful", None), "WARN careful\n");
        let v = line(&m, true, "DONE", Some("configure"), "(0.100sec) Foo-1.0", None);
        assert_eq!(v, format!("{} DONE configure (0.100sec) Foo-1.0\n", std::process::id()));
        let v = line(&m, true, "DONE", Some("fetch"), "Foo-1.0", None);
        assert_eq!(v, format!("{} DONE fetch     Foo-1.0\n", std::process::id()));
        let c = Mode { color: true, ..Default::default() };
        assert_eq!(line(&c, false, "FAIL", Some("test"), "Foo-1.0", None), "\x1b[31mFAIL\x1b[m \x1b[36mtest\x1b[m Foo-1.0\n");
        assert_eq!(dist_of("https://cpan.example/authors/id/A/AB/ABC/Foo-Bar-1.0.tar.gz"), "Foo-Bar-1.0");
        assert_eq!(resolver(&Via::MetaDB), "MetaDB");
        assert_eq!(resolver(&Via::Pins("/x/cpanfile.snapshot")), "Snapshot");
        assert_eq!(resolver(&Via::Mirror("https://cpan.example")), "02Packages");
    }

    #[test]
    fn phases() {
        let b = Step::Build { dist: "Foo-1.0".into(), test: true };
        assert_eq!(phase(&b, Some("$ make test\nnot ok 1\n")), "test");
        assert_eq!(phase(&b, Some("$ make\nError 1\n")), "build");
        assert_eq!(phase(&Step::Configure("Foo-1.0".into()), None), "configure");
    }

    #[test]
    fn failures_are_kept_for_the_end() {
        let conf = Step::Configure("Bad-1.0".into());
        let fetch = Step::Fetch("https://x/Ok-1.0.tar.gz".into());
        let st = run(
            Mode { tty: true, ..Default::default() },
            &[
                (1, Event::Resolved { module: "Bad", dist: "Bad-1.0", pathname: None, uri: None }),
                (1, Event::Started(&conf)),
                (1, Event::Ended { step: Some(&conf), result: "N/A" }),
                (1, Event::Failed { step: None, msg: "Configure failed for Bad-1.0.", always: true, log: None }),
                (2, Event::Resolving { module: "No::Such", via: Via::MetaDB }),
                (2, Event::ResolveFailed { module: "No::Such" }),
                (2, Event::Failed { step: None, msg: "Couldn't find module or a distribution No::Such", always: true, log: None }),
                (3, Event::Started(&fetch)),
                (3, Event::Ended { step: Some(&fetch), result: "OK" }),
                (3, Event::Failed { step: None, msg: "Installing the dependencies failed: Bad failed", always: true, log: None }),
                (4, Event::Finished { dist: "Good-1.0", how: Done::Built }),
                (5, Event::Satisfied { module: "Carp", version: "1.52", latest: true, quiet: false }),
                (5, Event::Message { level: Level::Diag { always: true }, text: "Carp is up to date. (1.52)\n" }),
            ],
        );
        // the configure failure, and the dist whose dependency failed
        assert_eq!(st.failed.iter().collect::<Vec<_>>(), ["Bad-1.0", "Ok-1.0"]);
        assert_eq!(st.unresolved.iter().collect::<Vec<_>>(), ["No::Such"]);
        assert!(st.done.contains("Good-1.0"));
        assert!(st.jobs[&1].failed, "its FAIL line is out");
        assert!(!st.jobs[&5].satisfied, "cpanm's message for it was taken as said");
    }
}
