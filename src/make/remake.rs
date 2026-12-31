//! Deciding what to remake and in which order, as GNU make does (its `remake.c`): a
//! target's prerequisites are brought up to date first, in the order written, and its
//! recipe runs when the target isn't there or a prerequisite is newer.

use super::Stop;
use super::expand::{Auto, Vars};
use super::job::{self, Ctx, Job, Line};
use super::read::{Db, Recipe};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// A file's modification time, in nanoseconds; a file that isn't there is older than any
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Mtime {
    Missing,
    At(i128),
    /// with -n, a file whose recipe was printed: newer than any, as if it had been made
    New,
}

#[derive(PartialEq, Clone, Copy)]
enum Stage {
    New,
    Deps,
    Running,
    Done(bool),
}

/// The implicit rule found for a target
#[derive(Clone)]
struct Chosen {
    source: String,
    stem: String,
    /// None: one of GNU make's built-in rules
    recipe: Option<Arc<Recipe>>,
}

struct RuleState {
    stage: Stage,
    this_mtime: Mtime,
    /// each prerequisite's time when this rule first looked at it
    before: Vec<Option<Mtime>>,
    implicit: Option<Chosen>,
    finished: Option<Result<bool, Stop>>,
    /// with -n: the recipe has a line that was only printed
    pretend: bool,
}

struct Node {
    rules: Vec<RuleState>,
    mtime: Option<Mtime>,
    /// with -n: a recipe of its was printed, so what depends on it sees it as just made.
    /// Its other `::` rules still go by the file
    pretend_new: bool,
    /// its prerequisites are being walked: one that leads back here is a cycle
    updating: bool,
    done: Option<bool>,
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Progress {
    Done(bool),
    Pending,
}

/// What the make waits for: a job's end (its target, rule, how it went), or a slot it
/// asked for
enum Event {
    Finished(String, usize, Result<bool, Stop>),
    Slot,
}

/// Where a granted slot is announced; None once the make is gone, and the slot goes back
type SlotLine = Arc<std::sync::Mutex<Option<Sender<Event>>>>;

pub struct Make {
    db: Db,
    vars: Vars,
    ctx: Arc<Ctx>,
    nodes: HashMap<String, Node>,
    dirs: HashMap<PathBuf, Option<HashSet<OsString>>>,
    /// compare times by the second, as a make without sub-second times does (macOS's
    /// GNU make 3.81): for comparing the two (CARAVAN_MAKE_WHOLE_SECONDS)
    whole_seconds: bool,
    /// a recipe failed while the run was being given up
    failed_meanwhile: bool,
    /// a part-made target that couldn't be removed for the system make to make again
    stuck: Option<String>,
    /// only ask whether anything would run (the Makefile's own rule)
    question: bool,
    pub commands_started: usize,
    /// a Makefile was remade: it's to be read again
    running: usize,
    /// a job is running on this make's own slot
    own_slot_busy: bool,
    waiting: VecDeque<(String, usize, Job)>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    slot_line: SlotLine,
    /// a slot is asked for and not yet granted
    asked: bool,
    /// slots granted and not yet used
    granted: usize,
    /// shared slots its running jobs are on
    held: usize,
}

impl Drop for Make {
    /// The slots this make was granted and didn't use go back
    fn drop(&mut self) {
        *self.slot_line.lock().unwrap() = None;
        while let Ok(ev) = self.rx.try_recv() {
            if matches!(ev, Event::Slot) {
                self.granted += 1;
            }
        }
        for _ in 0..self.granted {
            self.ctx.slots.give();
        }
    }
}

impl Make {
    pub fn new(db: Db, vars: Vars, ctx: Arc<Ctx>) -> Make {
        let (tx, rx) = channel();
        let slot_line = Arc::new(std::sync::Mutex::new(Some(tx.clone())));
        let whole_seconds = ctx.env_get("CARAVAN_MAKE_WHOLE_SECONDS").is_some();
        Make { db, vars, ctx, whole_seconds, failed_meanwhile: false, stuck: None, nodes: HashMap::new(), dirs: HashMap::new(), question: false, commands_started: 0, running: 0, own_slot_busy: false, waiting: VecDeque::new(), tx, rx, slot_line, asked: false, granted: 0, held: 0 }
    }

