# Plan: front ends become thin migration aliases

Status: proposal, for review, updated with the user's answers (section "Decisions" at the end). Written against master at 9b571f0. Line numbers refer to that commit.

## Decision

The compatibility layer (`caravan cpanm`, `caravan cpm`, `caravan carton`, `caravan carmel` as exact-parity reimplementations) has done its job: the upstream test suites ran Caravan's engine against hundreds of real cases. Before release, the reimplementation goes:

- Every existing test suite (`tests/cpanm`, `tests/cpm`, `tests/carton`, `tests/carmel`, and the Carmel-driven tests in `tests/caravan`) is migrated to Caravan's main CLI, keeping its coverage. A test is dropped only when its subject has no main-CLI meaning: an option-parser quirk, an exact upstream exit status or wording, a perl Caravan refuses. A test whose capability the main CLI lacks is a **gap**, not a drop.
- The front ends stay as **thin aliases** for a few common commands, translated onto main-CLI calls. Best effort, no parity: exit status is 0 or non-zero, wording is Caravan's.
- An unsupported option or command fails with a message that names the main-CLI equivalent, where there is one.
- The main CLI is the interface. Migration from the old tools is documented.

## 1. The aliases

### What each alias keeps

| Alias | Kept | Translation |
|---|---|---|
| `cpanm` | `Mod`, `Mod@ver`, `Mod~"range"`, path/URL/tarball/dir targets, `-l DIR`, `-L DIR`, `--installdeps .`, `-n`/`--notest`, `--mirror URL`, `--mirror-only`, `-v`, `-q`, `-f`, `-h`, `-V` | `caravan lib install -t [-l\|-L DIR] [-i URL \| --default-index URL] [-vv\|-q] [--reinstall] TARGET...` (tests run, as cpanm runs them; `-n` leaves out `-t`); `--installdeps .` → `caravan install --test` in the cpanfile's project, `-L local --installdeps .` → `caravan install --test --local` |
| `cpm` | `install` with `-L DIR`, `-g`, `--cpanfile FILE`, `-w N`, `--test`, `--mirror URL` | modules → `caravan lib install -L DIR` (default `local`) or site with `-g`; no modules → `caravan install --local [--cpanfile FILE]`; `-w N` → `-j N`, `--test` → `-t`, `--mirror` → `-i URL` |
| `carton` | `install`, `install --deployment`, `exec`, `list`, `tree` | `caravan install --local`, `caravan install --frozen --local`, `caravan exec --`, `caravan list`, `caravan tree` |
| `carmel` | `install`, `exec`, `rollout` | `caravan install`, `caravan exec --`, `caravan install --frozen --local` |

`cpanm --installdeps .` and a bare `cpm install` need a cpanfile. Without one the alias fails: `caravan cpanm: --installdeps needs a cpanfile; write one listing the dependencies, then run caravan install`. There is no META, MYMETA or Makefile.PL fallback, and no installing a checkout's dependencies into site perl or an arbitrary `-L DIR`: `--installdeps` with `-L DIR` other than the project's `local` or with `-l` fails naming `caravan install --local`.

Shape: one `src/alias.rs` that turns argv into main-CLI argv and re-enters the main CLI's dispatch, with one table of removed options and their messages. Estimated 220-300 lines in all: cpanm 90-120 (bundled short flags like `-nL`), cpm 50-70, carton 40-50, carmel 30-40, argv[0] detection 10. Exit codes become the main CLI's.

An unsupported option prints, and exits 2:

```
caravan cpanm: --scandeps isn't supported. Use `caravan tree` in a project.
caravan carton: `carton bundle` isn't supported. Use `caravan package`.
caravan cpm: --resolver isn't supported. Use `-i URL` or `--default-index URL`.
```

With no equivalent it says so: `caravan cpanm: --interactive isn't supported; distroprefs can answer a dist's prompts`.

### Every option and command today, and its fate

KEEP = in the alias. GO → X = removed, the message names X.

**cpanm** (parser `src/options.rs:272-523`, driver `src/cpanm.rs:31-79`; `PERL_CPANM_OPT` prepended at `options.rs:311-319`)

| Option | Fate |
|---|---|
| targets: `Mod`, `Mod@ver`, `Mod~range`, PAUSE path, URL, tarball, dir, git URL | KEEP → `caravan lib install TARGET`, spelled as the main CLI's (`Mod~range` → `'Mod>=...'`, PAUSE path → `dist:`, a path → `./path`, `URL.git@ref` → `git+URL#ref`) |
| `-l`, `-L` | KEEP → same flags on `caravan lib install` |
| `--installdeps .` | KEEP → `caravan install --test` (`--local` with `-L local`); needs a cpanfile |
| `-n` / `--notest` | KEEP: drops the `-t` the alias adds |
| `--mirror URL`, `--mirror-only`, `-M`/`--from` | KEEP `--mirror` → `-i URL`; `--mirror-only`/`--from` → `--default-index URL` |
| `-v`, `-q` | KEEP → `-vv`, `-q` |
| `-f` | KEEP → `--reinstall`, plus `-f` when tests run |
| `-U` | GO → `caravan lib uninstall [-l DIR] MOD` |
| `--reinstall`, `--skip-installed` | GO → `caravan lib install --reinstall`; skip-installed is the default |
| `--skip-satisfied` | GO → none (declined) |
| `--info`, `--scandeps`, `--format`, `--showdeps` | GO → `caravan tree`/`caravan show` in a project; outside, `caravan lib install --dry-run [-v]` (G3) |
| `--look` | GO → `caravan lib look MOD` (a fresh unpack); in a project, `caravan look MOD` opens the pinned build |
| `--self-upgrade` | GO (already refused) |
| `--interactive` | GO → none (declined; distroprefs answer prompts) |
| `-S`/`--sudo` | GO → `sudo caravan lib install`, or `-l` |
| `--with-recommends`/`--with-suggests`/`--with-feature`/`--with-all-features` (+`--without-`) | GO → `--with-recommends`, `--with-suggests`, `--feature`, `--all-features` |
| `--with-develop`, `--with-configure`, `--cpanfile` | GO → `caravan install --with-develop`, `--cpanfile FILE`; configure/build requirements of a cpanfile stay out by design |
| `--configure-args`/`--build-args`/`--test-args`/`--install-args` | GO → distroprefs, cpanfile `configure_args` |
| `--*-timeout` | GO → `CARAVAN_*_TIMEOUT` |
| `--pp` | GO → `--pure-perl` |
| `--dev` | GO → `caravan lib install --dev` (G2) |
| `--metacpan`, `--cpanmetadb`, `--mirror-index`, `--cascade-search` | GO → none (`-i DIR` takes an index dir) |
| `--save-dists` | GO → `caravan package` (project) |
| `--test-only` | GO → `caravan test-deps` (project); none outside (declined) |
| `--man-pages` | GO → none (declined) |
| `--uninst-shadows`, `--exclude-vendor`, `--skip-configure`, `--self-contained` | GO → none / `-L` |
| `--static-install`/`--no-static-install` | GO → `CARAVAN_DISABLE=static` |
| `--verify`, `--auto-cleanup`, `--prompt`, `--lwp`, `--wget`, `--curl`, `--report-perl-version`, `-i` | GO (no-ops today) |
| `--perl`, `-j`, `--cooldown*` (Caravan additions) | GO → same flags on `caravan lib install` |
| stdin targets (`cpan-outdated -p \| cpanm`) | KEEP (6 lines) |
| `PERL_CPANM_OPT` | KEEP, through the same translator, so an unsupported option in it errors |
| `PERL_CPANM_HOME` | GO → `CARAVAN_HOME` |
| implicit active local::lib, `~/perl5` fallback | GO → `-l "$PERL_LOCAL_LIB_ROOT"`; caravan lib refuses an unwritable site lib with advice |

