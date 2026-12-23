# Copper internals review

**Copper has outgrown the architecture it ported.** The artifact store, native metadata handling, speculative builds and fast index are good foundations. The problem is that they're still embedded in three different Perl applications' ideas of how installation works.

The most revealing fact is that a native `copper install` can resolve dependencies in Carmel, construct a cpanm command line, serialize its snapshot into a fake CPAN index, invoke another resolver, build artifacts, discard the engine, reload the store, resolve everything again, and generate a Perl module describing the result.

All within one Rust process.

I read the README, design document, Rust implementation and representative tests across all three ported suites. This is a static review. I haven't run benchmarks or tests, and haven't modified any files. Line savings below are estimates of net reductions after replacement, not measured diffs.

## What the architecture should become

There should be three compatibility adapters and one native application, all using the same library.

```text
 copper          cpanm          carmel          carton
    │               │               │               │
    └───────────────┴───────────────┴───────────────┘
                            │
                 Typed operation + policy
                            │
            Project / requirements / snapshot
                            │
                 Resolution and build graph
                     │              │
               Source lookup    Artifact store
                     │              │
                 Fetch / configure / build
                            │
                    Resolved project
                     │      │      │
                   exec   lock   materialize
```

Compatibility should generally end at argument parsing, explicit policy choices, output rendering and file-format boundaries. There are legitimate exceptions, especially cpanm's real installation hooks and Carmel's Perl runtime.

The target is **one authoritative answer to what a project contains**, with different ways to consume it.

## Ranked findings

Ranked by payoff relative to effort. The implementation sequence differs slightly because some changes make others safer.

| Rank | Finding | Estimated net reduction | Risk | Effort |
|---:|---|---:|:---:|:---:|
| 1 | Fix the parallel make permit deadlock | — | S | S |
| 2 | Delete the staging installation fiction | 100–180 lines | M | S–M |
| 3 | Stop manufacturing cpanm commands and CPAN indexes | 80–140 | S | S–M |
| 4 | Give frozen installs a real implementation | 40–90 | M | M |
| 5 | Use the snapshot as a direct store index | 60–120 | M | M |
| 6 | Stop resolving again to roll out or package | 100–180 | M | M |
| 7 | Consolidate mirror, version and offline lookup | 120–200 | M | M |
| 8 | Get cpanm's log protocol out of the engine | 150–250 | M | M |
| 9 | Give native commands their own application layer | 100–180 | M | M |
| 10 | Make build metadata a typed, reusable record | 100–180 | M | M |
| 11 | Use one requirement representation and merge policy | 80–150 | M | M |
| 12 | Remove compatibility modes and dead knobs from build execution | 100–200 | S–M | M |
| 13 | Stop generating and loading Carmel's runtime for native exec | 70–140 | M–L | M |
| 14 | Replace the two recursive resolvers and retry loop with one graph | 300–600 | L | L |

The estimates overlap. I wouldn't set an aggregate line-count target. Removing a competing source of truth is worth much more than deleting another hundred lines.

---

## 1. Fix the parallel make permit deadlock immediately

**Risk S · Effort S**

**What's there.** [`Engine::make_build`](src/engine.rs#L2022) calls `work_sem.try_acquire_up_to(7)` to give a large XS build spare CPUs. It then invokes `build`, which calls [`run_step`](src/engine.rs#L1931), which unconditionally acquires another permit.