    /// Make the goals (the Makefile's first target when none is named): make's exit status
    pub fn run(&mut self, goals: &[String]) -> Result<i32, Stop> {
        // what would be refused part-way is refused now, while nothing has run
        self.check_ahead(goals)?;
        if self.ctx.probe {
            return Ok(0);
        }
        let r = self.check_makefiles().and_then(|()| self.run_goals(goals));
        // whatever ended it, no job outlives the make: another make may take over
        self.drain();
        if matches!(r, Err(Stop::Refuse(_))) {
            // a recipe that failed meanwhile is how the run ended: the system make might
            // not run it again. So is a target that couldn't be taken back
            if self.failed_meanwhile {
                return Ok(2);
            }
            if let Some(name) = self.stuck.take() {
                return Err(Stop::Fatal(format!("{name} was left part-made, and no other make can take over from here")));
            }
        }
        r
    }

    /// Go through every rule the goals could reach, and expand its recipe as it would be
    /// run: a refusal that would come when the run got there comes here, before any
    /// recipe has changed the tree. What can only be known later (a file a recipe makes)
    /// is still refused then.
    fn check_ahead(&mut self, goals: &[String]) -> Result<(), Stop> {
        let makefiles: HashSet<String> = self.db.makefiles.iter().map(|m| m.trim_start_matches("./").to_string()).collect();
        let mut todo: Vec<String> = makefiles.iter().cloned().collect();
        if goals.is_empty() {
            todo.extend(self.db.default_goal.clone());
        } else {
            todo.extend(goals.iter().cloned());
        }
        let hands_over = self.ctx.hands_over_sub_makes();
        let mut seen: HashSet<String> = HashSet::new();
        // (a file, how many of its prerequisites are still to be looked at): the files
        // being looked at, each a prerequisite of the one before
        let mut path: Vec<(String, usize)> = vec![];
        while let Some(name) = todo.pop() {
            while path.last().is_some_and(|p| p.1 == 0) {
                path.pop();
            }
            if let Some(p) = path.last_mut() {
                p.1 -= 1;
            }
            if path.iter().any(|p| p.0 == name) {
                // make drops the prerequisite, from `$^` too
                return Err(Stop::Refuse(format!("a circular dependency on {name}")));
            }
            if !seen.insert(name.clone()) {
                continue;
            }
            let mut pushed = 0;
            let (phony, rules) = match self.db.files.get(&name) {
                Some(f) if !f.rules.is_empty() => (f.phony, f.rules.clone()),
                Some(f) => (f.phony, vec![Default::default()]),
                None => (false, vec![Default::default()]),
            };
            for rule in rules {
                let implicit = if !phony && rule.recipe.is_none() { self.search_implicit(&name, &rule.prereqs)? } else { None };
                let recipe = rule.recipe.clone().or_else(|| implicit.as_ref().and_then(|c| c.recipe.clone()));
                let mut deps: Vec<String> = implicit.iter().map(|c| c.source.clone()).collect();
                deps.extend(rule.prereqs.iter().cloned());
                todo.extend(deps.iter().cloned());
                pushed += deps.len();
                let Some(recipe) = recipe else {
                    // one of make's built-in rules
                    if let Some(c) = &implicit {
                        return Err(Stop::Refuse(format!("make's built-in rule that makes {name} from {}", c.source)));
                    }
                    continue;
                };
                let newer: Vec<&str> = deps.iter().map(String::as_str).collect();
                let job = match self.job(&name, &deps, &newer, implicit.as_ref(), &recipe) {
                    Ok(job) => job,
                    Err(Stop::Refuse(why)) => return Err(Stop::Refuse(why)),
                    // an error of the Makefile's own is make's to report, if the recipe runs
                    Err(Stop::Fatal(_)) => continue,
                };
                // the Makefile's own rule is past by the time the goals are made
                if !hands_over || makefiles.contains(&name) {
                    continue;
                }
                for line in &job.lines {
                    let cmd = line.text.trim_start_matches(['@', '-', '+', ' ', '\t']);
                    if self.ctx.names_make(cmd) && !self.ctx.sub_make_would_run(cmd) {
                        return Err(Stop::Refuse("a $(MAKE) line that this make can't run in its own process, with -j".into()));
                    }
                }
            }
            path.push((name, pushed));
        }
        // a recipe may make any file: what was looked up is looked up again
        self.dirs.clear();
        Ok(())
    }