**cpm** (`src/cpm.rs`: dispatch 21-43, install 45-301, `OPTIONS` 430-490, getopt 505-625)

| Option | Fate |
|---|---|
| `install Mod...`, `-L`, `-g`, `-w`, `--test`, `--mirror`, `--cpanfile` | KEEP, as above |
| no-argument `install` | KEEP → `caravan install --local [--cpanfile FILE]`; needs a cpanfile. cpm.yml, META and Makefile.PL GO → none (write a cpanfile) |
| `-v`, `--reinstall`, `--pp`, `--feature`, `--show-build-log-on-failure`, `--use-install-command` | GO → `-v`, `--reinstall`, `--pure-perl`, `--feature`, `--show-logs`, `--use-install-command` |
| `--mirror-only` | GO → `--default-index URL` |
| `--dev`, `Mod@dev` | GO → `caravan lib install --dev` (G2) |
| `-r`/`--resolver` (02packages, metadb, metacpan, Fixed, snapshot), `--(no-)default-resolvers`, `--snapshot` | GO → `-i`/`--default-index` for 02packages and index dirs; snapshot → `caravan install`; metadb → none (declined) |
| `--target-perl` | GO → none (`--perl 5.x` installs for a real perl) |
| `--cpmfile`, `--metafile`, `--final-install`, `--man-pages`, `--(no-)static-install`, timeouts, phase/relationship flags, `--progress`, `--color`, `--experimental-config` | GO → none / `caravan install --with-test --with-develop` / `CARAVAN_DISABLE=static` / `CARAVAN_*_TIMEOUT` |
| `--home`, `--prebuilt`, `--retry`, `--show-progress`, `--exclude-vendor`, `--report-perl-version`, `--http-backend` | GO (no-ops today) |
| `install -` (stdin) | GO → `xargs` |

**Carton** (`src/carton.rs`: main 60-113, parse 125-149, run 201-276)

| Command / option | Fate |
|---|---|
| `install`, `install --deployment`, `exec`/`run`, `list`, `tree`, `help`, `version` | KEEP |
| `install --cached` | GO → `caravan install --cached --local` |
| `install --path`/`-p`, `PERL_CARTON_PATH` | GO → none, by design (one `local/` per project); the message names `caravan install --local` |
| `install --without PHASES,FEATURES` | GO → `caravan install --local` copies runtime only; `--feature`/`--no-features` |
| `--cpanfile`, `PERL_CARTON_CPANFILE` | GO → `--cpanfile FILE` |
| `PERL_CARTON_MIRROR` | GO → `-i URL` / `CARAVAN_INDEX` |
| `list --distfile` | GO → none |
| `check` | GO → `caravan install --frozen` fails when the snapshot doesn't satisfy the cpanfile |
| `update [MOD]`, `show MOD`, `bundle` | GO → `caravan update`, `caravan show`, `caravan package` |
| `fatpack`, `exec -Ilib` | GO (already refused) |

**Carmel** (`src/carmel.rs:8-50`, `project::command` `src/project.rs:473-498`)