[`Semaphore::try_acquire_up_to`](src/sync.rs#L24) can take every available permit.

For a single make job with `-j2`, the execution can be:

1. Two permits available.
2. `make_build` takes both.
3. `run_step` waits for a third.
4. Nothing can release the first two until `run_step` returns.

The same problem exists with other pool sizes and competing builds. The subprocess timeout cannot rescue it because the subprocess hasn't started.

**Why it's baggage.** The old installer thinks in terms of commands, with each command acquiring one execution slot. Parallel make was added on top of that abstraction without changing who owns the slots.

**Replace it.** Acquire the mandatory permit first, then reserve additional immediately available permits. Pass the reservation into a runner that never reacquires it. Retain the serial retry for broken parallel Makefiles.

**Payoff.** Eliminates a potential indefinite hang while preserving the XS optimization. This is the highest priority correctness fix I found.

**Tests and order.** First change. Add a deterministic semaphore regression test and a small actual Makefile build with `-j2`, `-j4`, and two concurrent roots, guarded by an external timeout. Keep `xt/carmel/t/xs.t`.

---

## 2. Delete the staging installation fiction

**Risk M · Effort S–M**

**What's there.**

- [`main.rs::install_main`](src/main.rs#L297) manufactures a temporary `install-<pid>` lib.
- [`carmel.rs::App::build`](src/carmel.rs#L489) manufactures a temporary `carmel-<pid>/perl5`.
- [`Engine::new`](src/engine.rs#L259) ordinarily sets `no_staging = true` for store builds anyway.
- `setup_local_lib` constructs `INSTALL_BASE`, `PERL_LOCAL_LIB_ROOT`, `PERL5LIB`, and `PATH` pointing at that temporary installation.
- [`save_meta`](src/engine.rs#L1782) still writes cpanm `.meta` files under that temporary installation for CPAN distributions, under the installation lock, before writing essentially the same metadata into `blib/meta`.
- The caller deletes the temporary tree.

The options involved include `artifact_repo`, `store_install`, `final_lib`, `local_lib`, `no_staging`, and `self_contained`. They're a history of the implementation.

**Why it's baggage.** cpanm needs a writable installation destination. An artifact builder needs a build environment and an eventual publication destination. Copper already builds against dependencies' blibs.

**Replace it.**

```rust
enum BuildDestination {
    Store(Store),
    Direct(DirectInstall),
}
```

Keep the search paths of an existing target library separately from the build destination. Give store builds a controlled environment, retaining an isolated install prefix where a build tool actually requires one. Write metadata once. Remove `COPPER_STAGING` after differential testing.

Keep real `make install` and `./Build install` for cpanm, including their hooks and options.

**Payoff.** Approximately 100–180 lines, fewer filesystem operations per distribution, less serialization, and a much clearer explanation of what a build does.

**Tests and order.** Do this early, after fixing permits. Compare store trees and runtime closures with staging enabled and disabled before removing it. Keep `xt/cpanm/t/{local_lib_multi,manpages,blib_install,uninstall}.t` and `xt/carmel/t/{sharedir,xs,alien}.t`.

---

## 3. Stop manufacturing cpanm commands and CPAN indexes

**Risk S · Effort S–M**

**What's there.** [`App::build`](src/carmel.rs#L489) constructs strings including:

```text
--quiet --mirror ... --notest -L ... --cascade-search Foo~>= 1
```

It feeds them into `Options::parse_with_env`, then mutates the parsed options to express the things cpanm's interface cannot represent.

For the snapshot, the route is:

```text
Snapshot
  → snapshot_packages()
  → packages_index()
  → formatted 02packages text, including HTTP date
  → PackagesIndex::parse()
  → Engine::set_local_index()
```

See [`carmel.rs:1425–1460`](src/carmel.rs#L1425), [`index.rs::PackagesIndex::parse`](src/index.rs#L40), and [`engine.rs::set_local_index`](src/engine.rs#L803).

There's a genuine inconsistency here too. `Snapshot::find_module` takes the first provider, while `snapshot_packages` inserts into a map and keeps the last provider.

**Why it's baggage.** Carmel originally had to communicate with a separate command-line program. Copper has references to the original Rust data structures.

**Replace it.** Accept typed targets and an optional pin source directly.

```rust
struct BuildRequest {
    targets: Vec<Target>,
    sources: SourcePolicy,
    pins: Option<Arc<PinIndex>>,
    destination: BuildDestination,
    policy: BuildPolicy,
}
```

A target should carry its module, requirement and explicit source together. Build the pin index directly from snapshot entries. Keep the 02packages reader for actual mirrors and `--mirror-index`, and the emitter for `carmel index` and vendor bundles.

**Payoff.** Approximately 80–140 lines. Removes parsing, sorting, formatting and allocations from every project build. More importantly, it stops losing source and version information when converting requirements into CLI arguments.

**Tests and order.** Before consolidating resolution. Exercise the new request API through `xt/carmel/t/{dist,git,exact,provides_zero,pin}.t`, `xt/carton/t/dist.t`, and `xt/cpanm/t/{mirror-index,cascade_search}.t`. Keep `xt/carmel/t/index.t` because the external index is a real interface.

---

## 4. Give frozen installs a real implementation

**Risk M · Effort M**

**What's there.** Frozen mode is a mutable boolean on `App`.

[`try_install`](src/carmel.rs#L849) checks whether **missing** modules exist in the snapshot. But [`Resolver::recurse`](src/carmel.rs#L1664) can already select an unpinned artifact from the store when `find_in_snapshot` returns `None`.

That means a new requirement already present in the store can evade the frozen check. An incompatible existing pin can also fall through to store selection.

Worse, [`update_dependencies`](src/carmel.rs#L794) skips snapshot writes for frozen Carton, but native and Carmel frozen installs still call `save_snapshot`. That can rewrite both the snapshot and its sidecar.

**Why it's baggage.** Carmel's ordinary resolution algorithm was retrofitted with a few deployment checks. Frozen installation has a fundamentally simpler contract.

**Replace it.** Introduce an explicit locked operation:

1. Read and index the snapshot and integrity sidecar once.
2. Validate all selected requirements against pins and available core modules.
3. Reuse or build the pinned distributions only.
4. Verify archive identities.
5. Produce the runtime environment or rollout.
6. Never write either lockfile.

Ordinary installs can use that same path when the lock still satisfies the project, falling back to incremental resolution when necessary.

`App::locked_hashes` also deserves tightening. An old artifact with no recorded hash and no cached archive currently inherits the expected hash without establishing that it matches. Treat that case as unverified and rebuild or verify it when integrity is required.

**Payoff.** Makes deployment reproducible, removes accidental writes, and gives Copper a genuinely cheap common path.

**Tests and order.** Add the tests before refactoring. Extend `xt/carton/t/deployment.t` and `xt/carmel/t/integrity.t` with:

- New dependency already in a warm store.
- Incompatible pin with a satisfying alternate artifact available.
- Missing and mismatched archive evidence.
- Byte-identical snapshot and sidecar, including CRLF, after frozen installation.
- Identical results from cold and warm stores.

Keep the independent Carton parser tests.

---

## 5. Use the snapshot as a direct store index

**Risk M · Effort M**

**What's there.** [`Repository::load`](src/store.rs#L303) enumerates all authors and all distributions, sorts directories, checks for metadata and opportunistically migrates old layouts.

It lazily loads individual artifacts, which is good. But even a locked project pays for enumerating the entire store.

Meanwhile:

- [`Snapshot::find_module`](src/snapshot.rs#L45) linearly scans distributions.
- `Repository::find_dist` looks up `Dist-Version` by directory basename and returns the first matching entry, without checking the requested package or snapshot pathname on its fast path.
- `Resolver::pins` reduces an explicit `AUTHOR/Dist-Version.tar.gz` pin to `Dist-Version`.
- `Engine::State::dists` also keys by `distvname`.

Copper went to the trouble of introducing author directories and then discarded that identity at several lookup boundaries.

**Why it's baggage.** Carmel was designed around searching a repository of installed versions. A locked project already provides almost all the information needed to open its artifacts.

**Replace it.** Derive a canonical distribution identity from the snapshot pathname and directly open:

```text
<store>/<author>/<dist-version>/blib/meta/install.json
```

Validate the stored pathname, provided module, version and expected hash. Maintain a per-operation map of module to pinned distribution and artifact identity to loaded record.

Keep repository enumeration for `find`, unpinned searches and legacy migration. Make migration a separate operation or a fallback on a direct miss.

**Payoff.** Approximately 60–120 lines. Locked installation cost becomes primarily proportional to project size. A user accumulating 10,000 builds shouldn't make a 20-distribution project slower.

**Tests and order.** Implement alongside the frozen path. Add two authors with the same distribution basename and differing contents. Keep `xt/carmel/t/{bad_provides,provides_zero,sort_version_undef,submodule_dep}.t`.

Benchmark a warm project against increasingly large unrelated stores.

---

## 6. Stop resolving again to roll out or package

**Risk M · Effort M**

**What's there.**

[`App::update_dependencies`](src/carmel.rs#L794) has already resolved a project. Carton immediately calls `cmd_rollout`, which calls `resolved_runtime`, which calls `resolved`, which invokes the resolver again.

Native `install -L DIR` goes further. [`install_main`](src/main.rs#L297) runs the Carmel installation command, then starts another Carmel command for rollout, constructing a fresh `App`.

An existing `local/.carmel` can trigger an automatic rollout during installation as well.

[`cmd_package`](src/carmel.rs#L1238) resolves the store again through `index_packages`, flattens distributions into packages and deduplicates them back into archives. For each pathname it searches the cache namespaces and picks the first file it finds.

This undermines the mirror isolation implemented in `Engine::download_cached`. The same pathname can have different bytes in different mirrors.

**Why it's baggage.** Separate Carmel commands had to rediscover their inputs. Within an installation operation, that work is redundant.

**Replace it.** Return an actual result from project resolution.

```rust
struct ResolvedProject {
    distributions: Vec<ArtifactId>,
    runtime: Vec<ArtifactId>,
    snapshot: Snapshot,
    hashes: IntegrityMap,
}
```

Pass it directly to the lock writer, runtime writer and materializer. Make packaging iterate the snapshot's distributions, including build tools, verify the cached archive against the lock and generate the vendor index as a final step.

Keep `local/` for Carton and requested deployment. The copy is useful. The repeated dependency discovery is waste.

Also consolidate destination safety. `cmd_rollout_args` protects explicitly selected nonempty directories, while `cmd_rollout` used by Carton can reach `rollout_into` without that check. Replacing a user-selected directory needs a consistent ownership rule and rollback on failed renames.

**Payoff.** Approximately 100–180 lines, one resolution per operation, fewer store reads, reliable offline bundles.

**Tests and order.** After direct artifact lookup. Preserve the actual file and execution checks in `xt/carton/t/{without,deployment,exec,bundle}.t` and `xt/carmel/t/rollout.t`. Drop the `without.t` TODO expecting `carton list` to omit excluded dependencies. The snapshot intentionally contains them.

Change `xt/carmel/t/package.t` to find the expected archive from the snapshot instead of extracting its name from a `Copying ...` message.

---

## 7. Consolidate mirror, version and offline lookup

**Risk M · Effort M**

**What's there.** There are several overlapping answers to "where do I get this module?"

- [`App::cpan_index`, `latest_index`](src/carmel.rs#L401)
- [`App::search_module`, `explain_missing`](src/carmel.rs#L573)
- [`Engine::search_module`, `lookups`, `search_cpanmetadb`, `search_metacpan`](src/engine.rs#L981)
- The underlying providers in [`index.rs`](src/index.rs#L160)

The application and engine own separate HTTP clients and index caches. Their default mirrors even differ.

The worst part is `--cached`. The engine's `mirror_only` controls its provider list, but Carmel's `search_module` and `explain_missing` can independently fall back to CPAN. An offline failure can cause network activity while Copper is trying to explain it. Explicit remote URL and git sources need the same offline policy.

**Why it's baggage.** Carmel independently queried CPAN to decide what to ask cpanm to install. Copper has the result of its own lookup available.

**Replace it.** One per-operation source resolver with ordered providers and explicit policy.

```rust
enum NetworkPolicy {
    Online,
    MirrorOnly,
    Offline,
}

enum Selection {
    Locked,
    LatestAllowed,
    LatestOrConflict,
}
```

Retain CPAN MetaDB history, MetaCPAN, development releases, mirror priority and cpanm's custom lookup behavior. Those are useful capabilities. Consolidate the code that selects them.

Have lookups return structured reasons for failure. No diagnostic should initiate another lookup.

**Payoff.** Approximately 120–200 lines. Fewer duplicate index loads and network requests. One place to enforce offline installation and mirror priority.

**Tests and order.** After typed build requests, before replacing the project resolver. Extend `xt/carmel/t/native_package.t` to assert **zero network attempts**, including missing modules, an unsatisfied range and a failed build. Its current success-path archive-cache check cannot establish that.

Keep `xt/carton/t/mirror.t` and `xt/cpanm/t/{backpan_search,dev_release,cascade_search,version_range}.t`. Rewrite Carmel's old `mirror.t` to exercise explicit mirror-only mode and normal fallback separately.

---

## 8. Get cpanm's log protocol out of the engine

**Risk M · Effort M**

**What's there.** [`log.rs`](src/log.rs) implements cpanm's `chat`, `diag`, `progress`, `ok` and `fail` protocol. `Job` even owns the dependency closure used to construct the subprocess environment.

The consequences spread throughout `engine.rs`:

- `local_versions` is populated by `check_module` primarily to produce upgrade/downgrade/reinstall wording.
- `no_summary` affects which lookup failures are reported.
- `build_stuff_inner` constructs a detailed `Successfully ...` message even when native store installation prints something else.
- `runner.rs` holds a thread-local `LAST_FAILURE`.
- `log.rs` holds a process-global `FAILURES`.
- `App::build` remembers a build-log path so later resolution can reconstruct an error.

I counted **183 references to `last_build_log` across 60 cpanm test files**. The ported suite is effectively specifying an internal logging protocol despite `xt/README.md` saying logs aren't contractual.

**Why it's baggage.** In cpanm the transcript is one of the principal ways to discover what happened. Copper can return that information directly.

**Replace it.**

- Return a typed step result containing failure, command and captured tail.
- Give each task its build context, including dependency paths.
- Put build events on a small reporting interface.
- Render cpanm-style progress only in the compatibility reporter.
- Keep full command output, redaction and useful failure logs.
- Avoid generating successful per-dependency chatter on the native quiet path.

Keep the pipe-based subprocess capture in [`runner::run`](src/runner.rs#L90). Its performance rationale is convincing.

**Payoff.** Approximately 150–250 lines, less formatting and locking on successful installs, and failure attribution that survives retry and parallelism.

**Tests and order.** Convert tests in batches before removing their log lines.

| Test | Replacement |
|---|---|
| `xt/cpanm/t/dupe.t` | Count actual builds of the distribution |
| `local_versions.t` | Inspect installed versions before and after |
| `skip_installed.t` | Check that a build fixture wasn't executed again |
| `bailout.t` | Check exit status and absence of the dependent |
| `force_msg.t` | Check installation despite test failure |
| `static_install.t` | Use a configure marker and test fixture |
| `xt/carmel/t/install_deps.t` | Assert snapshot and execution results |
| `xt/carmel/t/perl_count.t` | Assert `perl` isn't a distribution in the lock |
| `xt/carmel/t/native_errors.t` | Assert the module, constraints and requesting distributions, allowing wording changes |

Keep `mask_password.t`'s redaction assertions. Keep machine-readable output tests and command exit statuses.

---

## 9. Give native commands their own application layer

**Risk M · Effort M**

**What's there.** [`real_main`](src/main.rs#L466) hands `add`, `remove` and `package` to `carmel::main_native` with newly constructed argv. `exec` and `run` go to `carmel::main`.

Native mode is represented by global atomics `NATIVE`, `CACHED`, `BUILT`, and `STARTED`. Carton is represented by `Option<carton::Settings>` inside an object explicitly named `App` in `carmel.rs`. Perl selection has additional global `AUTO_INSTALL` and `QUIET` switches.

The consequences are user-visible:

- `copper install --perl ...` with no targets loses the Perl option.
- Project `-j`, `--test`, mirror options and other accepted settings aren't forwarded through the project branch.
- Native `run` inherits Carmel's Getopt-style argument permutation. A script's `--help`, `--version` or `-v` can be consumed by the wrapper.
- `cmd_add` accepts `--build` and `--configure`, while [`requirements_without`](src/carmel.rs#L351) considers only runtime, test and develop phases.
- `perls::for_cpanfile` examines `./cpanfile` independently of the file selected by Carmel or Carton.

**Why it's baggage.** A native application has been implemented as another way to invoke the Carmel CLI. This is now preventing Copper from implementing its own advertised behavior consistently.

**Replace it.** Introduce a `ProjectContext` containing the selected cpanfile path, project root, Perl, store and source policy. Represent install, edit, execute and package as typed operations. Return results to independent renderers.

Parse options once. Honor project options or explicitly reject ones that are unsupported in that mode. Keep argument permutation and historical environment variables in the appropriate adapters.

For edits, also retire the second ad hoc cpanfile parser in [`cpanfile_edit.rs::phases`](src/cpanfile_edit.rs#L53). Give the native parser source spans for simple declarations, preserve options and trailing comments, and refuse ambiguous edits of executable Perl. Currently an update can replace an entire declaration and lose its `dist`, `git`, `url` options or comment.

**Payoff.** Approximately 100–180 lines, removal of global application state and several real command inconsistencies.

**Tests and order.** After introducing typed build requests. Add native equivalents of `xt/carmel/t/{add,subdir,exec_dash,exec_h}.t`, including script argument forwarding, explicit Perl choice, build/configure phases, source-preserving edits and rollback. Keep the compatibility commands' specific exit codes.

---

## 10. Make build metadata a typed, reusable record

**Risk M · Effort M**

**What's there.** The same distribution is described as `Dist`, `Meta`, `Provided`, an untyped `install.json` value, an `Artifact`, and a `SnapshotDist`.

Some separation is appropriate. The current conversions are excessive.

- [`build_stuff`](src/engine.rs#L1433) loads META for speculation.
- `build_stuff_inner` reads it again.
- `find_prereqs` reads MYMETA.
- `build_stuff_inner` reads MYMETA again for the name and version.
- `save_meta` hand-builds nested JSON.
- [`Artifact::provides`](src/store.rs#L107) reconstructs a `BTreeMap` from raw JSON on every call.
- `provides_pkg` and `version_str_for` consult the raw representation directly, bypassing the package-name cleanup performed in `provides`.

There are even two copies of the `ModuleOptions` fields, in `cpanfile.rs` and `engine.rs::Dep`.

**Why it's baggage.** The JSON layout came from cpanm, the artifact reader from Carmel, and the snapshot DTO from Carton. The file formats have become the in-memory API.

**Replace it.** Introduce a typed build record with normalized providers, source identity, archive hash, phase-specific prerequisites and artifact identity. Parse it once. Cache it by artifact identity.

Read META once during preparation and MYMETA once after configuration. Preserve the original metadata files for compatibility. Apply known distribution fixes in one normalization step.

Keep `SnapshotDist` as a serialization type and preserve `undef`, Perl version spelling and Carton's ordering.

**Payoff.** Approximately 100–180 lines, fewer file reads and allocations, consistent provider selection, and easier future store migrations.

**Tests and order.** Before changing graph resolution. Keep `xt/carmel/t/{bad_provides,lookup,provides_zero}.t`, `xt/cpanm/t/{mymeta,mymeta_yml,provides,pmfiles_pause_ignores}.t`, plus Rust snapshot round trips.

---

## 11. Use one requirement representation and merge policy

**Risk M · Effort M**

**What's there.** Copper has a perfectly serviceable parsed [`Requirement`](src/requirements.rs#L11). Most code immediately converts it back to a string.

- `Requirements` stores strings and reparses them in `try_add` and `accepts_module`.
- [`Prereqs::add`](src/meta.rs#L22) duplicates much of `Requirements::add`.
- `Dep` has `version` and `original_version`.
- `State::wanted` stores parsed requirements.
- `State::chosen` stores strings.
- `Resolver` merges requirements into a mutable root and separately tracks provenance for diagnostics.

The conflict policy varies by caller. `try_merge` fails without changing the value. `merge` ignores that failure, despite its comment promising to keep the stricter side. Some callers warn, some ignore a conflict, and others bail.

**Why it's baggage.** This is CPAN::Meta::Requirements' string-oriented API reproduced across several layers, with each original application preserving its own error conventions.

**Replace it.** Use one typed constraint set with provenance. Accept strings at parsing boundaries and produce strings at emission boundaries. A merge returns `Unchanged`, `Narrowed` or an explicit conflict.

Distinguish required edges from optional edges in the policy. Keep original spelling where needed for external formats.

Also share target parsing between `cpanfile_edit::parse_spec`, `engine::parse_module_args`, `cmd_inject` and `update_or_install`, while retaining the additional source forms accepted by cpanm.

**Payoff.** Approximately 80–150 lines. Removes repeated parsing and makes disagreement between engine and project resolution substantially harder.

**Tests and order.** Before a unified graph. Expand Rust requirement tests to cover merge-order independence and contradictory constraints. Preserve `xt/carmel/t/{global_merge,conflict,merge_config,subdep_clobbers_root}.t` and cpanm's version-range tests.

---

## 12. Remove compatibility modes and dead knobs from build execution

**Risk S–M · Effort M**

**What's there.** [`options.rs::Options`](src/options.rs#L22) is a large property bag shared by both the cpanm parser and the engine. It combines command selection, renderer settings, network behavior, build policy, artifact publication, installation destinations, feature selection and parser actions.

Examples worth cutting immediately:

- `prompt` is assigned but never read.
- `--lwp`, `--wget`, `--curl`, `--report-perl-version` and `--auto-cleanup` already do nothing.
- `--verify` travels through the engine merely to issue a warning.
- `Cmd::Look` enters the normal resolution/fetch path and then reports that it isn't supported.
- `Action::Help`, `Version` and `SelfUpgrade` have no reason to appear in engine configuration.
- `runner::run` still receives an unused `tmp_dir`.
- [`static_build`](src/engine.rs#L1730) enumerates test files even when `--notest` will make `test` immediately return.
- `--scandeps` maintains separate task-parent and scan-node structures inside every engine instance.

**Why it's baggage.** Supporting an option's syntax doesn't require representing it throughout the application.

**Replace it.**

- Keep cpanm's option parser, bundling, negation, aliases and `PERL_CPANM_OPT`.
- Resolve ignored flags and warnings in the adapter.
- Represent information, scanning, uninstall and building as different operations.
- Have scanning consume graph events.
- Pass a compact build policy into configure/build/test.
- Gate test discovery before walking `t/`.
- Isolate genuine cpanm quirks such as bundle POD parsing, toolchain minimums and Module::Install corrections in metadata or compatibility policy.

Don't silently remove `--look` from the surface. Either implement its expected shell action in the adapter after preparing the source, or preserve its existing unsupported result until that is done.

**Payoff.** Approximately 100–200 lines. Fewer impossible combinations of engine flags and less work on the default no-test path.

**Tests and order.** Incrementally alongside logging and destination separation. Drop `xt/cpanm/t/fatpack_runnable.t` as a fatpack test. `FATPACKED_TEST` has no meaning for the binary. Retain a small standalone executable smoke test. Collapse the LWP/curl/wget permutations in `mask_password.t` into parser acceptance tests and one real redaction test.

Keep `features.t`, `bundle.t`, `build_args.t`, `pureperl.t`, `test_only.t` and `exit_code.t`.

---

## 13. Stop generating and loading Carmel's runtime for native exec

**Risk M–L · Effort M**

**What's there.** [`App::dump_bootstrap`](src/carmel.rs#L1026) assembles module paths, executables, prerequisites, and an entire Perl data structure using hand-written quoting and formatting.

It writes both `MySetup.pm` and `MySetup.json`. [`Runner::new`](src/carmel.rs#L1766) requires the Perl file, generally reads the JSON, and calls `runtime_lib` to extract four embedded Perl modules.

`Runner::env` sets `PERL5LIB` and injects `-MCarmel::Setup` through `PERL5OPT`. [`Carmel::Runtime`](src/runtime/Carmel/Runtime.pm) then modifies `@INC` again and installs a module lookup hook.

Native `copper exec` pays for the whole thing.

**Why it's baggage.** Carmel needed to be usable as a Perl runtime library, including `use Carmel::Setup` and `use Carmel::Preload`. Those are legitimate Carmel features. Copper's native interface asks for an isolated execution environment.

**Replace it.** Generate a small native execution manifest containing ordered library directories, executable directories, the chosen Perl and enough provenance to detect stale state.

Use it directly for `exec` and `run`. Avoid regenerating unchanged state on no-op installs. Generate Carmel's Perl module and compatibility environment only for Carmel operations or when maintaining an existing Carmel project.

There is an important constraint here. **Simply deleting `PERL5OPT` and setting `PERL5LIB` would weaken isolation.** Perl's site libraries and inherited environment can expose modules outside the project. Preserve that isolation with a small embedded core-only startup shim where necessary, and test whether `FastINC` actually helps on large projects before abandoning it.

**Payoff.** Approximately 70–140 lines from the shared/native path, fewer writes and less Perl bootstrap work. Native execution should also have clearer semantics when a previous `local/` exists.

**Tests and order.** After typed project results. Keep all Carmel `preload*.t`, `mysetup.t`, `prove_lib.t`, `exec_path.t` and `rollout.t` tests on the compatibility path.

Use `xt/carmel/t/cold_start.t` as the starting point for native execution tests. Add system-site shadowing, inherited `PERL5LIB`, `perl -MModule`, XS loading, pinned Perl and execution after deployment.

---

## 14. Replace the two recursive resolvers and retry loop with one graph

**Risk L · Effort L**

This has the highest absolute architectural payoff and the worst payoff-to-risk ratio for a first change.

**What's there.** There are currently three related graph algorithms.

### Carmel's resolver

[`Resolver::recurse`](src/carmel.rs#L1664) recursively searches the store, merges constraints into a mutable root and invokes callbacks for found and missing dependencies.

[`App::try_install`](src/carmel.rs#L849) then:

```text
resolve
collect missing
build missing
forget repository
reload repository
resolve again
repeat until missing module names stop changing
```

`resolve_extra` duplicates the loop for test dependencies.

Comparing only missing module names is a poor progress criterion. It discards changes in constraints, selected distribution identity and failure reasons. The same root requirement set is also mutated across passes, making stale constraints from a previous selection difficult to reason about.

### The engine's resolver

[`State`](src/engine.rs#L149), `install_dep`, `install_module_inner` and `wait_for` implement another resolver through task ownership, recursive calls, scoped threads, mutexes, condition variables and cycle detection.

It maintains:

```text
modules, dists, done, waits, wanted, chosen
```

There is a separate background channel for configure dependencies and another layer of threads for speculative dependencies.

A late constraint can arrive while an earlier lookup is in flight. The stale-choice check depends on `chosen` already having been populated. Speculative dependencies also call the real `install_dep`, mutating global requirements even when dynamic configuration subsequently drops the edge.

### Runtime selection

[`store::runtime_closure_with`](src/store.rs#L745) reconstructs a provider map from the resulting artifacts and walks requirements again. It chooses the first provider encountered. Feature handling also depends on whether a node is first reached as a root or as another root's dependency.

The code already contains much of the information needed for these decisions earlier in the pipeline.

**Why it's baggage.** cpanm's unit of work is recursively installing a module. Carmel's unit of work is repeatedly discovering what artifacts are absent. Neither model makes a mutable, incrementally discovered distribution graph authoritative.

**Replace it.** Implement the graph described in the design document, with a few important refinements.

- One owner of dependency constraints, provider selection and artifact identity.
- One task per selected distribution identity.
- Edges retain phase, relationship, requesting distribution and required version.
- Stored metadata contributes edges immediately.
- META contributes provisional edges. MYMETA confirms or replaces them.
- Fetch and build workers return results to the graph owner.
- Late constraints invalidate only affected selections and their obsolete outgoing edges.
- A dependency cycle is represented explicitly. It doesn't become an unconditional `Satisfied` result.
- The runtime closure is a projection of selected edges.
- Test-only dependencies are an overlay on the locked graph.
- cpanm's direct-install semantics remain an explicit selection and publication policy.

I would **not** introduce a heavyweight general-purpose SAT solver at this stage. The real challenge is dependency discovery during execution, especially dynamic configuration. Copper needs deterministic incremental selection and explicit conflict handling first.

I also wouldn't force a complete solve before beginning downloads. That would sacrifice one of Copper's best optimizations.

**Payoff.** Potentially 300–600 lines net, although I would accept a line-count increase initially. The big gains are deterministic selection, bounded scheduling, fewer redundant builds, better errors and removal of the outer fixpoint loop.

**Tests and order.** Last major migration. First make the existing engine return selected nodes and edges. Compare them with Carmel's final resolved set in tests. Switch runtime selection, then locked installs, then ordinary installs, then updates and `test-deps`. Delete the legacy loops only after matching those results.

In `xt/carmel/t/global_merge.t`, preserve the assertion that only the desired version was built. Drop the assertion counting work directories as a proxy for engine passes. Replace `COPPER_SERIAL_ROOTS` dependence with deterministic fixtures that force different discovery orders.

Run the same fixtures at `-j1`, `-j2` and normal CPU parallelism.

---

## What I would deliberately leave alone

There is a temptation to equate every complicated subsystem with inherited baggage. These ones earn their keep.

| Subsystem | Recommendation |
|---|---|
| `static_install.rs` | Keep both pure-Perl and Makefile-plan backends. Measure them against real builds. |
| `index.rs` mmap table | Keep. It avoids repeatedly parsing the full CPAN index. |
| Native cpanfile parser and Perl fallback | Keep both. An unconditional Perl start consumes too much of a 40 ms no-op budget. |
| `pmfile.rs` native version extraction and lazy Perl fallback | Keep. Support arbitrary system Perls without requiring an extra installed CPAN distribution. |
| `runner.rs` pipe capture, process groups and signal forwarding | Keep. Simplify the API around them. |
| `store.rs` manifests and platform-aware file copies | Keep. They directly support fast materialization. |
| Real cpanm installation hooks | Keep behind the direct-install adapter. |
| Independent snapshot parser in `xt/lib` | Keep as a compatibility oracle. |
| Carmel runtime and Preload | Keep for Carmel users. |

One discrepancy worth resolving separately is the design document's claim that failed static installation falls back to a normal build. `Engine::static_build` currently returns failure, whereas the hybrid Makefile-plan path does fall back. I'd add a fixture covering that distinction before tightening the static heuristics.

## How I'd keep the suites green

### Phase 0 — Establish a trustworthy performance and behavior baseline

The existing [`xt/bench/run`](xt/bench/run) is useful, but it has two problems for this refactor.

- Its `noop` scenario is a module installation into an existing `-L` target. Its `carmel-warm` scenario removes the snapshot. Neither directly measures an unchanged native project installation.
- `best()` strips the failure marker from timings before comparing them. A fast failure can win the benchmark.

Fix those first. Also repair `COPPER_STATS` counters. Several counters declared in [`trace.rs`](src/trace.rs), including configure, build, installation and copy counters, have no increment sites in the current implementation.

Add these performance gates:

| Scenario | What must remain true |
|---|---|
| Cold store, cached downloads, Plack/Moose/Dancer2 | Approximately the current 1–2 second performance on the reference machine |
| Unchanged native project | Approximately 40 ms, no network, no builds, no unnecessary lock writes |
| Locked project with a very large unrelated store | Cost should track project size |
| Fresh project, warm store | No unnecessary downloads or builds |
| Cached and frozen deployment | Zero network attempts |
| `exec` | No new prerequisite Perl process before executing the requested program |
| Dynamic configuration | Speculation overlaps work without changing the final closure |

Use medians and tail measurements alongside the best runs. Compare the same Perl, host, download cache and compiler settings.

### Phase 1 — Remove implementation accidents

1. Fix permit ownership.
2. Convert the most brittle log-based tests to effect-based tests.
3. Introduce typed build requests and pin indexes.
4. Remove staging metadata and redundant temporary libraries.
5. Isolate dead compatibility flags.

### Phase 2 — Make the locked project authoritative

6. Introduce direct artifact lookup and explicit frozen semantics.
7. Normalize artifact records.
8. Return a reusable resolved project.
9. Make rollout and packaging consume that result.
10. Centralize source and offline policies.

### Phase 3 — Separate the applications

11. Introduce native project operations and eliminate global front-end state.
12. Separate reporters and compatibility execution environments.
13. Consolidate typed requirements and provenance.

### Phase 4 — Retire the competing resolvers

14. Introduce the incremental graph behind the existing interfaces, compare results, migrate consumers and remove the old loops.

Throughout, run `cargo test` and all three `xt/bin/prove` suites, including isolated `TEST_CLEAN=1` runs and the scratch-Perl tests that otherwise get skipped. Add invocation tests for both `copper cpanm|carmel|carton` and the corresponding symlink names.

I would reject any refactor that adds another runtime executable, requires a preinstalled CPAN module, makes ordinary locked installs depend on network availability, or consistently regresses cold builds without a concrete correctness justification.

## The three I'd do first

**1. Fix the parallel make deadlock.** A small change with an unusually large correctness payoff. It also makes the performance baseline more trustworthy.

**2. Replace the cpanm argv and synthetic 02packages bridge with typed requests.** This establishes the most important architectural boundary. It is localized, readily testable and makes practically every subsequent simplification easier.

**3. Delete staging for store builds.** Copper already has the faster implementation. Finish the transition, remove the old model and stop writing metadata to a directory that will immediately be deleted.

After those three, I would tackle the dedicated locked-install path. That is where Copper can become substantially simpler and faster at the same time.

The eventual goal is that an unchanged `copper install` reads the project, opens exactly the artifacts named by its lock, validates them and exits. **It shouldn't need to know that cpanm ever existed.**