    /// make brings the Makefiles themselves up to date first, and starts over when one
    /// changed (MakeMaker's rule runs Makefile.PL again and then fails, for the user to
    /// look): a Makefile that is out of date is the system make's
    fn check_makefiles(&mut self) -> Result<(), Stop> {
        for m in self.db.makefiles.clone() {
            let name = m.trim_start_matches("./").to_string();
            let own_rule = self.db.files.get(&name).is_some_and(|f| f.double_colon && f.rules.iter().all(|r| r.prereqs.is_empty()));
            if own_rule {
                continue;
            }
            if self.db.files.get(&name).is_some_and(|f| f.phony && f.is_target) {
                // GNU make 4.4 leaves it alone, older ones run its recipe
                return Err(Stop::Refuse(format!("{name} is a phony target")));
            }
            self.question = true;
            let r = self.update(&name, None);
            self.question = false;
            if !matches!(r, Ok(Progress::Done(true))) {
                return Err(Stop::Refuse(format!("{name} is out of date")));
            }
        }
        Ok(())
    }

    fn run_goals(&mut self, goals: &[String]) -> Result<i32, Stop> {

        let goals: Vec<String> = if goals.is_empty() {
            vec![self.db.default_goal.clone().ok_or_else(|| Stop::Fatal("No targets".into()))?]
        } else {
            goals.to_vec()
        };
        let mut failed = false;
        for goal in &goals {
            let ok = loop {
                match self.update(goal, None) {
                    Ok(Progress::Done(ok)) => break Ok(ok),
                    Ok(Progress::Pending) if self.idle() => break Ok(false),
                    Ok(Progress::Pending) => self.wait_for_one(),
                    Err(e) => break Err(e),
                }
            };
            match ok {
                Ok(true) => {}
                Ok(false) => {
                    failed = true;
                    break;
                }
                Err(e) => {
                    self.drain();
                    return Err(e);
                }
            }
        }
        if failed {
            if self.running > 0 {
                self.ctx.complain(&format!("{}: *** Waiting for unfinished jobs....\n", self.ctx.prog()));
            }
            self.drain();
            return Ok(2);
        }
        if self.commands_started == 0 && !self.ctx.silent {
            for goal in &goals {
                let f = self.db.files.get(goal);
                let nothing = f.is_none_or(|f| f.phony || f.rules.iter().all(|r| r.recipe.is_none()));
                self.ctx.say(&if nothing { format!("{}: Nothing to be done for '{goal}'.\n", self.ctx.prog()) } else { format!("{}: '{goal}' is up to date.\n", self.ctx.prog()) });
            }
        }
        Ok(0)
    }

    /// Nothing runs and nothing waits to: what's still pending was dropped after a failure
    fn idle(&self) -> bool {
        self.running == 0 && self.waiting.is_empty()
    }

    /// Let the running jobs end; the waiting ones never start. A recipe that failed or gave
    /// up meanwhile has nobody to ask how it ended: its target goes as it would have
    fn drain(&mut self) {
        self.waiting.clear();
        while self.running > 0 {
            self.wait_for_one();
        }
        let left: Vec<(String, usize, bool)> = self.nodes.iter().flat_map(|(name, n)| n.rules.iter().enumerate().filter_map(move |(i, r)| match &r.finished {
            Some(Ok(false) | Err(Stop::Fatal(_))) => Some((name.to_string(), i, false)),
            Some(Err(Stop::Refuse(_))) => Some((name.to_string(), i, true)),
            _ => None,
        })).collect();
        for (name, i, refused) in left {
            self.failed_meanwhile |= !refused;
            if refused {
                self.discard_partial(&name, i, false);
            } else if self.deletes(&name) {
                self.discard_partial(&name, i, true);
            }
            // once: a later drain has nothing left to do for it
            if let Some(r) = self.nodes.get_mut(&name).and_then(|n| n.rules.get_mut(i)) {
                r.finished = None;
            }
        }
    }

