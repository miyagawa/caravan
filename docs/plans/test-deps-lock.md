# Plan: pin dependencies' test requirements (`lock-test-deps`), and stop testing at install (PER-250)

Status: accepted, with the open questions answered in section 5. Written against master at 54949e2. Line numbers refer to that commit.

## Decision

The user's decisions:

1. **One project setting, plus an env var:** `[install] lock-test-deps = true` in caravan.toml, or `CARAVAN_LOCK_TEST_DEPS`. It works together with `caravan test-deps`. With the setting on, every non-frozen `caravan install` and `caravan update` (and `add`, `remove`, `audit --fix`, and `run`'s install) resolves each dependency's test requirements as ordinary graph edges and pins them. `update` updates them like any other pin. `App::keep_test_pins` goes. The extra cost on a cold install is accepted.
2. **`caravan exec` doesn't see dependencies' build-only or test-only modules.** The cpanfile's own test and develop requirements stay on `@INC` as they are today.
3. **Turning the setting off:** the next non-frozen install or update drops the test-only entries, legacy ones from today's `caravan test-deps` included. `--frozen` leaves the snapshot as it is.
4. **Projects no longer test dependencies at install:** caravan.toml `test` and `CARAVAN_TEST` go. `-t`/`--test`/`--no-test` go from `install`, `add`, `remove`, `update`, `run` and `audit --fix`, and so does `install -f`/`--force`, which only meant "install despite failing tests". `add --test`, which names the cpanfile's test section, stays. The reason: install-time tests only ran for dists built in that run, never for reused builds. Testing a project's dependencies is `caravan test-deps`' job.
5. **`caravan lib install -t`/`-f` stay.** So do the test flags of the `caravan cpanm` and `caravan cpm` aliases, where they map to `lib install`.
6. **Running tests and pinning test deps are separate.** With the setting off, `caravan test-deps` resolves the missing test requirements for that run only, against the project's versions, fails on a conflict, and doesn't write `cpanfile.snapshot`. With the setting on, it uses the locked graph. `caravan test-deps --frozen` is for CI: it fails when a pin it needs is missing.
7. **`local/` stays runtime-only** (`caravan install --local`, `carmel rollout`). PER-252 isn't part of this plan.
8. **The setting counts in the installed-state freshness check.**
9. **Features:** test deps are pinned for every feature, and only the selected features' are used.

## 1. Current behaviour

### Install-time tests in a project

- `Ctx::tests_on` (`src/context.rs:271-279`) picks `--test`/`--no-test`, else `CARAVAN_TEST`, else caravan.toml `install.test` (`src/caravan_toml.rs:78`, `:164`, `:518`), else off. `App::engine_options` passes it on as `notest: !self.ctx.tests_on()` (`src/project.rs:1283`).
- Where the flags come in: `ProjectInstallArgs` `-t`/`--test`, `--no-test`, `-f`/`--force` (`src/main.rs:296-309`). The `-f`-without-tests error is at `src/main.rs:1116-1119`. `take_test` serves `add`, `remove` and `update` (`src/main.rs:976-997`, `with_test` at `:1001`). `audit --fix --test/--no-test` is in clap (`src/main.rs:160-165`, `:1477-1478`). `caravan run --test/--no-test` covers projects and scripts (`src/script.rs:23-25`, `:45-46`, `:282`, `:399`; `src/main.rs:790`, `:820`).
- `ProjectOpts.test`, `force` and `force_flag` (`src/project.rs:107-113`) end up in `failed_how`'s "(-f installs it anyway)" (`src/project.rs:1441-1447`). The CARAVAN_TRACE line is printed at `src/project/main_cli.rs:16-19`. Refusing `force` in caravan.toml points at `-f` (`src/caravan_toml.rs:205`).
- With tests on, the engine builds test requirements before each dist it tests: `want_phases` adds `"test"` when `!notest` (`src/engine.rs:2917-2919`). Reused builds aren't tested, which is why the user dropped the feature.

### What the walk and the snapshot see

- `Artifact::phased_requirements` returns configure, build and runtime requirements only (`src/store.rs:287-325`). The project walk follows exactly those (`src/resolve.rs:836-848`). The cpanfile's requirements are the roots, with `phases: 0` (`src/resolve.rs:747`).
- `stage_snapshot` writes one entry per graph node, with `a.requirements()`: configure + build + runtime, flat (`src/project.rs:2549-2577`; the emitter is at `src/snapshot.rs:124-147`). Carton (`Carton::Snapshot::find_installs`) and Carmel (`Carmel::Artifact::requirements`) use the same three phases. The `requirements` field is configure+build+runtime by convention in all three tools.
- So with tests on, the engine builds test requirements, but the walk never reaches them and the snapshot doesn't pin them. A cold `caravan install -t` builds Test::Time and doesn't pin it. A warm one reuses the builds, runs no tests, and builds nothing. Neither writes the pin. Only `keep_test_pins` keeps old pins.
- `keep_test_pins` (`src/project.rs:2647-2672`) keeps old snapshot entries that the built dists' MYMETA test requirements reach, through `keep_reached` (`src/project.rs:85-103`), except on a full `caravan update` (`full_update`, `src/project.rs:540-542`, `:1934`).
- `keep_other_platform_pins` (`src/project.rs:2673-2715`) merges the old snapshot's recorded requirements into the dists that both snapshots pin at the same release. It keeps the old entries that those edges reach, plus the ones the cpanfile requires on other OSes (`other_os_requirements`, `:2719-2732`, which includes the cpanfile's test and develop phases).
- **Checked: can `keep_other_platform_pins` keep test-only pins once the setting is off?** It can't, as long as recorded requirements stay configure+build+runtime. It only follows recorded edges, and no recorded edge leads to a test-only dist: a dist reached by one isn't test-only. An entry reached only through a test-only dist goes with it. `keep_core_pins` (`:2596-2615`) is the same: it follows the recorded edges of dists left to core. Commit 4 adds a test for this.
- **The real gap is the other direction, with the setting on.** A dist's test prereqs can depend on the OS (`dynamic_config`). Recorded edges carry no test edges, so a macOS install can't reach a Linux-only test pin, and nothing would keep it.

