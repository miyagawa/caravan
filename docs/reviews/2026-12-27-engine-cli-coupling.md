# Engine / CLI coupling: where front-end knowledge lives, and where it should

2026-12-27, at 33583f1 (43,129 lines in `src/`).

The question: how much of the engine knows which tool it's running as (the main CLI, or
the cpanm, cpm, Carton and Carmel front ends), how much of each tool's output and exit
codes is written below the CLI layer, and what a cleaner split looks like.

## Summary

- The **installer proper** (`engine.rs`, `engine/sched.rs`, `resolve/picker.rs`,
  `store.rs`, `index.rs`, `http.rs`, `unpack.rs`, `runner.rs`) is in better shape than the
  raw counts suggest. It reads the "which CLI" globals in 3 places, decides no exit code,
  and reports through typed events (`event::Event`) that each renderer words. Its
  configuration is one struct, `options::Options`, which already carries behaviour
  policy as named fields (`no_summary`, `store_install`, `strict_pins_no_dev`, `ui`, ...).
- The coupling is in the **project layer**: `carmel.rs` (4,067 lines) is one `App` that is
  Carmel's front end, Carton's back end and the main CLI's project commands at once, and
  tells them apart with a process-global flag: 77 of the 97 "which CLI" checks are there.
- Two process-wide flags select behaviour, set at different times: `carmel::MAIN_CLI` (set
  when a main CLI project command starts; read by `is_main_cli()`) and `main::FRONT_END`
  (set from argv; read by `in_front_end()`, `full_stop()` and `progress_prefix()`). A third,
  `event::cpm::MODE`, picks cpm's renderer. Code deep in the resolver and the engine reads
  them when it words an error.
- The engine's `Message` events are cpanm's sentences (about 115 call sites in
  `engine.rs` and `resolve/picker.rs`). That is by design: build.log is cpanm's text in
  every mode. Only two of them change with the CLI.

## The map

### "Which CLI am I" checks, by module

| module | `is_main_cli()` | `in_front_end()` / `full_stop()` / `progress_prefix()` | kind |
|---|---:|---:|---|
| `carmel.rs` (`App`, `main_with`, `die`) | 73 | 10 | all four kinds below |
| `carmel/exec.rs` (`Runner`) | 2 | 1 | policy (env.json vs MySetup.pm), wording |
| `carmel/integrity.rs`, `carmel/diff.rs` | 2 | 1 | policy, dispatch |
| `resolve.rs` | 3 | 2 | error wording (--frozen misses, conflicts) |
| `engine.rs` | 2 | 1 | fetch-failure wording; one error's full stop |
| `cpanfile.rs` | 0 | 1 | the `require`-typo hint |
| `perls.rs` | 0 | 6 | the `---> ` prefix, one hint |
| `main.rs` (definitions, `error_style`) | 0 | 4 | the CLI layer itself |
| **total** | **82** | **26** | |

### The same checks, by kind

| kind | count | examples |
|---|---:|---|
| **command dispatch**: which commands and options exist | 15 | `main_with`'s `"add" if is_main_cli()`, `-q`/`-vv`, `Usage: carmel install` |
| **output wording**: what a line says, its prefix, stdout or stderr | 40 | `---> Installing modules...`, `prog()`, `` `carmel install` `` vs `` `bead install` `` in hints, `full_stop()`, `say_or_print` |
| **behaviour policy**: what the command does | 30 | which cpanfile, `.bead/env.json` vs `.carmel/MySetup.pm`, the perl ceiling (cpanfile's vs the running perl), package indexes, kept test pins, the project lock, features, pure-Perl builds, `strict_pins_no_dev`, `store_install` |
| **exit status** | 3 | Carmel's 255 for a failed `run`, `help` exiting 1, usage errors exiting 2 |
| **defaults** | 5 | configure timeout by `Options::ui`, `mirror_only`, core-module pins, `RolloutLines` |

### Prints below the CLI layer

288 `println!`/`eprintln!`/`print!` in 27 files. 261 are in CLI-layer files (`main.rs`,
`carmel*.rs`, `carton.rs`, `cpm.rs`, `tool.rs`, `libs.rs`, `perls.rs`, `audit.rs`,
`script.rs`, `help.rs`, the renderers). Below it:

| module | prints | what |
|---|---:|---|
| `engine.rs` | 8 | 5 are cpanm commands' stdout data (`--showdeps`, `--scandeps`, `--info`); 3 warnings (`--verify` ignored, a core module that left core, a requirement merge) |
| `http.rs` | 3 (+1 test) | SSL_CERT_FILE / SSL_CERT_DIR problems, a once-only notice |
| `index.rs` | 2 (+1 test) | a skipped index line |
| `store.rs`, `resolve/picker.rs`, `pmfile.rs`, `netrc.rs`, `perl.rs`, `unpack.rs` | 1 each | warnings (`! ...`), perl's own stderr |
| `project_state.rs`, `settings.rs` | 5, 3 | the main CLI's "out of date" notices and `error:` lines |

Most are `! ` warnings written straight to stderr under `event::above_line`. They bypass
the renderer, so BEAD_EVENTS JSON never sees them, and `store.rs` asks `cpm::mode()` to
choose between `WARN ` and `! `.

### Message text built in the engine

| module | `Message`/`Failed` call sites (`diag`, `chat`, `detail`, `fail`) | `bail!`/`anyhow!` |
|---|---:|---:|
| `engine.rs` | 85 | 2 |
| `resolve/picker.rs` | 28 | 0 |
| `engine/sched.rs` | 1 | 0 |
| `resolve.rs` | 0 | 13 |
| `store.rs`, `index.rs`, `http.rs`, `unpack.rs`, `perl.rs` | 0 | 37 |

The 114 event sites are cpanm's words, level-tagged; the main CLI's renderers drop or
restyle them by level, and build.log keeps them verbatim. The 13 resolver errors are the
main CLI's sentences (with 5 branches for the front ends' older wording).