    /// Whether make removes this target when its recipe failed: with .DELETE_ON_ERROR, or
    /// when a signal ended the recipe, and never a .PRECIOUS one
    fn deletes(&self, name: &str) -> bool {
!self.ctx.precious.iter().any(|p| p == name) && (self.ctx.delete_on_error || self.ctx.killed.lock().unwrap().contains(name))
    }

    /// Remove a target its recipe changed and didn't finish: as .DELETE_ON_ERROR has it
    /// for a failure, and for a recipe that gave up part-way so that the make taking over
    /// doesn't find the target up to date and skip the rest of the recipe
    fn discard_partial(&mut self, name: &str, i: usize, say: bool) {
        if self.db.files.get(name).is_some_and(|f| f.phony) {
            return;
        }
        let Some(before) = self.nodes.get(name).and_then(|n| n.rules.get(i)).map(|r| r.this_mtime) else { return };
        self.nodes.get_mut(name).unwrap().mtime = None;
        let now = self.mtime(name);
        if now == before || now == Mtime::Missing {
            return;
        }
        match std::fs::remove_file(self.ctx.cwd.join(name)) {
            Ok(()) if say => self.ctx.complain(&format!("{}: *** Deleting file '{name}'\n", self.ctx.prog())),
            Ok(()) => {}
            // a directory, most likely. Left there, the system make would find it made
            Err(_) if !say => self.stuck = Some(name.to_string()),
            Err(_) => {}
        }
    }

    /// Block until a running job ends, and record how. A slot that's granted meanwhile
    /// starts a waiting job.
    fn wait_for_one(&mut self) {
        while self.running > 0 {
            match self.rx.recv() {
                Err(_) => return,
                Ok(Event::Slot) => {
                    self.asked = false;
                    self.granted += 1;
                    self.start_waiting();
                }
                Ok(Event::Finished(name, rule, result)) => {
                    self.running -= 1;
                    // slots aren't tied to jobs, as make's tokens aren't: while a job
                    // is left, it's on the make's own slot, and a shared one goes back
                    // (to whoever asked first, this make included)
                    if self.held > 0 {
                        self.held -= 1;
                        self.ctx.slots.give();
                    } else {
                        self.own_slot_busy = false;
                    }
                    // after a failure no other recipe starts, as make without -k has it
                    if !matches!(result, Ok(true)) {
                        self.waiting.clear();
                    }
                    if let Some(n) = self.nodes.get_mut(&name) {
                        n.rules[rule].finished = Some(result);
                    }
                    self.start_waiting();
                    return;
                }
            }
        }
    }

    /// Start the waiting jobs there are slots for, and give back a granted slot nothing
    /// waits for
    fn start_waiting(&mut self) {
        while let Some((name, rule, job)) = self.waiting.pop_front() {
            if let Some(back) = self.start(name, rule, job) {
                self.waiting.push_front(back);
                break;
            }
        }
        while self.granted > 0 && self.waiting.is_empty() {
            self.granted -= 1;
            self.ctx.slots.give();
        }
    }