### `caravan test-deps` today

`src/project/test_deps.rs:30-71`:

- It collects the selected dists' MYMETA test requirements and resolves them with `resolve_and_build(test_reqs, snapshot, true)`. That run has no "latest" floor and no constraint that holds it to the project's versions, so a test requirement can pull in a second release of a module the project already pins. Both releases then go on `@INC`, and the first one wins.
- It writes the union to `cpanfile.snapshot`, which is why it takes the snapshot writers' lock (`src/project/main_cli.rs:83-85`).
- It runs the suites of every node in `graph()`, all features included (`main = self.resolved()`), with `@INC` set to all of those nodes plus the test extras.

### `exec` and `local/`

- `env.json`'s `inc` is `runtime_set`: the runtime closure of the selected features' cpanfile requirements, all three phases (`src/project.rs:1113-1120`). The closure follows only edges with the `RUNTIME` bit (`GraphRec::runtime_closure`, `src/resolve.rs:429-440`). Build-only dependencies are already left off `@INC`. A `TEST`-only edge would be left off the same way.
- `caravan exec` puts `local/lib/perl5` first (`src/project/exec.rs:104-109`). `deploy_set` (`src/project.rs:1125-1132`) follows the same runtime-only closure.

### Freshness

`project_state::check` (`src/project_state.rs:180-215`) compares the cpanfile, the snapshot, the inherited features, the inherited pure-Perl choice, the perl, and whether each build is still there. Nothing about tests.

### Aliases

- `cpanm --installdeps .` becomes `caravan install --test`, or `--no-test` with `-n`, plus `-f` (`src/alias.rs:352`, `:365-367`). `cpanm Foo` becomes `lib install --test` (`:361-363`): unchanged.
- `cpm install` with no modules becomes `caravan install --local` plus `--test`/`--no-test` as given (`src/alias.rs:433-434`). `cpm install Foo --test` becomes `lib install --test` (`:443-445`): unchanged.
- `carton install [--deployment]` becomes `caravan install --local [--frozen]` (`src/alias.rs:506-516`). It passes no test flags.
- `carmel install` and `carmel rollout` become `caravan install` and `caravan install --frozen --local --with-test --with-develop` (`src/alias.rs:561-562`). No test flags. `--with-test` is the cpanfile's test requirements in `local/`, not dependency tests.

