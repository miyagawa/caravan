# One resolver (PER-35): plan

**Where it stands (PER-133):** every step is done. A project install is one run of
`resolve::Resolver` with one engine, and both ask one `Picker`, as the front end does for
what's latest (see step 4's notes). The Picker also holds the one list core is counted
by, and an engine that builds into the artifact repository no longer looks in its staging
lib for what's there already (step 5). Two things were decided against, with the reasons
in step 5: other-platform pins as graph nodes, and answering "is it installed" without
the disk for the lib a run installs into and for perl's own lib. What follows describes
where the plan started, then the steps with what each left.

Caravan had two resolvers that decide versions, and a loop between them:

- **The engine** (`src/engine.rs`) resolves while it schedules. `install_dep` dedupes by module
  name (`State.modules`) and by dist (`State.dists`). In artifact-repository mode it merges
  requirements globally (`State.wanted`) and remembers each module's pick (`State.chosen`); a
  requirement that rules out a pick sends the module round again (PER-117). Lookups go through
  `Engine::lookups()`, a `Vec<Lookup>` (pins, preferred mirror, MetaDB, MetaCPAN, 02packages,
  `Fixed`). "Already satisfied" is answered separately, by `check_module` /
  `unsatisfied_deps` scanning the staging @INC with three ways of counting core
  (`target_core`, `core_floor`, `self_contained`).