    /// Start a job on a thread if a slot is free; the job back when none is, with a slot
    /// asked for
    fn start(&mut self, name: String, rule: usize, job: Job) -> Option<(String, usize, Job)> {
        let own_slot = !self.own_slot_busy;
        if own_slot {
            self.own_slot_busy = true;
        } else if self.granted > 0 {
            self.granted -= 1;
            self.held += 1;
        } else if self.ctx.slots.try_take() {
            self.held += 1;
        } else {
            if !self.asked {
                self.asked = true;
                let (line, slots) = (self.slot_line.clone(), self.ctx.slots.clone());
                self.ctx.slots.wait(Box::new(move || {
                    let told = line.lock().unwrap().as_ref().is_some_and(|tx| tx.send(Event::Slot).is_ok());
                    if !told {
                        slots.give();
                    }
                }));
            }
            return Some((name, rule, job));
        }
        self.running += 1;
        let (ctx, tx) = (self.ctx.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let result = job::run(&ctx, &job);
            // before the make that waits for this is told: it may end, and its host with it
            drop(ctx);
            let _ = tx.send(Event::Finished(name, rule, result));
        });
        None
    }

    fn mtime(&mut self, name: &str) -> Mtime {
        if self.nodes.get(name).is_some_and(|n| n.pretend_new) && !self.db.files.get(name).is_some_and(|f| f.phony) {
            return Mtime::New;
        }
        self.file_mtime(name)
    }

    /// The file's own time
    fn file_mtime(&mut self, name: &str) -> Mtime {
        if self.db.files.get(name).is_some_and(|f| f.phony) {
            return Mtime::Missing;
        }
        if let Some(t) = self.nodes.get(name).and_then(|n| n.mtime) {
            return t;
        }
        let t = match std::fs::metadata(self.ctx.cwd.join(name)).and_then(|m| m.modified()) {
            Ok(t) => {
                let ns = match t.duration_since(std::time::UNIX_EPOCH) {
                    Ok(d) => d.as_nanos() as i128,
                    Err(e) => -(e.duration().as_nanos() as i128),
                };
                Mtime::At(if self.whole_seconds { ns.div_euclid(1_000_000_000) } else { ns })
            }
            Err(_) => Mtime::Missing,
        };
        if let Some(n) = self.nodes.get_mut(name) {
            n.mtime = Some(t);
        }
        t
    }

    fn node(&mut self, name: &str) {
        if !self.nodes.contains_key(name) {
            let n = self.db.files.get(name).map_or(1, |f| f.rules.len().max(1));
            let rules = (0..n).map(|_| RuleState { stage: Stage::New, this_mtime: Mtime::Missing, before: vec![], implicit: None, finished: None, pretend: false }).collect();
            self.nodes.insert(name.to_string(), Node { rules, mtime: None, pretend_new: false, updating: false, done: None });
        }
    }

    /// Bring a file up to date: each of its `::` rules in turn, or its one rule
    fn update(&mut self, name: &str, parent: Option<&str>) -> Result<Progress, Stop> {
        self.node(name);
        if let Some(ok) = self.nodes[name].done {
            return Ok(Progress::Done(ok));
        }
        for i in 0..self.nodes[name].rules.len() {
            match self.update_rule(name, i, parent)? {
                Progress::Pending => return Ok(Progress::Pending),
                Progress::Done(false) => {
                    self.nodes.get_mut(name).unwrap().done = Some(false);
                    return Ok(Progress::Done(false));
                }
                Progress::Done(true) => {}
            }
        }
        self.nodes.get_mut(name).unwrap().done = Some(true);
        Ok(Progress::Done(true))
    }

    fn exists(&mut self, path: &str) -> bool {
        let p = self.ctx.cwd.join(path);
        let (Some(dir), Some(file)) = (p.parent(), p.file_name()) else { return p.exists() };
        let listing = self.dirs.entry(dir.to_path_buf()).or_insert_with(|| std::fs::read_dir(dir).ok().map(|rd| rd.flatten().map(|e| e.file_name()).collect()));
        listing.as_ref().is_some_and(|l| l.contains(file))
    }