## 2. Design

### 2.1 The setting

- `[install] lock-test-deps = true` in caravan.toml, and `CARAVAN_LOCK_TEST_DEPS` (`1`/`0`, read like the other switches: `0` turns off a `true` in caravan.toml). There's no command-line flag: the user wants the setting only.
- `Ctx::lock_test_deps()` resolves it with `caravan_toml::pick("install.lock-test-deps", …)`, and CARAVAN_TRACE prints it where it prints `install.test` today. It's on only for a main CLI project. `Ctx::env_at` environments are always off: scripts, and the `caravan run --with` layer, which copies the project's `toml` (`src/script.rs:396-397`).
- env.json records `lock_test_deps: bool`. `project_state::check` adds `Stale::LockTestDeps(now)`, with reasons "lock-test-deps is on, and the last install didn't pin test requirements" and "lock-test-deps is off since the last install". An env.json without the field counts as off, so no `ENV_VERSION` bump is needed.

### 2.2 Test edges in the walk

- Add `Artifact::test_requirements()`: the build's MYMETA `test` `requires`, with perl's own version requirement left out. Builds are made with `notest`, so their MYMETA still lists test prereqs: configure writes them whether tests run or not.
- `Resolver` gets `test_edges: bool`, set to `ctx.lock_test_deps() && !frozen`.
- **Two stages in one pass.** Stage 1 is today's walk, unchanged: same order, same `Using` lines, same `tree` depths. When the queue empties, stage 2 queues the test requirements of every node stage 1 visited. Each is an `Item` with `phases: TEST`, the node as `parent`, and a new `via_test: true`. Those items, and everything walked from them, are configure/build/runtime edges marked `via_test`. Stage 2 doesn't queue the test requirements of the nodes it reaches. So we pin what's needed to run the project's dependencies' suites, not their test requirements' own suites. This bounds the cost and rules out test-on-test chains.
- Test requirements are merged into `work.wanted` like any other (`Worklist::ask`). One version per module: a dependency's `test requires Foo 1.5` raises a runtime `Foo 1.0` to 1.5. The tightening goes through the existing stale-and-carry rounds (`Resolver::resolve`, `src/resolve.rs:629-710`). A test requirement that conflicts with a runtime one fails the install, with the conflict message, which already names each requirer's phase (`src/resolve.rs:74-78`).
- **Test-only, with no marker:** `GraphRec::dependency_closure()` is the set of nodes reached from the roots through edges with a configure, build or runtime bit, never through a dependency's `TEST` edge. `test_only = all nodes − dependency_closure`. This is derived from this run's walk, which reads MYMETA from builds that exist by the time the snapshot is written. A cold install builds before it writes, so the rule holds there too. The rule decides what the snapshot writes; nothing here reads it back from the snapshot.
- **Cycles: A -(test)-> B -(runtime)-> A.** In the walk, B is reached in stage 2. Its runtime edge to A finds A already `seen` and records an edge to A's node. Nothing loops. In the engine, B is just another target in a later round of `resolve_and_build`: its MYMETA is read only after A is built, and projects build with `notest`, so A's build never waits on B. B's runtime need for A finds A built or in progress, and the engine's wait-cycle check (`src/engine.rs:1038-1041`, `:1123-1126`) stays as it is. `runtime_order` and `walk_order` follow runtime edges only (`src/resolve.rs:448-478`), so B never comes before A in `local/` or on `@INC`. Neither is copied there anyway.
- **Cold and warm give the same snapshot.** Two paths made them differ: the engine building test requirements (gone with commit 1) and `keep_test_pins` (gone with commit 3). On a cold run, test edges are found one `resolve_and_build` round after the build that declares them. A release the engine built early that a later test requirement rules out (`Foo < 2` after it built Foo-2.0) goes through the same stale/missing loop as a runtime tightening today. The cold run may build an extra artifact, but it writes the same pins.

### 2.3 What each command does with the setting on