| Command | Fate |
|---|---|
| `install`, `install --frozen`, `exec`, `rollout`, `help`, `version` | KEEP |
| `run` | GO → `caravan exec` / `caravan run` |
| `update`, `list`, `tree`, `show`/`info`, `package`, `diff`, `difftool A B` | GO → `caravan update`, `list`, `tree`, `show`, `package`, `diff`, `diff A B` |
| `reinstall [MOD]` | GO → none (declined); `caravan lib install --reinstall` outside a project |
| `env`, `export` | GO → none (declined); `caravan exec -- env` |
| `look` | GO → `caravan look MOD` (the same: a shell in the pinned build's directory) |
| `find`, `index`, `inject`, `pin` | GO → none (`pin` is already deprecated) |
| `.carmel/MySetup.pm`, `Carmel::Preload`, `PERL_CARMEL_PATH` | GO: `carmel exec` becomes `caravan exec`, which reads `.caravan/env.json` |
| `PERL_CARMEL_CPANFILE` | stays (the main CLI reads it, `src/project_state.rs:60-63`) |

## 2. Capabilities only the front ends have

What the front ends can do that the main CLI can't, ranked by how many ported tests they block. None of the remaining gaps blocks removal: the one common capability, `--installdeps .`, maps to `caravan install`.

| Gap | Front-end form | Main CLI today | Proposal | Size | How common | Tests blocked |
|---|---|---|---|---|---|---|
| G3 (filled) | `--showdeps`, `--scandeps`, `--info` for a module outside a project | `caravan lib install --dry-run [-v]`: the plan as a tree of dists, with `-v` each one's requirements and phases | — | ~140 | Low; useful in debugging | 2 whole (cpanm mymeta_yml, scandeps_dists) + 7 blocks (backpan_search, dev_release, prereq_cycle, showdeps_configure_fails, features, installdeps_release_cpanfile, mirror) |
| G2 (filled) | `cpanm --dev`, cpm `--dev`/`Mod@dev` | `caravan lib install --dev` | — | ~10 | Low-medium | 1 whole (cpm 20_dev lib half) + 3 blocks (cpanm backpan_search, dev_release, use_unsafe_inc) |
| G17 (filled) | `cpanm --look`, `carmel look` | `caravan lib look MOD` (fresh unpack under `~/.caravan/work/`, `--dev`, `--perl`, `-i`), `caravan look MOD` (the pinned build's directory) | — | ~120 | Low | 0 (no ported test runs a look) |
| G14 | `carton install --path`/`PERL_CARTON_PATH` | refused by design (one `local/`) | Declined | — | Low | 0 whole (steps of carton bundle_cpanfile, carton_issues) |
| G15 | `carton check` | `caravan install --frozen` fails when unsatisfied, but installs | Optional `caravan install --check`; recommend not | S, ~30 | Low | 0 (check.t covered by frozen_mismatch.t) |
| G16 | `lib install --cpanfile`, `--target-perl`, every build of a module (`carmel find`) | none | Not needed; drop those steps | — | Rare | 0 whole (single steps) |

Covered already, no gap: installing into any dir, site or active local::lib (`caravan lib install [-l|-L]`); tarball, URL, directory and git targets (git works through `Engine::git_clone`, but `lib install --help` doesn't say so: add a test and a help line); `-U` (`caravan lib uninstall`); `--reinstall`; `--mirror`/`--from`/`--mirror-only` (`-i`, `--default-index`); `carton bundle`/`install --cached`/`update`/`show` (`caravan package`, `install --cached`, `update`, `show`); carmel `diff`/`package`/`list`/`tree`; configure/build args (distroprefs, cpanfile `configure_args`); `--no-static-install` (`CARAVAN_DISABLE=static`); `--self-upgrade`, `fatpack` (already refused); `cpm.yml` (convert to a cpanfile; note in the migration guide).

**Filled in stage 3:** G3 and G2, whose 3 tests and 10 blocks are now in tests/caravan/t/lib_install_dry_run.t and lib_install_dev.t, and G17 (`look`, tests/caravan/t/look.t), which the first gap analysis missed. `caravan lib install` also takes `'Foo>=1.0,<2'` targets now, as its help said: they reached the engine without the `~` it reads a range after.

One behaviour differs from cpanm's in the migrated backpan_search block: two dists in cpanmetadb's history have Moose::Util::TypeConstraints 2.0402 (Moose and Crixa), and `caravan lib` takes the newer line, as cpm does (`metadb_newest_first`), where cpanm takes the older. The block now asks for an unambiguous range.

**Declined by the user, not to be added; their tests are drops:**
- `cpanm --installdeps .` / bare `cpm install` without a cpanfile: META, MYMETA or Makefile.PL as the dependency list, and installing a checkout's dependencies into site perl or an arbitrary lib. `--installdeps .` maps to `caravan install`, which requires a cpanfile. Drops cpm 19_buildfile, 19_metafile and cpanm installdeps-notest.
- `--interactive` (cpanm interactive_build_test, interactive_configure), `--test-only` outside a project (test_only), `--man-pages` (manpages), `--uninst-shadows` (make_uninst), `--exclude-vendor` (exclude-vendor), the MetaDB resolver (cpm 46_resolver_metadb).
- `carmel exec`'s `.carmel/MySetup.pm` and `Carmel::Preload` (carmel preload, preload_exact).
- `--skip-satisfied` (G4: cpanm skip_satisfied's range steps, one step of cpm 23_same_module); recommends/suggests and `--no-feature` on `caravan install` (G10: cpm 27_top_level, the `--with-develop`/`--without-*` blocks of cpanm features and recommends); `caravan install --reinstall` (G6: carmel reinstall); `caravan env [--export]` (G8: no test).
- `carton install --path` / `PERL_CARTON_PATH`.

## 3. Code to delete or simplify (stage 5)

Nothing here is deleted before stage 5. Ranges are at 9b571f0.

### Delete outright (≈3,450 lines; net ≈3,200 after the alias code)

| File / range | Lines |
|---|---|
| `src/cpm.rs:1-750` | 750 |
| `src/event/cpm.rs:1-617` and the process-wide `event::cpm::mode()` (22 call sites in event, log, engine, lib_install, resolve, perls, store) | 617 |
| `src/carton.rs:1-392` | 392 |
| `src/engine/uninstall.rs:1-191` (cpanm `-U`; `caravan lib uninstall` is `libs.rs:513+`), plus `engine.rs:920-926` | 191 |
| `src/cpmfile.rs:1-152` | 152 |
| `src/runtime/Carmel.pm`, `Carmel/Setup.pm`, `Carmel/Runtime.pm`, `Carmel/Preload.pm`, and `CARMEL_RUNTIME` (`project/exec.rs:440-446`) | 166 |
| `src/front.rs:1-96` (`Front`, `set_process`, `process()`, read in `perls.rs` 232/458/476/602/616 and `cpanfile.rs:176`) | 96 |
| `src/cpanm.rs:1-79`, `src/carmel.rs:1-67` (replaced by `alias.rs`) | 146 |
| `src/options.rs`: cpanm parser 272-523, `maybe_abs` 240-245, `targets_from` 254-258, tests 525-582 (keep `mirror_url`, `expand_tilde`) | ~320 |
| `src/resolve/picker.rs`: `Lookup::parse`, `BadResolver`, `normalize_mirror` 58-146; `MetaDBAt`/`Fixed`/`IndexFile` arms ~1106-1145; resolver tests ~1894-1925 | ~160 |
| `src/help.rs:636-758` front-end pages (→ ~30 lines of alias pages) | 123 |
| `src/project.rs`: `dump_bootstrap` 2897-2971, `cmd_inject` 2622-2650, `cmd_reinstall` 2652-2667, `cmd_find`, `cmd_index`, `cmd_version`, `cmd_help`, `cmd_rollout_args`, `command()` 473-498 | ~170 |
| `src/project/exec.rs:66-101` Carmel `Runner::new` branch; `Runner::print_env` 234-244 (carmel env); `src/project/diff.rs:6-23` `cmd_diff_carmel`/`cmd_difftool` | 54 |
| `src/engine.rs`: `dump_scandeps`'s tree, dists and json formats (the plan format and the scan nodes stay for `lib install --dry-run`); showdeps; `Cmd::Info` 1393-1396; `options::Action` (`Cmd::Look` stays for `caravan lib look`; `cmd_look` stays for `caravan look`) | ~80 |

### Simplify (≈1,600-1,950 lines)

| Where | Est. | What |
|---|---|---|
| `src/project.rs` | 350-450 | 86 front-end branches: `App.front`/`App.carton`, `carton_cpan_fallback` 1006-1011, `front_end_mirrors` 1203-1214, `mirror`/`mirror_only` 1177-1201, `say_or_print`, `prog`, Carmel/Carton messages in `cmd_install`, `cmd_update`, `update_or_install` 2031-2199, `update_dependencies` 2246-2335, `resolve_and_build` 2461-2550, `rollout_into` 3154/3180/3219, `cmd_package` output 3326-3392 |
| `src/engine.rs` | 300-450 | The non-staging install path only `caravan cpanm` takes (projects set `artifact_repo`, lib sets `store_install`): `install()` 3761-3766, the static-build install tail 3135-3147, `note_installed`, `install_meta`'s sudo, `bootstrap_local_lib`'s implicit local::lib 812-841, `entering`/`cpanm_log` 690-716, showdeps 2800-2815, test-only, `save_dists`, sudo/uninstall-shadows in `run_install` 3777-3782 (`run_install` stays for `--use-install-command`), `verify` 560-566. Needs a careful pass: `run_header` and `failure_message` read these fields |
| `src/options.rs` struct 6-238 | ~120 | Drop `action`, `test_only`, `sudo`, `interactive`, `mirror_index` (keep as internal), `cpanmetadb`, `uninstall_shadows`, `showdeps`, `save_dists`, `skip_configure`, `verify`, `metacpan`, `build_args`, `exclude_vendor`, `auto_cleanup`, `cpanm_log`, `resolvers`, `default_resolvers`, `target_perl`, `Ui::Compat`; keep `dev_release` (G2), `cmd` (Look), `scandeps`, `scan_requirements` and `format` (G3: `format` holds only "plan"); `installdeps`/`with_develop`/`cpanfile_path` only if `caravan install` still reads them |
| `src/lib_install.rs` | ~150 | cpm `-g` implicit install base 184-218, resolver parse 121-136, cpm output 307-316/405-418, cpm-only `InstallExtra` fields 66-105 |
| `src/log.rs` | ~90 | cpanm-reporter block buffering: `Blocks`, `set_block`, `flush_blocks_on_signal` 55-98, `in_blocks`/`end_block`/`flush_blocks` 104-146, block-aware write 154-176, `LogStream.block` 262-285 |
| `src/event.rs` | ~80 | `Ui::Compat`, front-end arms of `sink`/`report` 414-442, `report_text` 528-536 (the `Cpanm` sink stays: it renders the main CLI's `-v`/`-vv`) |
| `src/main.rs` | ~70 | `Command::Cpanm/Carmel/Cpm/Carton` 233-256 → one hidden alias entry; prog dispatch 1415-1421; front-end branches of `takes_cooldown`/`checks_cooldown`/`takes_indexes` 851-918 |
| `src/resolve/picker.rs` | ~40 | `mirror_first`/`Preferred` (Carton/Carmel cpanfile mirror). Cascade search **stays**: `project.rs:1348` sets it for snapshot installs |
| `runner.rs`, `resolve.rs`, `perls.rs`, `project/exec.rs` | ~55 | `Spec.interactive`/stdin; `Front` parameters; cpanm's `AUTO_INSTALL` toggle |

Engine options the main CLI still needs: projects use `notest`, `force`, `skip_installed`, `keep_satisfying_targets`, `indexes`, `mirror_index` (internal, `project.rs:1343`), `strict_pins_no_dev`, `offline`, `cascade_search`, `artifact_repo`, `pure_perl`, `pin_configure_deps`, `rebuild`, `no_summary`, `fetch_failures_explained`, `verbose`, `store_install`, `prefs_*`, `settings`, `jobs`. `caravan lib` uses `local_lib`, `final_lib`, `store_install`, `self_contained`, `rebuild`, `install_types`, `features`, `perl`, `replace_compiled`, `quiet`, `metadb_newest_first`, `static_install`. `caravan tool` goes through the project `App` and needs nothing more. Check whether a cpanfile's `dev => 1` reaches `dev_modules` in projects before removing it.

Net: the Rust source shrinks by about 4,800-5,100 of 44,868 lines (~11%).

## 4. Tests

Every ported test maps to a main-CLI form. Notation: D = a temp lib; "lib" = `caravan lib install -L D`; "project" = a temp dir with a cpanfile, `caravan install [--local]`. Each build.log wording check becomes an effect check (a file in D or `local/`, an `install.json` name/version/provides, a snapshot entry via `Caravan::Test::Snapshot`, exit 0 or non-zero). Where a test must see which step ran, it reads `-v` output or Caravan's own build log, which Caravan's suite may assert.

Status: **M** migratable today, **B** blocked by a gap, **C** already covered by a tests/caravan/t file (merge any assertion it lacks, then remove), **A** stays as an alias test, **D** dropped.

### tests/cpanm/t (85): M 64, C 2, A 3, D 16

M (64), all to `caravan lib install` unless noted:
- PAUSE paths and targets: author_dir + dist_args (merge), blib_install, github_tar, zip_root, module_version, config_deps (git URL), bundle (Bundle:: CONTENTS; a smaller bundle).
- Versions and ranges: module_args_exact_at, module_args_range, vstring_pkg, exact_reinstall (`@ver`, `--reinstall`, no downgrade), local_versions (`-l`), conflict-deps, makemaker_build_requires, version_range, version_packages, skip_installed (site lib twice, then `--reinstall`), skip_satisfied (its range steps need G4).
- Dist quirks and metadata: meta, provides, pmfiles_pause_ignores, mymeta, no_meta, mb_eumm (`-v`), mb_no_configure, prereq_cycle, prereq_undef, perl_recommends, perl-requires, deprecated, dupe, module_build_dists, stdin_dup, interactive_build, non_interactive_test (`-t`), test_more (`-t`), test_site_harness (`-t`), bailout (`-t`), static_install (`-v`, `-t`), use_unsafe_inc (`-t`, PAUSE paths), pureperl (`--pure-perl`), features (`--feature`, `--all-features`), recommends (`--with-recommends`/`--with-suggests`).
- Libs and site: local_lib_skip, self-contained, core_contained and core_new (old perls only), uninstall and uninstall_record (`caravan lib uninstall [-l D]`).
- Indexes and mirrors: mirror-index and module_args_exact_at (`-i REPO`: xt/mirror.txt becomes `REPO/modules/02packages.details.txt.gz`), cascade_search (index, then CPAN for a module the index lacks; invert its `>=0.03` case, which now fails by the first-index rule), backpan_search, mirror (`--default-index`), mask_password (`--default-index http://user:pw@...`; drop the `--no-lwp/curl/wget` cases), dev_release (default refusal).
- Projects: cpanfile (`--cpanfile`; its `--with-configure` block is dropped, since cpanfile configure requirements stay out by design), cpanfile_dist, cpanfile_pin, cpanfile_url_relative, installdeps_release_cpanfile (tarball's cpanfile ignored via lib; directory case via project), build_args (cpanfile `configure_args`), save_dists (`caravan add` + `caravan package`), showdeps_configure_fails (configure failure is non-zero).
- 11 of these have one block covered by a stage 3 test or dropped: backpan_search, dev_release, use_unsafe_inc (G2, lib_install_dev.t); prereq_cycle, showdeps_configure_fails, mirror, installdeps_release_cpanfile (G3, lib_install_dry_run.t; backpan_search's and dev_release's `--info` blocks too); features and recommends (`--without-feature`, `--with-develop`, `--without-recommends`: dropped, G10 declined); cpanfile (`--with-configure`, dropped); static_install's `--no-static-install` block (→ `CARAVAN_DISABLE=static`, no gap).
- To verify while migrating: git URLs as `lib install` targets, the no-downgrade rule (exact_reinstall), uninstall's shared-bin rule.

C (2): mymeta_yml and scandeps_dists (lib_install_dry_run.t). skip_satisfied is counted as M: its steps that need `--skip-satisfied` (G4, declined) are dropped.

A (3), on `caravan cpanm` with wording checks swapped for effects: local_lib_space (`-L "my lib"`, plus a main-CLI twin), force_msg (`-f`), installdeps_perl_too_new (`--installdeps .`; its `run_L` becomes `-L local`, the only lib `--installdeps` accepts). Plus one new smoke test for `Mod@ver`, `Mod~range`, `-l`, `--mirror --mirror-only`, `-q`/`-v`, and the default test run with `-n` turning it off.

D (16):
- build_no_mymeta: runs only on perl 5.10.1, which Caravan refuses.
- mymeta_sig: `plan skip_all`, never runs.
- exit_code: cpanm's usage and unknown-option exit statuses and Getopt wording.
- no_mkdir_version: `--version` with `-l` creating no dir.
- fatpack_runnable: cpanm's fatpack env.
- local_lib_multi, local_lib_shell_first: the shell's active local::lib stack. The main CLI ignores `PERL5LIB`/`PERL_LOCAL_LIB_ROOT` by design.
- sudo_meta: `--sudo`; the main CLI refuses an unwritable site lib and names `-l`.
- uninstall_ask: `-U`'s prompt; `caravan lib uninstall --dry-run` is its counterpart.
- installdeps-notest: `--installdeps` on a META-only dist (Test-META has no cpanfile); declined.
- interactive_build_test, interactive_configure: `--interactive`; declined.
- test_only: `--test-only`; declined.
- manpages: `--man-pages`; declined.
- make_uninst: `--uninst-shadows`; declined.
- exclude-vendor: `--exclude-vendor`; declined.

Harness: `Caravan::Test::Cpanm::run()` adds `--reinstall` and `--no-notest`/`--notest`; the alias tests need it to pass only kept options. Migrated tests use `Caravan::Test::CLI 'caravan'`.

Test dists: no tests/caravan/t file uses tests/cpanm/testdist. After migration it moves (or is referenced) with the moved tests. Unused afterwards: TestFailWithURI (already unused), HelloWorld-0.02 (make_uninst only) and Test-META (installdeps-notest only). ConfigureFails and HelloWorld-0.01 stay in use by the migrated showdeps_configure_fails.

### tests/cpm/t (35): M 16, B 1, C 10, A 2, D 6

- M: 10_basic (no-META, `-t` test deps, URL and PAUSE targets, core `strict`), 13_git (git URL `@rev`, bad repo or ref), 16_cpanfile_v (project), 17_cpanfile (project: git/url/dist/mirror; merge into git.t, override.t), 22_toolchain, 23_same_module (drop its `--cpanfile` and satisfied-range steps), 24_core, 25_static_install (assertion weaker: installs), 30_prebuilt (reuse with the same `CARAVAN_HOME`, packlist), 31_circular_dep, 34_use_unsafe_inc, 38_save_meta, 39_final_install (`-t` keeps test deps out of D), 41_issue, 42_install_skip, 90_todo.
- C: 20_dev (lib_install_dev.t: both halves, `--dev` and a cpanfile's `dev => 1`).
- C: 11_target_perl, 14_perl_req (core_modules.t, perl_selection.t); 15_snapshot (frozen.t, one_release_per_dist.t); 18_cpanfile_mirror, 21_resolver_option, 45_resolver_order (indexes.t, index_env.t); 19_cpmfile (features.t, git.t, override.t; the format goes); 28_timeout (configure_timeout.t); 32_feature (features.t); 33_pureperl_only (pure_perl.t).
- A: 12_range (`install -L --cpanfile`), 36_fail (`--test`). Add one small test for `-w`/`--mirror`/`-g`.
- D: 43_usage_errors (cpm's wording and exit 255/1; the main CLI's are in option_errors.t), 27_top_level (top-level recommends/suggests; G10 declined; its test/develop phases are covered by install_lib_phases.t), 44_option_forms (Getopt::Long bundling), 19_buildfile and 19_metafile (dependencies from Build.PL/Makefile.PL/META without a cpanfile; declined), 46_resolver_metadb (MetaDB resolver; declined).
- Harness: `Caravan::Test::Cpm`'s `installed`/`installed_like` read "Successfully installed" log lines; migrated tests check `caravan lib list -L D`, files, or the snapshot.

### tests/carton/t (29): M 9, C 12, A 3, D 5

- M: bundle_cpanfile (`caravan package --cpanfile`; drop the `--path` half), bundle_subdir (`caravan package` and `install --cached` from a subdir), carton_issues (BOM/CRLF, MailTools once; #248 → rollout_target.t, #99 → errors.t), deps_phase (`caravan list`; the build-phase subtest goes, since the main CLI leaves cpanfile build/configure requirements out by design), install (`caravan tree`, `caravan list`, `install --frozen`), mismatch, snapshot_conflicting_requirements (`caravan list` fails naming the module), snapshot (byte-identical rewrite, bad parts → errors.t, CRLF), update (`caravan update`).
- C: bundle (package.t), check (frozen_mismatch.t), cpanfile (cpanfiles.t), dist (override.t), freeze, install_meta (install_frozen_lib.t), mirror (indexes.t; its cascade assertion contradicts the first-index rule), no_cpanfile, subdir (install_modules.t), perl_ceiling (perl_ceiling.t, core_modules.t), perl (perl_selection.t), without (install_lib_phases.t, features.t).
- A: deployment (`install --deployment`, `list`, `exec`), exec (looser messages, non-zero for 255), tree (looser match).
- D: bundle_install_path (PERL_CARTON_PATH placement and wording), deployment_wording, help, version, json_pp (perl <= 5.14 only).

### tests/carmel/t (48): M 25, B 0, C 14, A 1, D 8

- M: bad_provides, core_same, core (prebuild with `lib install`), exact, exec_dash, exec_h, exec_path, first_run, install_restore (`rm -r .caravan`), lookup, merge_config, pin (`caravan update Class::Tiny@1.003`), prove_lib, provides_zero, resolver (drop the `find` step), run (`caravan run`/`caravan exec`), sharedir, snapshot, sort_version_undef (`caravan show`), submodule_dep, update_badname, update_empty, update_perl, update, xs.
- C: conflict (errors.t), devel (exec_perl5lib.t, exec.t), diff (diff.t), dist (override.t), index and package (package.t, package_fetch.t), inject (lib.t), mirror (indexes.t; its no-fallback rule contradicts the main CLI's), mysetup (taint part: exec_site.t), perl_count (perl_selection.t), show and subdep_clobbers_root (list_tree.t), subdir (install_modules.t), update_core (core_modules.t, update_core.t: the main CLI keeps core by design, so its assertions don't carry).
- A: rollout (`carmel rollout`; env step → exec).
- D: cpanfile_env_empty (alias env), exit (exit 1/255), install_deps (wording), package_cwd (placement and wording), version, reinstall (`carmel reinstall`; G6 declined), preload and preload_exact (`Carmel::Preload` goes with `.carmel/MySetup.pm`; declined).

### tests/caravan/t (176 at 6d985c8)

Stage 2 is done (the commits after the plan's):
- 142 files used `Caravan::Test::CLI 'carmel'` only for the harness's temp project and isolated env, and ran the main CLI by hand. They use `'caravan'` now, and `->cmd($caravan, X)` became `->run(X)`: the same commands.
- 16 ran `caravan carmel install`/`exec`/`rollout`/`update` through `->run` while testing shared behaviour. They run the main CLI now. alien and git_other_package roll out with `caravan install --local`; integrity checks `.caravan/` where it checked `.carmel/`; download_cache_evict checks the main CLI's build summary and the artifact instead of Carmel's "installed" line. Their Carmel-only parts are spelled `->run("carmel", ...)`: the Carmel-runtime checks in exec, exec_perl5lib, exec_site and exec_plenv_shim, `carmel tree` in list_tree, `carmel find` in import_staging_dir.
- rollout_installs_nothing, rollout_replaced_artifact (`carton install`) and rollout_interrupted_tmp (`carmel rollout`) test the rollout through `caravan install --local`.

Left on the front ends, for stage 5 (alias tests or drops):
- On the `'carmel'` harness: carmel_run_args (`carmel run`, dropped), carmel_rollout_phases (rollout's phases and its refusal of a directory: the alias test for `carmel rollout`, or dropped if the alias maps to `caravan install --frozen --local`, which copies runtime only), front_end_concurrent_rollout (the swap race: rewrite onto two `caravan install --local`), perl_ceiling (Carmel's running-perl ceiling: dropped; the main CLI's ceiling comes from the cpanfile's `requires 'perl'`, tested in core_modules.t and perl_selection.t). carton_empty_env stays on `'carton'`.
- Front-end steps inside main-CLI tests, all asserting front-end wording, exit statuses or settings the aliases won't keep: add (`carmel add` dies with 255), caravan_toml and update_to_core (front ends ignore caravan.toml and CARAVAN_TEST, stay silent), cpanfile_shim (`carmel install`'s perl message), snapshot_pin_ruled_out (a `carmel install` subtest), exec/exec_perl5lib/exec_site/exec_plenv_shim (Carmel runtime, `Carmel::Preload` declined), list_tree (`carmel tree`), import_staging_dir (`carmel find`, declined), front_end_wording, option_errors, old_perl, perl_selection, test_deps_run, git_commit_snapshot (`carmel diff`), distroprefs, cpm_man_pages_cached (`--man-pages`, declined).
- Front-end tests named cpanm_* and cpm_* (cpanm_dev_mirror_only, cpanm_found_dependencies, cpanm_git_clone_fails, cpanm_mirror_*, cpanm_reporter, cpanm_show_logs, cpanm_stdin_targets, cpm_args, cpm_cpanfile_file_mirror, cpm_output, cpm_use_install_command) migrate with their suite in stage 4. cpanm_reporter goes with the reporter-compatible build.log.

### Totals

| Suite | M | B | C | A | D | Total |
|---|---|---|---|---|---|---|
| cpanm | 64 | 0 | 2 | 3 | 16 | 85 |
| cpm | 16 | 0 | 11 | 2 | 6 | 35 |
| carton | 9 | 0 | 12 | 3 | 5 | 29 |
| carmel | 25 | 0 | 14 | 1 | 8 | 48 |
| ported | 114 | 0 | 39 | 9 | 35 | 197 |

Drops are 35 of 197: 14 are features the user declined (section 2), 8 never run on a supported perl or assert only wording, and the rest are option-parser, exit-status or alias-environment details. The 3 tests G3 and G2 blocked are covered by stage 3's tests.

## 5. Docs (stage 6)

The README's front-end sections, the man pages generated from `src/help.rs` (front-end pages `help.rs:636-758`), and DESIGN.md's "Front ends and intentional differences" (`DESIGN.md:591-658`) and the "front ends behave like upstream" design rule (`DESIGN.md:11-17`) are replaced by a short guide, "Migrating from cpanm, cpm, Carton and Carmel":

| Upstream | Caravan |
|---|---|
| `cpanm Foo` | `caravan lib install -t Foo` (site perl; Caravan skips tests unless `-t`) |
| `cpanm -L local Foo` / `cpm install Foo` | `caravan lib install -L local Foo` |
| `cpanm -l ~/perl5 Foo` | `caravan lib install -l ~/perl5 Foo` |
| `cpanm Foo@1.2`, `cpanm Foo~">= 1.0, < 2"` | `caravan lib install Foo@1.2`, `caravan lib install 'Foo>=1.0,<2'` |
| `cpanm --installdeps .` / `cpm install` (with a cpanfile) | `caravan install` |
| `cpanm -L local --installdeps .` | `caravan install --local` |
| `cpanm --installdeps .` without a cpanfile | write a cpanfile, then `caravan install` |
| `cpanm -n Foo` | `caravan lib install Foo` (no tests is Caravan's default) |
| `cpanm --mirror URL --mirror-only` | `caravan lib install --default-index URL` |
| `cpanm -U Foo` | `caravan lib uninstall Foo` |
| `cpanm --reinstall Foo` / `-f` | `caravan lib install --reinstall Foo` |
| `cpanm --showdeps .` / `--scandeps` | `caravan tree` |
| `cpanm --showdeps Foo` / `--scandeps Foo` / `--info Foo` | `caravan lib install --dry-run [-v] Foo` |
| `cpanm --look Foo` | `caravan lib look Foo` (in a project, `caravan look Foo` opens the pinned build) |
| `cpanm --dev Foo` | `caravan lib install --dev Foo` |
| `cpm install -w 8 --test` | `caravan lib install -j 8 -t` |
| `cpm install --resolver 02packages,URL` | `-i URL` / `--default-index URL` |
| `cpm.yml` | convert to a `cpanfile` |
| `carton install` | `caravan install --local` |
| `carton install --deployment` | `caravan install --frozen --local` |
| `carton install --cached` / `carton bundle` | `caravan install --cached --local` / `caravan package` |
| `carton exec -- CMD` | `caravan exec -- CMD` |
| `carton update Foo`, `list`, `tree`, `show Foo`, `check` | `caravan update Foo`, `list`, `tree`, `show Foo`, `install --frozen` |
| `PERL_CARTON_MIRROR=URL` | `caravan install -i URL` or `export CARAVAN_INDEX=URL` |
| `carmel install`, `carmel exec CMD` | `caravan install`, `caravan exec -- CMD` |
| `carmel rollout` | `caravan install --frozen --local` |
| `carmel update`, `list`, `tree`, `show`, `look`, `diff`, `package` | `caravan update`, `list`, `tree`, `show`, `look`, `diff`, `package` |
| `carmel reinstall Foo` | none in a project; `caravan lib install --reinstall Foo` for a lib |
| `eval $(carmel export)` | `caravan exec -- CMD` |
| `.carmel/`, `~/.carmel` | `.caravan/`, `~/.caravan/builds` |

The guide also says what still works under the old names (the thin aliases), that their output and exit statuses are Caravan's, and that the snapshot format is unchanged, so a project switches without regenerating files. DESIGN.md's front-end layering table (`DESIGN.md:148-165`) shrinks to one paragraph on `alias.rs`; the module map loses the deleted files. tests/README.md drops the `CARAVAN_TEST_IMPL=orig` mode for the migrated suites.

## 6. Stages

Each stage keeps all five suites green (`tests/bin/prove <suite> -- -j12 -r t`, no "skipped: scratch perl"), plus `cargo clippy -- -D warnings` and `cargo test`. A ported test leaves its suite in the same commit that adds its main-CLI form, so coverage never dips.

| # | Stage | Size | Risk | Keeping green |
|---|---|---|---|---|
| 1 (done) | The harness drives the main CLI: `use Caravan::Test::CLI 'caravan'`, `->run_ok("install")` runs `caravan install` | ~10 lines | None: additive | Nothing switches yet |
| 2 (done) | Migrate tests/caravan's Carmel-driven tests: the 138 harness-only files switch to `'caravan'` (one line each, then optionally `cmd($caravan, X)` → `run(X)`); the 17 `->run` files and the 2 carton-harness rollout files move to main-CLI forms one by one | ~140 one-line edits + ~19 reviewed rewrites (~300 lines) | Low. The shared state dir moves from tests/.tmp/carmel to tests/.tmp/caravan (a cold cache on the first run). The 19 rewrites can change meaning (rollout vs `install --local`, `.carmel/` vs `.caravan/`, Carmel's perl ceiling): each is listed in its commit | Caravan suite after each batch |
| 3 (done) | Fill the gaps: G3 `lib install --dry-run`, G2 `lib install --dev`, G17 `caravan look` and `caravan lib look` | ~270 lines + 3 test files | Low | New tests in tests/caravan/t; front ends untouched (their look keeps Caravan alive through a Ctrl-C at the shell now, as the main CLI's does) |
| 4 | Migrate the ported suites one at a time: cpanm (66 to move, with testdist and xt/mirror as an index dir), then cpm (17 + merges), carton (9 + merges), carmel (25 + merges); the 35 drops go in the same commits, each with its reason. A covered test merges any assertion its tests/caravan/t counterpart lacks before it goes | ~9,400 lines of .t to rewrite or merge; cpanm about half | Medium: assertions rewritten from log lines to effects can weaken. Review each against its original; never replace a version or file check with an exit-status check | Per suite: new main-CLI tests land in the same commit that removes the old file |
| 5 | Replace the front ends with `alias.rs` and delete the reimplementation (section 3) | −4,800 to −5,100 lines, +250 | Medium-high: engine paths only cpanm used are tangled with shared code (`run_header`, `failure_message`); `event::cpm::mode()` touches many files. Split: (a) alias.rs and the alias tests, (b) delete front-end files, (c) engine and Options cleanup | Only the alias tests remain in tests/cpanm, cpm, carton, carmel (or move to tests/caravan/t/alias_*.t, ending the five-suite layout) |
| 6 | Docs: README, man pages, help.rs, DESIGN.md, tests/README.md, the site; the migration guide | ~-400 / +150 lines | Low | — |

Stages 1 and 2 don't touch src/. Stage 3 adds to src/ without removing. Stage 5 is the only one that deletes src/ code (dropped tests go in stage 4, each with its reason in the commit), and should wait until the in-flight branches (Windows platform, speedups, fuzzing, corpus) have landed.

## Decisions

- **cpanm's test default:** plain `caravan cpanm Foo` runs tests, as cpanm does. The alias adds `-t`; `-n` leaves it out.
- **`--installdeps .`:** no new `lib install --deps` flag. `cpanm --installdeps .` and a bare `cpm install` map to `caravan install` (`-L local` to `caravan install --local`). A cpanfile is required: without one the alias fails and says to write one. No META, MYMETA or Makefile.PL fallback, and no installing a checkout's dependencies into site perl or an arbitrary `-L DIR`.
- **Rare features declined:** `--interactive`, lib `--test-only`, `--man-pages`, `--uninst-shadows`, `--exclude-vendor`, the MetaDB resolver. Their 7 tests are drops.
- **`carmel exec`** becomes `caravan exec`: `.carmel/MySetup.pm` and `Carmel::Preload` go, with the preload tests.

- **`carton install --path` / `PERL_CARTON_PATH`:** stays refused (one `local/` per project, by design); the alias's message names `caravan install --local`.
- **`PERL_CPANM_OPT` and stdin targets:** the cpanm alias keeps both, with `PERL_CPANM_OPT` run through the same translator so an unsupported option in it errors instead of being silently ignored.
- **Gaps:** fill G2 (`caravan lib install --dev`) and G3 (`caravan lib install --dry-run`).
- **Target grammar (main CLI):** each argument is read on its own, by its spelling (`src/target.rs`). A module is `Foo`, `Foo@1.0`, `Foo@v1.2` or a quoted range (`'Foo>=1,<2'`). A local source is a path written as one (`./x`, `../x`, `/x`, `~/x`, and the Windows forms), a directory or an archive by what's there; a CPAN release is `dist:AUTHOR/FILE`; git is `git+URL[#REF]` (`git+https://`, `git+ssh://`, `git+file://`, `git+git@host:path`); a bare http(s) URL is an archive URL. `Foo@SOURCE` takes Foo from that source, with a warning when the source doesn't seem to provide it. `caravan add` requires the name (a bare source is an error with `help: caravan add Foo@SOURCE`); `caravan lib install` and `caravan lib look` take a bare source too. Everything else is an error with a hint: `vendor/X.tar.gz` and `AUTHOR/X.tar.gz` suggest `./` and `dist:` whatever exists on disk, `Foo=X` suggests `Foo@X`, `file:`/`dir:`/`file://` suggest the path, `git://`/`ssh://` suggest `git+`. `Foo/Bar.pm` (perl's file name for a module) is `Foo::Bar`, read from its spelling only. cpanm converts any `….pm` argument, so it reads `lib/Foo/Bar.pm` as `lib::Foo::Bar`, where Caravan makes that, and a path-shaped `….pm`, an error naming `Foo::Bar`. No source flags (`--ref` is gone). A path is a path, not a URI: `%20` in it is literal (the old `caravan add file:...` read a percent-decoded relative URI). The cpanfile write is unchanged: a local path becomes `url => 'file:…'` (until PER-247), `dist:` writes `dist =>`, a URL `url =>`, `git+` `git =>`/`ref =>`. The front-end aliases keep their DWIM spellings, read by `target::legacy` into the same types.
- **`look`:** `caravan look MOD` in a project opens `$SHELL` in the pinned build's directory, as `carmel look` does (no fetch; it fails and says to run `caravan install` when the build is missing). `caravan lib look MOD` unpacks the release afresh under `~/.caravan/work/`, as `cpanm --look` does, and leaves it there. `carmel look` maps to `caravan look`, `cpanm --look` to `caravan lib look`. Decline G4 (`--skip-satisfied`), G10 (recommends/suggests and `--no-feature` on `caravan install`), G6 (`caravan install --reinstall`) and G8 (`caravan env`); their tests and blocks are drops.