    /// The implicit rules that could make `name`, in the order make tries them: (source,
    /// stem, recipe)
    fn candidates(&self, name: &str) -> Vec<Chosen> {
        let base_at = name.rfind('/').map_or(0, |i| i + 1);
        let base = &name[base_at..];
        let mut out = vec![];
        let known_suffix = self.db.suffixes.iter().any(|s| base.len() > s.len() && base.ends_with(s.as_str()));
        for r in &self.db.implicit {
            if r.target.is_empty() {
                // `%: %.c` makes anything, but not a name with a suffix make knows
                if !known_suffix {
                    out.push(Chosen { source: format!("{name}{}", r.source), stem: name.to_string(), recipe: r.recipe.clone() });
                }
            } else if base.len() > r.target.len() && base.ends_with(r.target.as_str()) {
                let stem = &name[..name.len() - r.target.len()];
                out.push(Chosen { source: format!("{stem}{}", r.source), stem: stem.to_string(), recipe: r.recipe.clone() });
            }
        }
        // make's built-in `%.out: %`
        if let Some(stem) = name.strip_suffix(".out").filter(|s| !s.is_empty() && !s.ends_with('/')) {
            out.push(Chosen { source: stem.to_string(), stem: stem.to_string(), recipe: None });
        }
        {
            // the built-in rules that check a file out of RCS or SCCS
            let dir = &name[..base_at];
            for source in [format!("{name},v"), format!("{dir}RCS/{base},v"), format!("{dir}RCS/{base}"), format!("{dir}s.{base}"), format!("{dir}SCCS/s.{base}")] {
                out.push(Chosen { source, stem: name.to_string(), recipe: None });
            }
        }
        out
    }

    /// The implicit rule for a target without a recipe: the first whose source is there or
    /// is named in the Makefile
    fn search_implicit(&mut self, name: &str, explicit: &[String]) -> Result<Option<Chosen>, Stop> {
        let candidates = self.candidates(name);
        for (n, c) in candidates.iter().enumerate() {
            let terminal = c.recipe.is_none() && n + 5 >= candidates.len();
            if self.exists(&c.source) {
                return Ok(Some(c.clone()));
            }
            if !terminal && let Some(f) = self.db.files.get(&c.source) {
                // a file the Makefile names ought to exist. One that is only another
                // target's prerequisite does to GNU make before 4.4; later ones look
                // further first
                if f.is_target || explicit.contains(&c.source) {
                    return Ok(Some(c.clone()));
                }
                return Err(Stop::Refuse(format!("an implicit rule for {name} from {}, which only another target names", c.source)));
            }
        }
        // a chain of two implicit rules, through a file that's made and then removed
        for c in &candidates {
            if c.source == name {
                continue;
            }
            for c2 in self.candidates(&c.source) {
                if self.exists(&c2.source) || self.db.files.contains_key(&c2.source) {
                    if c.recipe.is_none() || c2.recipe.is_none() {
                        // through a built-in rule: only when that file is there to start from
                        if !self.exists(&c2.source) {
                            continue;
                        }
                    }
                    return Err(Stop::Refuse(format!("a chain of implicit rules ({} from {} from {})", name, c.source, c2.source)));
                }
            }
        }
        Ok(None)
    }