- **Carmel's `Resolver`** (`src/carmel.rs`) walks the cpanfile over the snapshot and the
  artifact repository (`Resolver::recurse`, now `Resolver::walk`), with its own notion of core (`should_handle`),
  pins (`Pin`, `pin_for`), build keys, the "latest" floor (Carmel #65), the cooldown and
  `--frozen`. It records `GraphRec` edges, which tree, info, list and the rest read. The walk
  is greedy, so `Resolver::resolve` runs it to a fixpoint: when a dist reached later rules out
  a module already picked (the snapshot's Try-Tiny-0.06 for Module::Implementation, then
  Test::Fatal's `>= 0.07`), it walks again with that module's merged requirement in from the
  start, as Carmel's root requirements carry over between passes (only for the packages the
  walk took from that pick, not a stale copy bundled in a dist picked for something else); a pick that still fails (a
  cpanfile pin) is an error with the requirers. `stage_snapshot` refuses two releases of a dist
  or a release that fails another's requirement (`check_one_release_each`, PER-199). CPAN's
  latest is no floor on a module the cpanfile pins with `dist`, `url` or `git`, nor when a
  requirement rules out the latest release through another of its packages (`URI != 5.40`
  for URI::Escape, which then takes the newest build of URI that fits, as URI does). The
  worklist (step 4) re-queues such a module instead.
- **`App::resolve_and_build`** runs the resolver; if something is missing it hands the whole
  project to the engine (`build`, targets encoded as `Module~req` strings), then runs the
  resolver again restricted to the engine's picks (`allowed`), with a fallback pass (`chosen`)
  when the two disagree (core, cooldown). `prev` stops the loop when a round changes nothing.

The bugs of the last months (PER-52, PER-91/116/119, PER-117, PER-122, the PER-47 core floor)
were all places where the two disagreed. The target is one resolver that both front ends
ask, with the engine only building what it is told.

## Target

```
src/resolve/
  source.rs    an ordered Vec<Source>: candidates for (module, requirement)
                 Pins(snapshot)          strict under --frozen
                 Cpanfile(dist/url/git)  a pin for the module and the dist's other packages
                 Artifacts(repository)   built, with the build key (PER-73)
                 Core(CoreList)          one rule: this perl's, the target's, or the
                                          requires-'perl' floor (PER-47)
                 Installed(@INC)         cpanm: local::lib / site
                 Index(mirror 02packages), MetaDB, MetaCPAN (ranges, history, dev releases)
                 (today's engine::Lookup becomes the tail of this list)
  edge.rs      Edge { from: Node | Cpanfile, module, req, phase, relationship, to: Provider }
                 Provider = Artifact(path) | Dist(pathname, to build) | Core | Installed
  policy.rs    merge: Global (Carmel, cpm, main CLI) | PerDist (cpanm)
               mode: Install | Update(modules) | Frozen; prefer latest (#65); cooldown;
               perl ceiling (requires 'perl'); dev modules
  worklist.rs  per module: the merged requirement, its constraints, its pick, who asked;
               a queue of modules to (re)pick. A new requirement that rules out a pick
               re-queues the module (PER-117 today). Not SAT: no search over alternatives,
               a conflict is an error with provenance
  graph.rs     ResolvedGraph (today's GraphRec) and its projections:
                 snapshot        stage_snapshot, keep_other_platform_pins, keep_test_orphans
                 configure/build env of a dist (its configure/build edges' closure)
                 install closure (cpm --final-install, caravan install -L, carton local/)
                 exec / rollout closure (env.json, MySetup)
                 test-deps: dependency closure + what its tests need (PER-250)
```

The engine keeps scheduling, fetching and building. It asks the worklist for a pick
(`pick(module, req, requirer, phase)`) instead of `resolve_name` + `State.wanted`, and reports
the edges it learns from MYMETA after configure (`dynamic_config`), which go back into the
same worklist. That is why the resolver has to be incremental: part of the graph is only known
once a dist is configured.

On CPAN, upper bounds and exact versions come almost only from cpanfiles and snapshot pins, so
backtracking would fix little. The one known case is a release that needs a newer perl than
the cpanfile's `requires 'perl'`, and a constraint handles it (step 1).

## Steps

Each step keeps the four suites green on its own.

0. **Done.** `Vec<Lookup>` in the engine; the global merge; conflicts with provenance
   (`conflict_message`, `Resolver.why`); narrowing a lookup in flight (PER-117).

1. **Constraints. Done.** A `Constraint` narrows a module without asking for
   it. The Carmel resolver merges it into the requirements it walks with (`Resolver.constraints`,
   in `resolve`), and the engine seeds its global merge with it (`Engine::set_constraints`, into
   `State.wanted`). The first user is the perl ceiling: `App::narrow_for_perl` finds the releases
   that need a newer perl than `requires 'perl'` allows (`too_new_for_perl`), and adds `< V`
   on each module that one was picked for, read off the pass's `GraphRec` edges. Then the
   engine looks again. This removes the lock failure in the common case. A cpanfile pin, an
   exact version (`== 3.24`) still fail in `save_snapshot`, with the same message as before;
   a range only too-new releases fit fails in the engine, before a build (step 6). Guarded by
   `tests/caravan/t/core_modules.t` ("an older release when the newest needs a newer perl").
   **Removed since:** the perl ceiling no longer picks an older release. `App::narrow_for_perl`
   is gone, and a too-new release fails the install (step 6). `Constraint` stays, for
   `caravan run --with`.

2. **Phase and relationship on edges. Done.** The project
   resolver's edges carry the phases that ask for them (`Artifact::phased_requirements`,
   `Edge.phases`, `store::phase`), and a requirement the walk leaves to core is an edge too
   (`Edge.to` None). `App::runtime_set` (env.json / MySetup, carton's and rollout's `local/`)
   is now `ResolvedGraph::runtime_closure`, read off those edges instead of walking META again
   (`store::runtime_closure` is gone); `resolve_and_build` returns the `ResolvedGraph` of its
   last pass. Decision: a runtime requirement left to core still reaches the project's build
   of that module when there is one (another dist needed a newer release than core's), as the
   META walk did; step 3 kept it (the build is meant). Guarded by
   `resolver_tests::runtime_closure_from_the_graph` and the suites. The cpm /
   `caravan install -L` path takes its closure from the engine's graph too (step 5). Who
   asked for a module carries the phases as well (`resolve::Asked`, what `Worklist.why`
   holds), and a conflict says what a dist needs the module for when that isn't to run:
   `>= 2  required by Foo-1.0 to build` (`to configure`, `to configure and build`). A
   requirement a phase shares with runtime is runtime's and says nothing more, as
   `caravan tree` marks `[build]` only on what isn't needed to run; the cpanfile's own
   lines have no phase. Guarded by Caravan `conflict_phase.t`.
   Guards: Caravan `list_tree.t`, `build_needs_runtime.t`,
   `test_deps_run.t`, `test_deps_snapshot.t`; carton `without.t`, `deps_phase.t`, `tree.t`; cpm
   `39_final_install.t`, `32_feature.t`.

3. **One core rule. Done.** `Resolver::should_handle` and `Engine::check_module` /
   `unsatisfied_deps` decided "core satisfies it" in four ways between them. Now one rule,
   `perl::core_count` (with `CoreList::count` / `CoreList::satisfying` and `CoreCount`): a
   module in perl's own lib counts at a core list's version (`--target-perl`, the
   requires-'perl' floor), else self-contained at this perl's Module::CoreList version, else
   at the installed version (cpanm); a deprecated core module never counts. The engine's
   `check_module` and `unsatisfied_deps` both go by it (through `Engine::have` since step
   5: the latter applied only `--target-perl` before, not the floor, self-contained or
   deprecated), and the
   project resolver's core map (`App::core`) is the same list through `CoreList::satisfying`,
   the list the engine gets as its floor. Decisions: a deprecated core module (Module::CoreList's
   `is_deprecated`) counts as missing in both, so it's installed from CPAN and pinned in the
   snapshot, and a later perl that drops it still runs the project (the engine already
   installed it; the resolver now asks for it and the snapshot keeps it). A runtime
   requirement core meets, when another dist forced a newer build of that module, loads the
   newer build (`ResolvedGraph::runtime_closure` follows the graph's build, as step 2 left it),
   so one process sees one version. The "resolver and engine disagree" fallback pass in
   `resolve_and_build` no longer has core to reconcile; it stays for the cooldown and for a
   build-only dependency the engine counted as satisfied, until step 4. Guarded by
   `perl::tests::core_count_modes`, `resolver_tests::deprecated_core_is_missing`,
   `resolver_tests::runtime_closure_from_the_graph`, Caravan `core_deprecated.t` (a
   deprecated core module in the snapshot and on `caravan exec`'s @INC) and: carmel `core.t`,
   `core_same.t`, `update_core.t`, `perl_count.t`; Caravan `core_modules.t`; cpanm
   `core_contained.t`, `core_new.t`, `self-contained.t`, `deprecated.t`; cpm `24_core.t`,
   `11_target_perl.t`, `14_perl_req.t`.

4. **Sources and the worklist (the big one).** Move `State.wanted` / `State.chosen` and the
   PER-117 re-queue out of `install_dep` into `resolve::Worklist`, behind a `Picker` the engine
   calls. cpanm gets the PerDist policy (today `global_merge()` false: each requirement resolved
   where it's met, "Already tried" by module and dist). The Carmel resolver's candidate order
   (snapshot pin, cpanfile pin, artifact with the latest floor, cooldown, missing) becomes the
   head of the same `Vec<Source>`, with the engine's lookups behind it. `resolve_and_build`
   becomes one worklist run. Picks the repository can't satisfy go to the engine as jobs with a
   fixed pathname, not as `Module~req` targets, and MYMETA edges come back into the worklist.
   Removes: `Resolver::recurse`, `allowed`, `chosen`, the `prev` stall check, the second engine
   round, `cascade_search` as a separate mode, and `build()`'s target strings. Guards: all of
   them, in particular carmel `resolver.t`, `conflict.t`, `subdep_clobbers_root.t`,
   `submodule_dep.t`, `exact.t`, `pin.t`, `update.t`, `merge_config.t`, `lookup.t`,
   `version.t`; Caravan `global_merge.t`, `global_merge_inflight.t`, `update.t`, `override.t`,
   `git_other_package.t`, `cooldown.t`, `cooldown_fallback.t`, `frozen.t`,
   `frozen_mismatch.t`, `platform_pins.t`; cpanm
   `conflict-deps.t`, `dupe.t`, `cascade_search.t`, `mirror-index.t`, `cpanfile_pin.t`,
   `version_range.t`, `module_args_range.t`; cpm `12_range.t`, `15_snapshot.t`,
   `21_resolver_option.t`, `23_same_module.t`, `30_prebuilt.t`, `31_circular_dep.t`.
   This can be split in two: first the engine calls the `Picker` with today's logic moved
   unchanged (engine-only, suites green), then the Carmel front end moves onto it.

   **4.0 done:** the Carmel resolver's candidate order is explicit and unchanged:
   `ArtifactSource::ORDER` (Snapshot, CpanfilePin, Cooldown, Artifacts), each asked through
   `Resolver::lookup` with a `Query` (module, merged requirement, snapshot dist, pin, root);
   the first source that applies decides, with a build or with none (missing). `Resolver::usable`
   is the shared "this build counts" test (allowed, build key, pin). The engine's
   `Vec<Lookup>` is the tail to append once the engine half (4a) moves `State.wanted` /
   `State.chosen` behind the `Picker`.

   **4a done:** the engine's merge is `resolve::Worklist` (`wanted`, `chosen`, the PER-117
   re-queue), held in its `State`. `Resolver`, `GraphRec`, `Pin` and the sources are in
   `src/resolve.rs`.

   **4b done:** `App::resolve_and_build` is one run. The resolver walks; what no build
   satisfies goes to the one engine of the run (`Builder`, kept across rounds) as
   `engine::Target`s: a module with its merged requirement, and the snapshot's release as a
   fixed pathname (`Target.pin`) where the walk found one unbuilt. The engine keeps to that
   release only while it fits what's wanted of the module: a requirement that rules it out
   (the snapshot's Try-Tiny-0.06, then Test::Fatal 0.016 asking for 0.07) drops the pin, and
   the module is looked up as any other, as Carmel's cascading cpanm search does. Only what wasn't asked
   before is handed over (`asked`: asking for nothing new is the stall, and an error). Before
   each round the engine is seeded with the walk's merged requirements and picks
   (`Engine::seed`), so its Worklist sees them; after it, the engine's builds and reuses are
   the `Picked` source at the head of `ArtifactSource::ORDER` (Picked, Snapshot, CpanfilePin,
   Deferred, Artifacts), and the walk goes on through them. `Deferred` is the old Cooldown
   source plus what `narrow_for_perl` sent back. Gone: `allowed`, `chosen`, `prev`, the
   second engine and the fallback pass, `Module~req` target strings, and a cpanfile `url` as a
   target: every target is a module's name, and the engine takes the `url` from the module's
   options as it does `dist` and `git` (a directory too). The build records what it was
   made from (`source` in install.json), and the resolver's `url` pin matches that
   (`Artifact::built_from`), so a build of the same file or URL made for a dependency, or by
   `caravan cpm install URL`, is the pin's.

   **4c done: the Picker.** `resolve/picker.rs` has one ordered list of sources
   (`Picker::sources`): Picked, Dev, Snapshot, CpanfilePin, Deferred, Artifacts, Target, then
   an `Index` for each of the engine's old lookups (`Lookup`: the pins' index, a preferred
   mirror, MetaDB, MetaCPAN, each mirror's 02packages, cpm's `--resolver` list). A source
   answers with a build when it has one, else with a release:

   | source | a build, for the walk | a release, for a task |
   |---|---|---|
   | Picked | what the engine built or reused this run | the walk's pick, while it fits what's wanted |
   | Dev | | MetaCPAN's newest, for a module whose dev releases count |
   | Snapshot | the snapshot's dist | that dist's release, where the walk found it unbuilt |
   | CpanfilePin | a build from the cpanfile's `dist`, `url` or `git` | that release, archive or repository; for a `mirror` alone, that mirror's release when its index has one that fits |
   | Deferred | none: the engine picks (cooldown) | |
   | Artifacts | the newest build that fits, at the "latest" floor (a module's own `mirror`'s, when its index has the module) | |
   | Target | | what the target names: a URL, a path, a repository, a PAUSE path |
   | Index | | the index's or service's release, which the cooldown may pass over |

   The walk calls `Picker::build` (the old `Resolver::lookup` over `ArtifactSource::ORDER`);
   it stops where only releases are left, and the module is missing. The engine's task for
   it calls `Picker::release` (the old `Engine::picked`, `resolve_name`, `search_module` and
   `cooldown`) from its own thread, so the lookups stay parallel; what's said goes to the
   task's `Job`, and the network errors of a lookup come back in its result (`Miss`) rather
   than through a thread-local. `Picker::check_perl` is the perl ceiling, which a task
   applies once it has the archive's META. `Picker::peek` answers from the indexes
   already loaded, for the lookahead. `App::resolve_and_build` makes one Picker
   (`App::picker`, from the options its engine gets) and gives it to the walk and to the
   engine (`Engine::with_picker`): the walk's unbuilt snapshot pins go to it
   (`Picker::pin_releases`, not `Target.pin`), as do the walk's picks (`Picker::seed`), the
   perl ceiling and the snapshot's index. A walk that only reads (tree, list, exec) uses
   `Picker::builds()`. An engine outside a project makes its own.

   cpanm's `--cascade-search` is `Picker::cascade`: whether the pins' index is strict, and
   whether an index's answer that doesn't satisfy the requirement is passed over
   (`Picker::fitting`). A project install with a snapshot runs in that mode, unless frozen.

   One order serves both callers. The engine used to try a target's own path before the
   snapshot's pin, so a file in the working directory named as a module the snapshot pins
   was built in place of the pinned release; the pin is asked first now.

   **4d done: the walk is on the worklist.** `resolve::Worklist` is the one merge: what's
   wanted of each module (as `Requirements`, for the engine's tasks too), who asked
   (`why`, which was `Resolver.why`), the engine's picks, and the walk's queue of
   requirements still to resolve. `Resolver::walk` queues the cpanfile's requirements and
   takes them from the front; a build picked for one has its requirements merged
   (`Worklist::ask`) and queued ahead of everything else. `Resolver::recurse` is gone.

   The queue is taken in depth-first order, and that's a decision, not a leftover.
   Carmel's `Using` lines, the depths of `carmel tree` and `caravan tree`, which requirement
   a conflict names as the earlier one, and the pick itself all follow from the order
   requirements are merged in: the walk is greedy, so a module is picked against what's
   merged when its turn comes. Taken breadth-first instead, the carmel and Caravan suites
   still pass (tried), but the `Using` lines come out in another order, a dist's depth in
   `tree` becomes its shortest path, not where the walk first met it, and
   `resolver_tests` (`queue_keeps_depth_first_order`, `later_requirement_replaces_a_pick`,
   `runtime_closure_from_the_graph`) fail. An ordering step over the finished graph could
   restore the lines, not a pick that came out differently. So a build's requirements go
   to the front of the queue: the order of Carmel's recursion, without the recursion.

   A pick that a later requirement rules out is still found when the queue is empty, not
   when the requirement arrives, and the cpanfile's requirements are then queued again
   with what ruled it out carried over (`Carried`, which was `Seeds`). Picking the one
   module again in place would keep the requirements its first pick merged, and whatever
   was picked against them; stopping the pass early would carry a looser requirement and
   name the requirers in another order in a conflict. The engine's half re-queues one
   module (`Worklist::requeue`) because its tasks merge without order and its picks aren't
   printed.

   **4e done: the front end's questions.** "What's latest" and "what's the newest release
   that fits" are asked of the Picker's index sources too. `App::search_module` and the
   `Resolver.latest` closure over the App's own copy of the index are gone, with
   `App::mirror_index`, `cpan_index` and `latest_index`:

   | question | asked by | answered by |
   |---|---|---|
   | the index that is the "latest" floor (Carmel #65) | the walk's Artifacts source (`Resolver.latest`, now a flag), `caravan list --outdated` | `Picker::latest_index`: the first mirror's 02packages |
   | a module's latest release, and whether it's public CPAN's | `explain_missing`, `newest`, `caravan list --outdated` | `Picker::latest`: the first `Lookup::Index` source that has it (the main CLI: the index that owns it, `Picker::latest_checked`) |
   | the newest release that fits a requirement | `caravan update`'s floor, an install without a snapshot | `Picker::newest` |

   `Picker::newest` takes the mirrors' latest when it fits (which is what the history
   would give, PER-64), else asks the lookup services in the list (cpanmetadb, then
   MetaCPAN), which know the older releases. Mirror-only and `--cached` list the project's
   mirror alone, so nothing else is asked (PER-155). Then the two policies: the cooldown,
   whose decision (`Picker::cooled`: exempt, an exact `==`, the date, an unknown date on
   public CPAN counting as too new) is the one a task's lookup goes by, and the perl
   ceiling, by MetaCPAN's word on each release, since nothing is fetched to read META
   from. It differs from `Picker::release` in what it leaves out, not in what it asks: no
   picks, pins or artifacts (it's the floor those are measured against), and the mirrors'
   indexes before the services, as a plain lookup's fast path has it. What it passes over
   is said through the caller (`say`), in the front end's words; a task says it to its
   `Job`. `Unfit` says why there's none (not found, cooldown, perl), which replaces the
   App's `perl_unfit` flag.

   **Package indexes (PER-239).** The main CLI hands the Picker an `IndexSet` (its
   `plan`), and the lookups become `[Pins] + Owner(index)… + Owner(default)` when the
   default replaces public CPAN, or `[Pins] + Owner(index)… + MetaDB + MetaCPAN +
   Index(CPAN)` when it's public. `Lookup::Owner` is `Lookup::Preferred` made strict: an
   index that lists the module answers for it, a fit or a failure naming the index
   ("that index lists X, so no later index or CPAN is asked for it"); one that can't be
   read stops the search too (`Tally.broken`), since it might have listed the module.
   A pinned module (`mirror =>`, `[sources]`) is searched on its index alone, from the
   `Deferred` source, and a snapshot pin's `origin.mirror` no longer chooses where it's
   looked up. `Picker::latest_checked` and `newest` follow the same owner, so the front
   end's questions agree with the walk: under a private owner there's no history
   (`newest` fails when its release doesn't fit), and the cooldown passes its undated
   releases.

   The App keeps one Picker for these questions (`App::lookups`), and every Picker it
   makes shares one map of loaded indexes (`Picker::share_indexes`): the walk, the update
   floor and the engine's tasks used to parse a mirror's 02packages once for the App and
   once for the engine. The "Can't fetch the mirror's index ... Looking modules up on CPAN
   instead" line is said where the front end asks (`Picker::mirror_index`), once, as before.

5. **Projections. Done, but for what was decided against.** With one graph carrying phases, the snapshot writer, env.json / MySetup,
   rollout, the test-deps overlay and a dist's build PERL5LIB are all closures of it. Removes:
   `keep_other_platform_pins`' second graph walk over the old snapshot, the engine's own
   staging-@INC "is it satisfied" scan for artifact-repository builds.

   An engine run is a `GraphRec` too (`Engine::graph`: its builds, what each
   dependency resolved to with the phases asking for it, the targets as roots), and
   `caravan cpm install` / `install -L DIR Foo` take what they copy from
   `GraphRec::runtime_closure` and `runtime_order`, as the project's rollout does;
   `store::runtime_closure_with` and `dependency_order` are gone.

   **The engine's "is it there already": done.** `check_module` and `unsatisfied_deps`
   each looked the module up in the engine's @INC (`search_inc`: the staging lib, the
   final lib, perl's lib) and counted core from three inputs (`target_core`, `core_floor`,
   `self_contained`). Now:

   - A build into the artifact repository (a project's, `caravan cpm install`,
     `caravan install -L DIR` and `-g`) doesn't look in its staging lib. Nothing is installed
     there (a build sees its dependencies' blibs), so there was never anything to find.
     What the run built is answered by the run: a module that has a task is that task's
     (`install_dep`: `State.modules`, the Worklist's pick), and a dist's dependencies are
     their outcomes (`deps_finish`), which are the edges of `Engine::graph`.
   - Core is counted by one list, which the Picker holds (`Picker::core`):
     `--target-perl`'s, a project's `requires 'perl'` floor (`Engine::set_core_floor`, the
     list `App::core` gives the walk), or for any other self-contained lib this perl's own.
     Where no list decides (cpanm into this perl's @INC), a module in perl's lib counts
     at the version installed, as before. `perl::core_count` takes the list;
     `Engine.target_core`, `core_floor`, `perl_lib_count` and `Installed.core_version` are
     gone, and a core module's file is no longer read for its version.
   - One function answers, `Engine::have`, for both callers.

   Two things are still read from disk, and stay:

   - **The lib the run installs into**: `-L DIR`'s lib, the site lib or ~/perl5 with `-g`
     (then perl's whole @INC: the lib isn't self-contained), cpanm's local::lib. Other
     installs put modules there (an earlier run, cpanm, cpm, a vendor's packages), and no
     build in the artifact repository or node of the graph stands for them. A module
     counts at the version its file has. Guards: cpm `39_final_install.t`, `32_feature.t`,
     `42_install_skip.t`; Caravan `install_modules.t`, `lib.t`.
   - **Whether perl's own lib has a core module's file.** The list gives the version, but
     a perl can ship without modules its Module::CoreList names (a distribution's minimal
     perl package, with the rest in other packages). Counting those as there would fail
     the build that needs one; the engine installs them from CPAN instead, as cpanm and
     cpm do. It's a stat, in @INC's order with the lib above, so a copy the run's lib
     has ahead of perl's still wins.

   A cpanm install (no artifact repository) keeps `unsatisfied_deps`: it installs into
   the lib as it goes and has no graph, cpanm checks the lib again after a dist's
   dependencies are installed, and its messages ("Installed version (1.0) of Foo is not
   in range '2'") name what's on disk. (That mode went with the front ends: every engine
   builds into the artifact repository now, and `unsatisfied_deps` is gone.)

   `keep_other_platform_pins` and `keep_test_orphans` (`keep_test_pins`, when this was written)
   still walk the old snapshot's recorded requirements (one walk now, `keep_reached`): the
   entries they keep are ones this run resolved nothing to, so the run's graph has no node
   or edge for them. Reading them from the graph needs nodes that are snapshot entries
   without a build, which `GraphRec` (nodes are artifact paths) doesn't have.

   The Picker (4c) doesn't give them. Its Snapshot source does answer with a release
   where the snapshot's dist isn't built, but only for a module the walk reaches, and that
   module is then built. An other-platform entry is one no requirement of this machine's
   builds reaches: its edges are the requirements another machine recorded in the old
   snapshot (and the cpanfile evaluated as another OS, which runs perl, so only when
   there's something to keep). Whether it's kept also depends on the finished snapshot
   (kept only where the new snapshot has nothing for the module), so the walk can't decide
   it as it goes. Adding the nodes would be `keep_reached` run after the walk with its
   result stored in the graph and read back by the snapshot writer: the same second walk,
   plus a node kind every reader of the graph (`artifact(i)`, tree, the closures) has to
   skip.

   **Decided against** (looked at again once the Picker and the worklist were in). What
   it would take, and what it would buy:

   - The writer can't take one graph. (As it was then: `caravan test-deps` no longer writes
     the snapshot, see "Test edges" below.) `caravan test-deps` writes the snapshot from two walks
     (the project's, then the test requirements' with `test_deps` set: no "latest" floor,
     no ceiling), as a list with the second's builds appended; a writer that takes a graph
     needs a merge of two graphs first, which nothing else wants.
   - The decision's inputs aren't the graph's: the old snapshot's recorded requirements,
     the cpanfile evaluated as the other OSes (a perl run, made only when there's a
     candidate to keep), `full_update`. Its output isn't only nodes either: a dist both
     snapshots have is written with the union of both machines' requirements, so the edges
     last, and that union is snapshot text, not a resolved edge (most of its entries reach
     nothing).
   - A node without a build breaks what every reader assumes: `artifact(i)` (which
     panics by design when the repository hasn't the path), `artifacts()`, `paths()`,
     `picks`, `tree_lines`, `root_nodes`, `find`, both `runtime_closure`s and
     `runtime_order`, `caravan tree --invert`'s requirer listing, `note_dev_releases`. A root edge from
     the other-OS cpanfile would put an unbuilt dist in the runtime closure, and so in
     local/ and env.json, unless each of them skips the kind.
   - Nothing reads the nodes but the writer, in the same function that would add them, and
     `keep_reached` stays as it is (kept only where the finished snapshot has nothing for
     the module). So it's the same walk, a node kind, a dozen guards and a graph merge, for
     no reader and no change in what's written.

   The pins stay what they are: entries the snapshot writer carries over from the old
   snapshot (`keep_reached`), outside the graph. `caravan package` reads them from the
   snapshot, which is where another machine looks for them.

6. **The perl ceiling at lookup time. Done (ahead of step 4).** Step 1 found a too-new release
   after building it, and each one cost a build and an engine round (HTML::Tagset: 3.24, then
   3.22, then 3.20: three rounds, three builds). Now the engine checks a pick before it builds
   it (`Engine::set_perl_ceiling`, `older_for_perl` in `install_module_inner`): the perl it
   needs comes from the artifact's MYMETA when it's built, MetaCPAN's cached answer, else the
   fetched archive's META before configure. A too-new pick is swapped for the newest older
   release that fits the requirement and the perl (`cooldown::older_release_where`: MetaDB's
   history, each candidate's perl from MetaCPAN's `release.dependency`, cached in
   `release-perl-metacpan` beside the cooldown's dates). `caravan update` and an install without a
   snapshot raise each module to a floor, the latest; `App::search_module` makes it the newest
   release that fits instead (one batched MetaCPAN `_search` for the tree, `cooldown::prefetch`).
   HTML::Tagset now takes one engine round and one build (3.20). Step 1 stays as the backstop:
   offline (MetaCPAN is asked at most once a run once it fails), `--cached`, or a META that
   doesn't declare it. The Carmel resolver applies the ceiling too (`Resolver.perl_ceiling`,
   before the engine runs): it passes over an artifact whose MYMETA needs a newer perl, and
   when its "latest" floor is one, it takes the artifact of the newest release that fits
   (`cooldown::older_release_for_perl`), so a too-new build already in the artifact repository
   costs no engine round. A range no release of which fits (`cooldown::lowest_perl_in_range`,
   every release in it by MetaCPAN) fails in the engine before a build (`PerlPick::Refused`,
   `Engine::perl_refused`), and the lock says so in the main CLI's error style ("no release of
   HTML::Tagset satisfies >= 3.22 and runs on perl 5.008001 ...; the oldest needs perl
   5.010001"); `App::search_module` leaves that requirement as the cpanfile has it rather than
   raising it to the too-new latest. When step 4 has the Sources in one
   place, this is a filter on the Index/MetaDB/MetaCPAN sources rather than a second look in
   the engine. Guarded by the same subtest in Caravan `core_modules.t`, which now checks the
   `finished` events: 3.24 and 3.22 are never built.
   **Removed since:** picking an older release for the perl ceiling, and with it every guess
   from MetaCPAN about which perl a release needs: `older_for_perl`, `PerlPick`,
   `cooldown::older_release_for_perl`, `cooldown::lowest_perl_in_range`, `cooldown::prefetch`,
   `release_perl` and its `release-perl-metacpan` cache, the ceiling in `Picker::newest` and in
   the walk's artifact source, and `App::narrow_for_perl`. The archive's META (its build's
   MYMETA) is the only word on the perl a release needs, and a release that needs a newer perl
   than `requires 'perl'` fails the install before it's configured, all of them listed at once
   with the line that keeps an older one (`Picker::check_perl`, `Failures::perl_too_new`). What
   it saved (an older release found without asking) didn't pay for the guessing, which was
   wrong whenever MetaCPAN lagged the index or didn't know the release.

## Test edges (PER-250)

`caravan test-deps` used to write its test requirements into the snapshot from a second walk,
and `keep_test_pins` carried those entries through later installs. Both are gone. The test
requirements are edges of the one graph now, walked only with `[install] lock-test-deps`:

- `Resolver::test_edges` adds a second stage to `walk`. When the queue is empty, each
  node's MYMETA test requirements are asked with `phase::TEST` (`queue_test_requirements`),
  as its other requirements are after its build, and the walk continues. Nodes first
  reached in that stage don't have their own test requirements asked. Stage 1 is untouched,
  so the order of what the project needs, and with it @INC and the snapshot's order, is the
  same with the setting on or off.
- The worklist treats a test requirement like any other: merged into `wanted`, a stale
  pick is replaced in the next pass, a conflict names the asker ("required by Foo-1.0 to
  test").
- `Edge::test_only` marks an edge asked only by tests. `runtime_closure` and
  `dependency_closure` (configure, build and runtime) don't follow it; `full_closure` does.
  Test-only nodes are the difference, and nothing stores it.
- `Resolver::own_roots`: with test edges, root requirements that aren't the cpanfile's
  (an update's minimums) narrow `wanted` and aren't walked as roots.
- Without the setting, `caravan test-deps` resolves the test requirements for the run with
  the snapshot as a lock it can't change (`Locked`, as `caravan run --with`), and writes
  nothing.
- `keep_test_orphans` keeps the old snapshot's test-only entries another OS pinned: it
  reads the old snapshot's recorded requirements, as `keep_other_platform_pins` does, for
  the same reason (this run's graph has no node for them).

## Risks

- **cpanm parity.** cpanm resolves per requirement, not globally, and its suite checks the
  log lines ("Already tried", "Found X which doesn't satisfy"). The PerDist policy must keep
  them; the cpanm suite is the guard.
- **Dynamic configuration.** Edges arrive after configure. A late requirement can rule out a
  pick that is already built. Today that is another engine round. The worklist still needs a
  bounded re-plan for it.
- **Determinism.** `ResolvedGraph::find` takes the first artifact reached. Undef-version
  submodules (`submodule_dep.t`) and duplicate providers depend on the walk order.
- **Speed.** A hot install takes tens of milliseconds (`bench/quick`). The worklist must
  not add lookups or allocations on that path, nor any persisted cache: derived state stays
  in memory.
- **Policies that look alike.** Carmel #65 (a new requirement gets the latest), carton's and
  Caravan's `update` (stay in the cpanfile's range) and Carmel's (go to the latest, report a
  conflict), the cooldown (PER-91/116/119), `--frozen`. Each is a policy bit today, spread over
  `prefer_latest`, `frozen`, `full_update` and `Resolver.latest`. Moving them one at a time,
  with their tests, is safer than all at once.
- **Step 1.** Where step 6 can't tell before the build, each too-new release costs an engine
  round and a build of a release that's then thrown away. `< V` is put on the module's version: if a module's version stayed the same
  across releases, the older ones are ruled out too, and the lock fails with the old message.
  A module whose `caravan update` floor conflicts with the constraint goes back to the cpanfile's
  requirement for that run.