| Command | Test edges | Snapshot |
|---|---|---|
| `install`, `add`, `remove`, `update [MOD]`, `audit --fix`, `run`'s install (not frozen) | walked, missing ones built | written with the test-only dists as ordinary entries; their own `requirements` are their configure/build/runtime ones, and no entry records a test edge |
| the same with `--frozen` | not walked: nothing would be written, and `exec` doesn't need them | unchanged |
| `test-deps` | walked over the locked graph (2.5) | written only to add a missing pin, as `install` would, unless `--frozen` |
| `list`, `tree`, `show`, `look`, `package` | not walked: they show the dependency graph, as today | `package` takes every snapshot entry, test pins included, as it does now |

- `caravan update Foo` reaches Foo's test-only dependencies through Foo's test edges, so it updates them as it updates Foo's runtime ones. A full `caravan update` updates them all.
- The perl-ceiling check on the written snapshot, `check_one_release_each`, the `.sha256` and the cooldown all cover test-only entries like any other entry. A test-only dist that fails to build, or needs a newer perl, fails the install, and the error says which dependency's tests need it.
- `exec`, `env.json` and `local/`: `runtime_set` and `deploy_set` stay as they are. Test edges carry only `TEST`, so `runtime_closure` leaves test-only dists out. The one visible change: when a test requirement raises a module that's also a runtime dependency, the raised release is the one on `@INC`.

### 2.4 Pruning and other OSes' pins

- **Setting off:** `keep_test_pins` is deleted, and the walk has no test edges, so test-only entries aren't written, legacy ones included. As 1 shows, `keep_other_platform_pins` and `keep_core_pins` don't bring them back, because recorded requirements never include test edges. The written `requirements` stay configure+build+runtime, so that holds.
- **Setting on, other OSes' test pins:** add `keep_test_orphans(old, snap)`, run after the other keeps.
  - An *orphan* is an entry of the old snapshot that nothing reaches. Starting from the cpanfile's requirements on every OS (all phases and features, the same evaluation `other_os_requirements` uses), follow the old snapshot's recorded requirements, finding each module's entry with `find_module`. With no test edges recorded, orphans are exactly the test pins: this OS's, other OSes', or ones nothing needs any more. Only the old snapshot and the cpanfile are needed to compute them, no build. They're computed only when unreached old entries exist, as with `other_os_requirements` today.
  - Keep an orphan that this run didn't pin by name, unless the new snapshot already provides one of its modules (it was replaced), plus what it requires (`keep_reached`).
  - Not kept on a full `caravan update` (open question 1).
- Recording test edges in the flat `requirements` would make other OSes' pins last without the orphan rule. It's rejected: it changes what Carton's `tree`/`check` and Carmel treat as a dependency, and it would make `keep_other_platform_pins` keep test pins after the setting is turned off.

### 2.5 `caravan test-deps`

- **Which suites:** the dists in the dependency closure of the **selected** features' cpanfile requirements, all phases, filtered by the module names given. The other features' dists stay pinned but aren't tested (decision 9).
- **Setting off:**
  - It collects those dists' MYMETA test requirements and resolves them with `resolve_and_build(…, test_deps = true)`, with `constraints` set from the project's snapshot through `Locked::new(snapshot, "the project's cpanfile.snapshot", …).constraints()`, the same mechanism `caravan run --with` uses (`src/context.rs:121-165`).
  - A test requirement that needs another release of a module the project pins fails, saying so and naming `caravan update MOD`.
  - Old test pins still in the snapshot are preferred, through the picker, but nothing is written.
  - It prints `Test requirements resolved for this run only; lock-test-deps = true in caravan.toml pins them`, once, unless `-q`.
  - `--frozen` is an error: `caravan test-deps --frozen needs lock-test-deps = true in caravan.toml: test requirements aren't pinned otherwise`.
- **Setting on:**
  - When the install is stale (`project_state::check`, which includes the setting), it installs first, as `caravan run` does: not frozen, or frozen with `--frozen`. Then it walks the snapshot with `test_edges` on, as `graph()` does with the flag.
  - When a pin is missing (the snapshot was written on another OS, or by Carton or Carmel), a plain run resolves it, builds it, and writes it, as `install` would. `--frozen` fails with `Foo (required by Bar's tests) isn't in cpanfile.snapshot, so caravan test-deps --frozen can't run its suite`, plus the existing dynamic_config hint ("run `caravan install` once on this OS and commit what it adds").
  - Missing builds of pinned releases are built under either mode.