    fn update_rule(&mut self, name: &str, i: usize, parent: Option<&str>) -> Result<Progress, Stop> {
        let file = self.db.files.get(name);
        let phony = file.is_some_and(|f| f.phony);
        let is_target = file.is_some_and(|f| f.is_target);
        let double = file.is_some_and(|f| f.double_colon);
        let rule = file.and_then(|f| f.rules.get(i)).cloned().unwrap_or_default();

        if let Stage::Done(ok) = self.nodes[name].rules[i].stage {
            return Ok(Progress::Done(ok));
        }
        if self.nodes[name].rules[i].stage == Stage::New {
            let this_mtime = if double && i > 0 { self.nodes[name].rules[0].this_mtime } else { self.file_mtime(name) };
            let implicit = if !phony && rule.recipe.is_none() { self.search_implicit(name, &rule.prereqs)? } else { None };
            let st = &mut self.nodes.get_mut(name).unwrap().rules[i];
            st.this_mtime = this_mtime;
            st.implicit = implicit;
            st.stage = Stage::Deps;
        }
        let implicit = self.nodes[name].rules[i].implicit.clone();
        let recipe = rule.recipe.clone().or_else(|| implicit.as_ref().and_then(|c| c.recipe.clone()));
        let mut deps: Vec<String> = vec![];
        if let Some(c) = &implicit {
            deps.push(c.source.clone());
        }
        deps.extend(rule.prereqs.iter().cloned());
        let this_mtime = self.nodes[name].rules[i].this_mtime;
        let noexist = this_mtime == Mtime::Missing;

        if self.nodes[name].rules[i].stage == Stage::Deps {
            if self.nodes[name].rules[i].before.is_empty() {
                self.nodes.get_mut(name).unwrap().rules[i].before = vec![None; deps.len()];
            }
            self.nodes.get_mut(name).unwrap().updating = true;
            let mut pending = false;
            let mut failed = false;
            for (n, d) in deps.iter().enumerate() {
                self.node(d);
                if self.nodes[d.as_str()].updating {
                    self.ctx.complain(&format!("{}: Circular {name} <- {d} dependency dropped.\n", self.ctx.prog()));
                    continue;
                }
                if self.nodes[name].rules[i].before[n].is_none() {
                    let t = self.mtime(d);
                    self.nodes.get_mut(name).unwrap().rules[i].before[n] = Some(t);
                }
                let r = self.update(d, Some(name));
                match r {
                    Ok(Progress::Pending) => pending = true,
                    Ok(Progress::Done(true)) => {}
                    Ok(Progress::Done(false)) => {
                        failed = true;
                        break;
                    }
                    Err(e) => {
                        self.nodes.get_mut(name).unwrap().updating = false;
                        return Err(e);
                    }
                }
            }
            self.nodes.get_mut(name).unwrap().updating = false;
            if failed {
                return Ok(self.finish(name, i, false, false));
            }
            if pending {
                return Ok(Progress::Pending);
            }
            // every prerequisite is up to date: does the target need its recipe?
            let mut must_make = noexist;
            let mut deps_changed = false;
            let mut newer: Vec<&str> = vec![];
            for (n, d) in deps.iter().enumerate() {
                if self.nodes[d.as_str()].updating {
                    continue;
                }
                let t = self.mtime(d);
                let before = self.nodes[name].rules[i].before[n];
                let changed = before.is_none_or(|b| b == Mtime::Missing || b != t);
                deps_changed |= changed;
                if t == Mtime::Missing || t > this_mtime {
                    must_make = true;
                }
                if (changed || noexist || t > this_mtime) && !newer.contains(&d.as_str()) {
                    newer.push(d);
                }
            }
            if double && deps.is_empty() {
                must_make = true;
            } else if !noexist && is_target && !deps_changed && recipe.is_none() && implicit.is_none() {
                must_make = false;
            }
            if !must_make {
                return Ok(self.finish(name, i, true, false));
            }
            let Some(recipe) = recipe else {
                if let Some(c) = &implicit {
                    // GNU make would run its built-in rule here
                    return Err(Stop::Refuse(format!("make's built-in rule that makes {name} from {}", c.source)));
                }
                if phony || is_target {
                    return Ok(self.finish(name, i, true, false));
                }
                let needed = parent.map(|p| format!(", needed by '{p}'")).unwrap_or_default();
                self.ctx.complain(&format!("{}: *** No rule to make target '{name}'{needed}.  Stop.\n", self.ctx.prog()));
                return Ok(self.finish(name, i, false, false));
            };
            if recipe.lines.is_empty() {
                // `target: ;`: made, by nothing
                return Ok(self.finish(name, i, true, false));
            }
            if self.question {
                return Err(Stop::Refuse(format!("its recipe at {}:{} would run", recipe.file, recipe.line)));
            }
            let job = self.job(name, &deps, &newer, implicit.as_ref(), &recipe)?;
            self.commands_started += 1;
            let pretend = self.ctx.dry_run && job.lines.iter().any(|l| !l.runs_with_n());
            let state = &mut self.nodes.get_mut(name).unwrap().rules[i];
            state.stage = Stage::Running;
            state.pretend = pretend;
            if self.ctx.jobs <= 1 {
                let result = job::run(&self.ctx, &job);
                self.nodes.get_mut(name).unwrap().rules[i].finished = Some(result);
            } else if let Some(back) = self.start(name.to_string(), i, job) {
                self.waiting.push_back(back);
            }
        }
        // the recipe is running, or has just ended
        match self.nodes.get_mut(name).unwrap().rules[i].finished.take() {
            None => Ok(Progress::Pending),
            Some(Err(e)) => {
                if matches!(e, Stop::Refuse(_)) {
                    self.discard_partial(name, i, false);
                }
                Err(e)
            }
            Some(Ok(ok)) => {
                if !ok && self.deletes(name) {
                    self.discard_partial(name, i, true);
                }
                Ok(self.finish(name, i, ok, true))
            }
        }
    }