### Process-global state that selects behaviour

| global | set by | read below the CLI layer by |
|---|---|---|
| `carmel::MAIN_CLI` | `run_from_main_cli` | `engine.rs`, `resolve.rs`, all of `App` |
| `main::FRONT_END` | `real_main`, from argv | `engine.rs`, `resolve.rs`, `cpanfile.rs`, `perls.rs`, `App` |
| `event::VERBOSITY` | the main CLI's -q/-v/-vv | `engine.rs` (1), `store.rs`, `http.rs`, `resolve/picker.rs` (`errors_only`), `log.rs` |
| `event::cpm::MODE` | `bead cpm` | `store.rs`, `event::sink`/`report` |
| `perls::AUTO_INSTALL` | `real_main` | `perl.rs`, `perls.rs` |
| `event::NO_SUMMARY`, `HELD` | `bead tool` | the renderers |
| `cooldown::CLI_*`, `indexes::CLI`, `sources::CURRENT`, `project_state::NAMED` | argv pre-parsers | the picker, the project layer |

`context::Ctx` already replaced a batch of these for project installs; the two "which
CLI" flags are what's left of that kind.

### Exit codes

None are decided in the engine, resolver or store: `Engine::run` returns a bool, the rest
return `Result`. They're mapped in `main.rs` (cpanm, the main CLI), `cpm.rs`, `carton.rs`
and `carmel.rs`'s `main_with`/`die`, where Carmel's and the main CLI's mappings share one
function and branch on the global (3 checks).

### Structure

- `carmel.rs` holds three things: the shared project operations (`App`: resolve, build,
  snapshot, rollout, list, tree, package), Carmel's command line, and the main CLI's
  project command line. The main CLI reaches it by turning its parsed clap arguments back
  into a `Vec<String>` (`run_from_main_cli(ctx, vec!["install", ...])`), which `main_with`
  parses again next to Carmel's Getopt-style options.
- `carton.rs` is a submodule of `carmel.rs` (`#[path]`) and drives the same `App`.
- `options::Options` is both cpanm's command-line parser and the engine's configuration.

## Target architecture

1. **One value says which front end is running**: `front::Front` (`Main`, `Cpanm`, `Cpm`,
   `Carmel`, `Carton`), with that front end's wording in one place (`prog()`,
   `full_stop()`, `progress_prefix()`, `ui()`). It is passed down, never read from a
   global: `App` holds it, the resolver and the `Runner` get it at construction.
2. **The engine takes policy, not identity**: `Options` gains a named field for each thing
   the engine did by asking `is_main_cli()` (as `store_install` and `no_summary` already
   are), so the engine never asks who is calling.
3. **The engine reports; front ends word it**: events and typed errors go up, each front
   end renders them. Warnings from the lower modules go through one function in
   `event.rs` instead of `eprintln!` in place.
4. **`carmel.rs` splits**: `project.rs` (the shared operations, `App`), `carmel.rs` (the
   Carmel front end: its command line, its messages, its exit codes), and the main CLI's
   project command line next to the rest of the main CLI. `carton.rs` becomes a sibling.
5. **One exit-code mapping per front end**, in that front end's file.

## What's worth doing, and what isn't

Worth doing:

- Replace `MAIN_CLI` and `FRONT_END` with an explicit `Front` (1, 2). Mechanical, and it
  removes the hazard of a flag that is set part-way through a process.
- Split `carmel.rs` (4) and the two dispatchers (5): the 15 dispatch checks and the 3
  exit-status checks disappear, because each front end's dispatcher is its own function.
- Route the lower modules' warnings through `event.rs` (3, in part).
- Group `App`'s 30 policy checks behind named questions on `Front` where one question is
  asked more than once (`reads_bead_toml`, `keeps_pins`, ...), so a policy has one
  definition.

Not worth doing, or not now:

- **Typed events for all 114 cpanm sentences.** build.log is cpanm's text by decision, the
  renderers already switch on level, and a typed variant per sentence would move the same
  strings into `event.rs` without changing who decides them. Worth it only where a
  renderer needs the parts (as `Satisfied`, `Resolved`, `Finished` already do).
- **Separating `Options` from cpanm's parser.** The engine's configuration is cpanm's
  option set plus policy fields; a second struct would mirror 100 fields. The parser
  (`options::parse`) is already a separate function.
- **Typed commands instead of `Vec<String>` between the main CLI and the project layer.**
  Right in principle, but it rewrites every project command's argument handling and
  the suites exercise the string forms; it follows naturally once the dispatchers are
  separate.
- **Typed errors for the resolver's `bail!`s.** They are the main CLI's sentences already;
  the front ends' variants are 5 branches that an explicit `Front` covers.
- **The remaining globals** (`VERBOSITY`, `cpm::MODE`, `AUTO_INSTALL`, the argv
  pre-parsers'). Each is set once before any work starts and is a setting, not an
  identity; `Ctx` and `Settings` are where they'd go, one at a time.