- **`@INC` for the suites:** the dependency closure plus the test-only nodes reached from it, in walk order, as today's union.
- **Lock:** it keeps taking the project lock and the snapshot writers' lock (`main_cli.rs:85`). With the setting on it can write; with it off, holding the lock keeps it from reading a snapshot that's half-written.

### 2.6 Removing install-time tests

- Remove `Ctx::tests_on` and `tests_on: OnceLock`, `Config.test`, the `("test", "CARAVAN_TEST")` row and its parser arm, `ProjectOpts.test`, `force` and `force_flag`, `take_test`/`with_test`, `ScriptArgs.test`, audit's `test`/`no_test`, and `help::TestOpts` with the `no_test` field of add's help. Projects always build with `notest: true`, so the "(-f installs it anyway)" branch in `failed_how` goes too.
- The removed options are refused with a message, exit 2, the way the hidden "Not taken" args do it (`src/main.rs:280-292`):
  - `caravan install -t`: `caravan install doesn't run dependencies' tests: caravan test-deps runs their suites (caravan lib install -t tests outside a project)`.
  - `caravan install -f`: `-f only meant installing despite failed tests, which caravan install doesn't run`.
  - `caravan update --test`, `remove --test`, `run --test`, `audit --fix --test`, and their `--no-test`: the same message as `-t`.
- caravan.toml `install.test` gets a `not_taken` message: `install.test is gone: caravan install doesn't test dependencies; caravan test-deps does, and lock-test-deps = true pins what their tests need`. The `force` message loses "(use -f on the command line)".
- `CARAVAN_TEST` set in a main CLI project command gets one warning per run: `CARAVAN_TEST is ignored: caravan install doesn't run dependencies' tests; run caravan test-deps`. Without it, a CI job that sets it would quietly stop testing.
- `reference.rs` loses the `CARAVAN_TEST` row and gets a `CARAVAN_LOCK_TEST_DEPS` row. Open question 4 covers `install.test-timeout`.
- `caravan lib install`'s `-t`, `-f` and `CARAVAN_TEST_TIMEOUT` are unchanged (`src/lib_install.rs`).

### 2.7 Aliases

- `cpanm --installdeps .` becomes `caravan install [--local]`. `-n` and `-f` are taken and do nothing: tests are cpanm's default, so refusing them would break the common form. `cpanm Foo` still becomes `lib install -t Foo`.
- `cpm install` with no modules becomes `caravan install --local`. Its `--test` is refused (`caravan cpm: --test with a cpanfile isn't supported. Run caravan test-deps after caravan install`), because the user asked for tests explicitly. `--no-test` is taken and does nothing. `cpm install Foo --test` is unchanged.
- `carton install`, `carton install --deployment`, `carmel install` and `carmel rollout`: no change, since they pass no test flags. With `lock-test-deps` on, `carmel install` (→ `caravan install`) pins test deps. `carton install --deployment` and `carmel rollout` are `--frozen`, so they skip test edges. `--with-test` still only copies the cpanfile's test requirements.
- Update the alias help (`src/help.rs:654-723`) and the README tables.

### 2.8 What doesn't change

- The snapshot format, and every entry's `requirements` (configure+build+runtime).
- The "Perl reimplemented in Rust" table: MYMETA test prereqs are read with `meta.rs`, which is already listed, and nothing new is ported.
- No new project file: test-only status is derived in memory, from each run's walk.

## 3. Commits

Each commit runs its adjacent tests (the .t files it touches, or that exercise the changed code), `cargo clippy -- -D warnings`, and the unit tests of the modules it changes. The full five suites and the Windows cross-check run once, at the branch head.