    fn finish(&mut self, name: &str, i: usize, ok: bool, ran: bool) -> Progress {
        let phony = self.db.files.get(name).is_some_and(|f| f.phony);
        let node = self.nodes.get_mut(name).unwrap();
        node.rules[i].stage = Stage::Done(ok);
        if ran && !phony {
            // the recipe may have written it: its time is read again when it's asked for.
            // With -n it wasn't written, and counts as just made unless every line was a
            // `$(MAKE)` one, which ran
            node.mtime = None;
            node.pretend_new |= node.rules[i].pretend;
        }
        if ran {
            // a recipe may have made any file, a phony target's too
            self.dirs.clear();
        }
        Progress::Done(ok)
    }

    /// The recipe's lines, expanded for this target
    #[allow(clippy::too_many_arguments)]
    fn job(&self, name: &str, deps: &[String], newer: &[&str], implicit: Option<&Chosen>, recipe: &Arc<Recipe>) -> Result<Job, Stop> {
        let mut all: Vec<&str> = vec![];
        for d in deps {
            if !all.contains(&d.as_str()) {
                all.push(d);
            }
        }
        let stem = match implicit {
            Some(c) => c.stem.clone(),
            // an explicit rule's `$*`: the target without a suffix make knows
            None => self.db.suffixes.iter().find(|s| name.len() > s.len() && name.ends_with(s.as_str())).map(|s| name[..name.len() - s.len()].to_string()).unwrap_or_default(),
        };
        let auto = Auto { target: name.to_string(), first: deps.first().cloned().unwrap_or_default(), all: all.join(" "), plus: deps.join(" "), newer: newer.join(" "), stem };
        let silent = self.db.silent.iter().any(|s| s == name);
        let ignore = self.db.ignore.iter().any(|s| s == name);
        let mut lines = vec![];
        for raw in &recipe.lines {
            // `@`, `-` and `+` written before the line's first word are for every line it
            // expands to (a variable of several lines)
            let prefix = &raw[..raw.len() - raw.trim_start_matches(['@', '-', '+', ' ', '\t']).len()];
            let recurse = prefix.contains('+') || raw.contains("$(MAKE)") || raw.contains("${MAKE}");
            let (silent, ignore) = (silent || prefix.contains('@'), ignore || prefix.contains('-'));
            let text = self.vars.expand(raw, Some(&auto)).map_err(|e| match e {
                Stop::Fatal(m) => Stop::Fatal(format!("{}:{}: *** {m}.  Stop.", recipe.file, recipe.line)),
                Stop::Refuse(m) => Stop::Refuse(format!("{}:{}: {m}", recipe.file, recipe.line)),
            })?;
            if job::several_commands(&text) {
                return Err(Stop::Refuse(format!("{}:{}: a line that expands to several commands", recipe.file, recipe.line)));
            }
            if job::continuation_kept_by_shell(&text) {
                return Err(Stop::Refuse(format!("{}:{}: a backslash-newline inside single quotes, a comment or a here-document", recipe.file, recipe.line)));
            }
            lines.push(Line { text, silent, noerror: ignore, recurse });
        }
        Ok(Job { target: name.to_string(), lines, file: recipe.file.clone(), line: recipe.line })
    }
}
