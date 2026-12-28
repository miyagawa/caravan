# Plan: the engine and the project after the front ends

Written against master at 93681c7. Line numbers refer to that commit.

## Why now

The engine (`src/engine.rs`) was written to be cpanm, cpm, Carton and Carmel at once. Those front ends are aliases now (`src/alias.rs`): each turns its arguments into a main-CLI command line. Only two callers build an engine: a project's builder (`App::engine_options`, `src/project.rs`) and `caravan lib install` / `caravan lib look` (`src/lib_install.rs`). `caravan tool install` and script environments run the project CLI (`script::install_quietly`), so they use the project builder. Both build into the artifact repository and install from it afterwards. The engine still carries the other way of working, cpanm's: install each dist into a lib as it's built and ask the lib what's there.

## What the survey found

Sizes (`src/`, 45,802 lines in 55 files):

| File | Lines |
|---|---|
| `engine.rs` | 4,978 |
| `project.rs` | 3,780 |
| `store.rs` | 2,154 |
| `main.rs` | 2,006 |
| `resolve/picker.rs` | 1,754 |
| `http.rs` | 1,577 |
| `resolve.rs` | 1,547 |

`engine.rs` is one `impl Engine` of about 3,500 lines. `project.rs` is one `impl App` of about 2,500 lines, with six submodules already split off.

### `Options` (`src/options.rs`): 44 fields, 2 constructors

Set to the same value by both constructors, or by neither:

| Field | Value | What reads it |
|---|---|---|
| `store_install` | `true` in both | 8 reads; every `!store_install` branch is dead |
| `no_staging` | never set; the engine derives `true` from `store_install` | 11 reads; every `!no_staging` branch is dead |
| `pod2man` | `false` in both | 5 reads: man pages in a build, `man_pages` in install.json, `has_wanted_man_pages` |
| `local_lib` | `Some` in both | `bootstrap_local_lib`'s fallbacks (`PERL_LOCAL_LIB_ROOT`, the site library, `~/perl5` and cpanm's warning) never run |
| `artifact_repo` | `Some` after `Engine::with_picker` | 14 reads, each with a `None` arm |
| `verify` | never set | a warning for cpanm's `--verify` |
| `cpanmetadb` | never set | the default URL, cloned into the Picker |
| `metacpan` | set by one unit test | a Picker source order nothing asks for |
| `argv` | set beside `targets`, which always wins | `Target::parse` (the front ends' grammar) |
| `scandeps` + `scan_requirements`, `cmd` | lib only | fine: `caravan lib install --dry-run`, `caravan lib look` |

With those constants, this is dead in the engine:

- the install step: `Engine::install`, the `make install` / `./Build install` after each build, the static install into the lib, `install_meta` and `meta_root` (cpanm's `.meta` records in the lib), `install_lock` around them, the file-clash note (`store::note_installed`) per build;
- the prebuilt rollout into the staging lib (`prebuilt_done`);
- "what's installed decides": `unsatisfied_deps` (CPAN::Meta::Check over the lib) in `deps_finish`, `local_versions` and the "installed / upgraded from / downgraded / reinstalled" wording, the "N distributions installed" summary, `Done::Installed` and `Done::Prebuilt { into_lib: true }` in `event.rs`;
- `bootstrap_local_lib`'s three fallbacks and `access_w`, `installdirs`;
- `has_wanted_man_pages`, `static_install::manify` from the engine, the `adds_man` import rule;
- `global_merge()` (always true) and the per-requirer resolution it guards against.

Five more fields are "the caller is a project" spelled five ways (`no_summary`, `fetch_failures_explained`, `quiet_satisfied_targets`, `pin_configure_deps`, `strict_pins_no_dev`): always set together by `App::engine_options`, never by `lib_install`.

### `project.rs`

Three clusters of `impl App` methods and free functions have nothing to do with resolving and are read on their own:

- the copy into `local/` (rollout mark and owner, `rollout_into`, the scratch directories, `swap_rollout`, `recover_rollouts`, kept and foreign files): about 430 lines;
- `caravan package` (`cmd_package`, `check_vendor_cache`, the 02packages writer): about 230 lines;
- the errors that explain a failed resolve (`explain_missing`, `looked_in`, `lookup_failure`, the frozen and perl-ceiling explanations): about 300 lines.

### Smaller things

- `#[allow(dead_code)]`: one module-wide in `help.rs` (structs that exist to describe arguments for the help), the rest are per-OS.
- 5 `#[allow(clippy::too_many_arguments)]`, 4 of them in the engine.
- No unused crate.

## What changes

1. **The engine builds; it doesn't install.** Remove the install-into-a-lib mode and everything only it reached (the list above). `Options` loses `store_install`, `no_staging`, `pod2man`, `verify`, `cpanmetadb`, `metacpan`, `argv`; `artifact_repo` stays optional for the caller (None: the perl's default repository) but the engine holds a path; `local_lib` becomes the staging lib's path, not an option. `Done` loses `Installed` and the `into_lib` flag.
2. **One flag for "a project's builder".** `no_summary`, `fetch_failures_explained`, `quiet_satisfied_targets`, `pin_configure_deps` and `strict_pins_no_dev` become `Options::project`.
3. **Split `engine.rs` by job.** The state machine (tasks, release, dependencies, the build's stages) stays. Out go: `engine/git.rs` (git sources), `engine/fetch.rs` (downloads, the download cache, vendor/cache archives), `engine/steps.rs` (the commands a build runs: environment, configure, make, test, the install command), `engine/workdir.rs` (work directories and per-dist logs).
4. **Split `project.rs` by job.** `project/rollout.rs`, `project/package.rs`, `project/explain.rs`.
5. **Split `store.rs` by job** (added while working: the same shape as the two above). The artifact repository stays; `store/rollout.rs` takes the install into a lib (`Layout`, the ExtUtils::Install copy, file clashes) and `store/relink.rs` the rewriting of paths baked into built files.
6. **One default for the configure timeout** (added while working). `Settings::timeouts` answered cpanm's 60s and `Options::timeouts` replaced it with 300, from when the front ends kept cpanm's. `Timeouts::default` says 300. This one is a fix, not only a move: `CARAVAN_TRACE` reported the default as 60, and the man pages named `--configure-timeout (front ends)`, an option the aliases refuse.

Each is a commit (or a few) that builds, passes clippy with `-D warnings`, the unit tests and the adjacent integration tests. No command, output, exit code, file or snapshot byte changes: the removed branches can't be reached from any command line, and the moves are moves.

DESIGN.md's module map and its engine sections follow each commit.

## Considered, and left

- **Splitting the build state machine out of `engine.rs`** (`build_start` to `build_done`, about 500 lines). It's the best seam left, but the `lock-test-deps` work is changing `build_deps`'s phases there now. Later.
- **Moving `App`'s snapshot pin keeping** (`keep_core_pins`, `keep_test_pins`, `keep_other_platform_pins`, about 150 lines) to `project/pins.rs`. Same reason.
- **Moving `list` / `tree` / `show` / `look`** to `project/inspect.rs`: `caravan show` is being replaced by `caravan info`. Later.
- **`main.rs`** (2,006 lines: clap definitions and dispatch). Both pieces of work in flight change its flags; a split now is a conflict for no gain in the code.
- **`help.rs`'s `#![allow(dead_code)]`.** The structs there are read by clap's derive only. Replacing the allow with per-struct ones is noise.
- **The Picker's mirror path** (`mirrors`, `mirror_only`, `mirror_first`, `offline`, used without indexes). `--cached` and a cpanfile-less default still take it. Folding it into `IndexSet` would be the next simplification, but it changes which requests a run makes; not a refactoring.
- **`metadb_newest_first`** differs between the two callers (lib: newest; project: oldest on a MetaDB version tie). One value would be simpler and is a behaviour change: listed as a proposal.
- **`Verbosity` and the `Cpanm` renderer's name.** It renders the main CLI's `-v`/`-vv`; a rename touches `event.rs` and the docs for no change in structure.