| # | Commit | Size (src) | Adjacent tests |
|---|---|---|---|
| 1 | **Projects stop running dependency tests.** 2.6: remove `tests_on`, caravan.toml `test`, `CARAVAN_TEST`, the project `-t`/`--test`/`--no-test`/`-f` flags (install, add, remove, update, run, audit --fix) and script `--test`; add the refusal messages and the `CARAVAN_TEST` warning; projects build with `notest`; update the help text and `reference.rs` | −250 / +70 | `caravan_toml.t` (drop the "tests: caravan.toml, --test, --no-test" subtest, l.128-150; update the `[install] takes …` key list, l.105, and the `force` message, l.107; add `install.test is gone`); `build_failure.t` (drop the `install -t`, `add` with `test = true`, and `install -t -f` blocks, l.60-90; first check that `lib install -t`'s "Retry with -f" message is covered, else move that assertion to `cpm_output.t`); `option_errors.t` (the `--tset` guess for `remove`/`update` no longer suggests `--test`; add cases for each refused flag); `carton_issues.t` l.51 (help wording); unit tests in `main.rs` (`take_test`, l.1969-1976), `script.rs` (l.670-673), `reference.rs`, `caravan_toml.rs` |
| 2 | **Aliases drop the test flags they passed to `caravan install`.** 2.7 | −15 / +15 | `alias.rs` unit tests: none cover `--installdeps` or the module-less `cpm install`, since they need a cpanfile on disk; add a cpm `--test` refusal case near l.640-655. `alias_cpanm.t` (the `CARAVAN_TEST` subtest near l.130 becomes "`--installdeps .` runs no tests, with or without `-n`"); `alias_cpm.t` (l.3, l.98-104: `--no-test` is accepted; `--test` without modules is refused) |
| 3 | **`caravan test-deps` resolves test requirements for the run only.** 2.5 with the setting off: no snapshot write, constraints from the snapshot, the message, `--frozen` refused, suites of the selected features only. Delete `keep_test_pins`; `full_update` stays if commit 5 needs it, else goes too | −60 / +50 | `test_deps_snapshot.t` becomes `test_deps_unlocked.t`: `test-deps` builds Test::Time and leaves the snapshot byte-identical; a legacy Test-Time pin written by hand is dropped by the next `caravan install`; a test requirement that conflicts with a pin fails, naming it; `--frozen` is refused. Also `test_deps_run.t` (output), `test_deps_isolated.t`, `indexes.t` l.900, `project_lock_writers.t` (comment l.2) |
| 4 | **Test edges in the walk, and `lock-test-deps`.** 2.1-2.4 except orphans: `Artifact::test_requirements`, `Resolver::test_edges` with the stage-2 walk, `GraphRec::dependency_closure`, the setting and env var, CARAVAN_TRACE, env.json and `Stale::LockTestDeps`, `--frozen` skipping test edges | +180 | `resolve.rs` unit tests: the stage-2 order leaves stage 1's as it was; the A -(test)-> B -(runtime)-> A cycle ends and classifies B as test-only; `runtime_closure` leaves out `TEST`-only edges; a test requirement that tightens a runtime pick is carried into the next round. New `lock_test_deps.t`, on a `file://` test mirror: install pins Test-Time (Cookie::Baker); `caravan exec` can't load Test::Time; `install --local` leaves it out of `local/`; `--frozen` leaves the snapshot alone; turning the setting off drops it, and the hand-made legacy entry too; `CARAVAN_LOCK_TEST_DEPS=0` overrides caravan.toml; `caravan run` reinstalls after the setting changes (the Stale reason); a cold install (`clean => 1`, empty home) and a warm one write byte-identical snapshots; a feature's dist has its test deps pinned while the feature isn't selected. New tiny dists for the cycle (A test-requires B, B requires A), built as `build_failure.t` builds its dists. `caravan_toml.t`: parse, a bad value, the env var |
| 5 | **Other OSes' test pins.** `keep_test_orphans` (2.4), and the full-update rule (open question 1) | +60 | `platform_pins.t`-style hand-made snapshots in `lock_test_deps.t`, or a new `test_pins_platform.t`: an orphan entry (unreached, as another OS's test pin would be) survives `caravan install` with the setting on and goes with it off; a hand-made other-platform *runtime* pin (a recorded edge) survives both ways; an orphan whose module the new snapshot provides is dropped; a full `caravan update` drops orphans or keeps them, per the answer. `platform_pins.t` and `os_branch_pins.t` unchanged and passing |
| 6 | **`caravan test-deps` with the setting on.** 2.5: install first when stale, the locked walk, write a missing pin, `--frozen` failing on a missing pin | +60 | New `test_deps_locked.t`: after `install`, `test-deps` writes nothing and runs Cookie-Baker's suite with Test::Time on `@INC`; with the Test-Time entry removed by hand, `test-deps --frozen` fails naming Test::Time and Cookie-Baker, and a plain `test-deps` pins it again; only selected features' suites run; `help.t` (`--frozen` in `test-deps -h`) |
| 7 | **Docs.** README (l.197, 233-234, 243, 250, 271, 283, 318-329, 497, 551, 603-624 alias tables), DESIGN.md (the l.29 rule becomes "Project installs don't run dependency tests; `caravan test-deps` does, and `lock-test-deps` pins their requirements"; l.287, l.401-402 cross-OS and ceiling paragraphs, l.534 `test-deps`, l.588 settings table: `test` out, `lock-test-deps` in), RESOLVER.md (l.62-73: `keep_test_pins` → test edges, orphans), help.rs long texts (l.790-791, 830, 848-849, 908-916), `man caravan-toml` / `caravan-env` (generated from `reference.rs`), the site (target/site), the Linear ticket | docs only | `help.t`, `cargo test` (help rendering) |

Commits 1 and 2 can land on their own: they only remove things. Commit 3 gets rid of the last writer of test pins before commit 4 adds the new one, so the snapshot never has two kinds. Commits 4 to 6 are the feature.

## 4. Risks

- **Cold-install cost with the setting on.** Every dependency's test requirements and their runtime closures get built: Test2, Test::Deep, Test::Fatal and the like, once per perl and then shared. This was accepted. Measure it with `bench/quick` on a Plack- or Mojolicious-sized cpanfile, before and after, and put the number in the README's setting text.
- **A test dependency can now break an install:** a build failure, a perl that's too old, or a conflict with a runtime requirement. Each error should say which dependency's tests need it and that `lock-test-deps` is what pulls it in. A test requirement that raises a module that's also a runtime dependency changes the release `exec` loads. That's correct (one version per module), but users will see it when they first turn the setting on.
- **More resolver rounds.** Test requirements tighten runtime picks more often, so passes are carried more. The limit of 16 rounds (`src/resolve.rs:687`) could be hit on a large graph. Watch the bench and `CARAVAN_TRACE` "queued again" lines.
- **Orphans are a heuristic.** Without a marker, another OS's test pin and one nothing needs any more look the same. Stale test pins can pile up until a full update or until the setting is turned off (open question 1). A hand-edited snapshot can also make a runtime pin look like an orphan.
- **Mixing the env var and caravan.toml.** One developer with `CARAVAN_LOCK_TEST_DEPS=1` and a teammate without it would add and drop pins on alternate installs. The docs should say to put it in caravan.toml, and keep the env var for CI.
- **Other tools drop test pins.** Carton rebuilds the snapshot from `local/` (`find_installs`), and Carmel from its artifacts' configure/build/runtime closure, so both drop test-only entries when they rewrite it. Caravan's next non-frozen install puts them back. Carton's and Carmel's readers ignore unreached entries.
- **Removing flags breaks scripts.** Anyone running `caravan install -t`, `CARAVAN_TEST=1` or caravan.toml `test = true` gets an error or a warning, not silence. The cpanm alias's `--installdeps .` stops testing quietly. The README's migration table says so.
- **`--frozen` skips test edges.** `caravan install --frozen` in CI doesn't notice test pins that weren't committed. `caravan test-deps --frozen` does, which is why it exists.

## 5. Open questions, answered

1. **A full `caravan update` and other OSes' test pins.** A full update drops the orphans: the test-only pins that only another OS needs go with the stale ones. That OS adds them back on its next non-frozen install. Until then `caravan test-deps --frozen` fails there, and its error says what to do.
2. **`caravan install --frozen` with the setting on.** It skips test edges and doesn't build the test-only modules, so deploys and CI install steps stay fast. `caravan test-deps --frozen` builds them.
3. **`caravan test-deps` with the setting on, when the project is out of date or a pin is missing.** It installs first and pins what's missing, as `caravan run` does. `--frozen` is the strict form: it fails instead.
4. **caravan.toml `install.test-timeout`.** It becomes the per-suite default of `caravan test-deps`; `--timeout` overrides it. `CARAVAN_TEST_TIMEOUT` stays for `caravan lib install -t`.
