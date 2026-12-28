# bead — design

bead is a Rust port of `cpanm`, Carton, Carmel, and `cpm` in one statically linked binary ("uv for Perl"). It installs CPAN distributions, manages a project's `cpanfile` and `cpanfile.snapshot`, and runs code against pinned dependencies.

This document describes the current design. [RESOLVER.md](RESOLVER.md) has the resolver's details.

## Design rules

These are decisions. Each one is in force. Change one deliberately, never as a side effect of other work.

### Scope and compatibility

- **One command line, and aliases.** The main CLI (`bead <subcommand>`, uv/npm style) has its own ergonomics and defaults and doesn't have to be compatible with any tool. `bead cpanm`, `bead cpm`, `bead carmel` and `bead carton` (or symlinks with those names) are aliases (`src/alias.rs`): each turns its tool's common commands and options into a main-CLI command line and runs it, and refuses the rest (exit 2) with a message naming the main-CLI form. They make moving over easy; they don't promise the old tools' behaviour or output.
- **Scope.** The main CLI does the jobs of cpanm, Carton, Carmel and cpm. The aliases keep each tool's common commands: cpanm's installs and `--installdeps .`, `cpm install`, `carton install`/`exec`/`list`/`tree`, `carmel install`/`exec`/`rollout` (each alias's `--help` has the table).
- **Logs and output are not part of parity.** Behaviour is. The ported test suites check behaviour.
- **Format compatibility is a hard requirement.** bead reads and writes full `Module::CPANfile` syntax and the Carton/Carmel `cpanfile.snapshot` format, byte-for-byte where the order is defined. A project can switch between bead, Carmel and Carton in either direction without regenerating a file. bead writes no snapshot field the others don't understand.

### Runtime

- **Zero runtime dependencies.** bead is one statically linked binary: TLS through `rustls`, no OpenSSL, no `libcurl`, no CPAN modules, no `cpanm`, `local::lib` or `CPAN::Meta` installed. Well-known crates are fine at build time.
- **What perl is for.** bead resolves, fetches, unpacks, parses metadata, sets up library paths and schedules builds itself. It runs the target perl to evaluate a `cpanfile`, to probe the perl (`%Config`, `@INC`, core modules, the compiler), for the metadata Rust doesn't read (dynamic `$VERSION`s, a dist's `provides`), for `Makefile.PL` / `Build.PL`, `make` / `./Build` and tests, for `pod2man` and autosplit, and for `ExtUtils::Install` during a rollout. What it runs is core perl or bundled with bead.
- **Target perl.** Any `perl` 5.12 or newer: the one on `PATH`, a pin (`.perl-version`, `BEAD_PERL`), or `--perl`. Every perl-specific value goes through a `Perl` handle (path, version, archname, `%Config`), never a global.
- **A `cpanfile` is Perl code, and perl evaluates it.** There is no Rust parser for it. One perl start buys exact semantics.
- **Perl libraries reimplemented in Rust are listed.** Each needs a reason and a check against the original. See "Perl reimplemented in Rust".

### Installing

- **Shared artifact repository.** A built distribution is an artifact under `~/.bead/builds/`, shared by every project on that perl. `bead exec` and `bead run` load artifacts directly through `@INC`. Nothing is copied into a project unless asked for (`bead install --local`, `bead carmel rollout`, `bead carton install`).
- **Project installs don't run dependency tests.** `bead install` skips them unless `--test` (or `BEAD_TEST`, or `bead.toml`) asks. `bead cpanm` keeps cpanm's default and runs them.
- **Static install only on `x_static_install: 1`.** Only a dist whose META.json or META.yml says so is built without its `Makefile.PL` / `Build.PL`. Never infer it from a simple `Makefile.PL` or a copy-only Makefile: those heuristics lost scripts and files when compared with cpanm on real dists. bead's speed comes from scheduling and from reusing artifacts.
- **Only the runtime closure is installed.** Configure, build and test dependencies are built and are on `@INC` while their dependents build. They aren't copied into a lib.
- **A new requirement takes the index's latest.** In an install, a requirement the snapshot doesn't pin resolves to the newest acceptable release of the index that applies, not to whichever satisfying build happens to be in the artifact repository. The repository never decides a project's versions.
- **CPAN requirements are merged strictly.** A conflict or an unreadable version in the user's `cpanfile` or in one dist's own META is an error, not something to paper over.

### Commands

- **`install` synchronizes a project.** It takes no module names and no destination. `bead add` changes a project's requirements. `bead lib install` installs modules outside a project. One noun per job keeps `install`'s options meaning one thing.
- **One `local/` per project.** A project's copy only ever goes to `local/` beside the cpanfile. That leaves one lib to keep in sync, to mark and to pick for `exec`.
- **One `local/` belongs to one command line.** Mixing the main CLI and a front end on the same `local/` isn't supported.

### Settings and safety

- **`bead.toml` is for the main CLI's project commands only.** The front ends, `bead lib`, `bead tool` and scripts' own environments never read it.
- **A committed file can't weaken a check.** `bead.toml` refuses keys that turn off integrity or the audit, force installs, or run commands. Those stay environment variables.
- **Credentials are never written.** Not into `bead.toml`, a snapshot, a log or an event.
- **The minimum perl is raised deliberately.** See "Perls".

## Commands

Main CLI commands (`bead --help` lists all options):

| Command | Upstream equivalent | Notes |
|---|---|---|
| `init [--perl VER]` | (new) | Create `cpanfile`. With `--perl`, write `.perl-version` if there is none. At a Git root, add the missing `local/` and `.bead/` lines to `.gitignore` |
| `install` | `carmel install` | Resolve `cpanfile`, build into the artifact repository, write `cpanfile.snapshot`; `--frozen` (alias `--deployment`) uses only the snapshot; `--cached` uses `vendor/cache` only |
| `install --local` | `carmel rollout` / `carton install` | Install and copy runtime modules into `local/` (skipped when unchanged) |
| `install --frozen --local` | `carton install --deployment` | Deploy snapshot versions into `local/` |
| `add SPEC...` / `remove MOD...` | (new) | Edit `cpanfile` (`Foo`, `Foo@1.2`, `'Foo>=1.0,<2'`), then install |
| `update [MOD...]` | `carton update` | Update to newest versions allowed by `cpanfile` ranges |
| `list` / `show` / `tree` / `diff` | `carmel list/show/tree/diff` | Inspect resolved dependencies, outdated releases (`list --outdated [--dev]`), and snapshot diffs |
| `look MOD` | `carmel look` | Open `$SHELL` in the build directory of the snapshot's pinned build |
| `audit [--fix]` | `cpan-audit` | Check snapshot against CPAN Security Group advisories; `--fix` upgrades affected dists |
| `test-deps` | (new) | Run dependency test suites against the project's resolved set |
| `package` | `carmel package` / `carton bundle` | Bundle archives (including build tools) into `vendor/cache` |
| `exec -- CMD` / `run SCRIPT` | `carmel exec` / `uv run` | Run commands or scripts with `PERL5LIB`/`PATH` set to resolved artifacts (`run` installs first if stale) |
| `lib install/list/uninstall` | `cpanm` / `-l` / `-L` / `-U` | Manage modules in a perl's site library or a `local::lib` outside any project |
| `lib look MOD` | `cpanm --look` | Unpack a release afresh under `~/.bead/work/` and open `$SHELL` there |
| `tool install/list/upgrade/uninstall` | `uv tool` / `pipx` | Install a distribution's executables into `~/.local/bin` in an isolated environment |
| `perl list/install/pin/find/uninstall` | `plenv` / `perlbrew` | Manage prebuilt `relocatable-perl` installations and `.perl-version` pins |

- `bead install Foo`, `bead install -L DIR` and `bead install -g Foo` are errors (exit 2) that point to `bead add`, `bead lib install` and `bead tool install`. `bead rollout` is an error (exit 2) that points to `bead install --local`: Carmel's `rollout` builds nothing and dies on a missing artifact, and the main CLI's command does more.
- `bead tree` walks the resolved graph (`ResolvedGraph::tree_lines`) from each `cpanfile` requirement at the top level. It shows each dist once under the first dist that requires it and marks non-runtime edges `[configure]`, `[build]` or `[test]`.
- Version ranges in the main CLI attach directly to the module name (`'Foo>=1.0,<2'`). `Foo~RANGE` works in `bead cpanm` and `bead cpm`.
- `--test` / `--no-test` turn dependency tests on or off for `install`, `update`, `remove`, `run` and `audit --fix`. `add` takes only `--no-test` for that: `add --test` selects the test phase.

## Architecture

### Module map

One crate under `src/`:

```
main.rs                 main CLI (clap); runs an alias's translation first (argv[0] or first argument)
alias.rs                bead cpanm/cpm/carton/carmel: their arguments as a main-CLI command line
front.rs                Front enum (Main, Cpanm, Cpm, Carmel, Carton): front-end wording and behaviour
help.rs                 clap definitions for custom-parsed commands, man page generation, front-end help
reference.rs            single table of BEAD_* env vars and bead.toml keys (renders man pages, tested)
context.rs              Ctx: per-install project context, settings, perl, and feature selection
bead_toml.rs            bead.toml parser, allowlist validation, and precedence helpers (pick, env_bool)
settings.rs             Settings: disable, perl.download, cooldown, timeouts, retries, index-max-age
options.rs              Options: installer configuration and cpanm CLI option parser
engine.rs               installer: resolve, fetch, unpack, configure, build, test, import, install
engine/sched.rs         task scheduler on a fixed worker pool
engine/lookahead.rs     I/O lookahead for fetching and unpacking declared META requires
engine/makemaker.rs     reads a MakeMaker Makefile for the work bead can do in make's place
engine/uninstall.rs     cpanm -U: packlist-based module removal
resolve.rs              project resolver, requirement merge, ResolvedGraph and runtime closures
resolve/picker.rs       Picker: ordered build/release sources, cooldown, perl ceiling, cascade search
indexes.rs              main CLI package indexes (IndexSet, ownership, archive URLs, public_cpan)
index.rs                02packages, MetaCPAN, cpanmetadb, and darkpan index readers and mmap table
sources.rs              Service/Sources policy: which network services normal, mirror-only, and offline allow
cooldown.rs             release cooldown, MetaCPAN dates/dev releases, PAUSE CHECKSUMS literal parser
dist.rs                 PAUSE paths (CPAN::DistnameInfo) and path validation (check_pause_path)
module_name.rs          module/package name validation rules
http.rs                 HTTP(S) client (ureq + rustls), conditional GET, file: URLs, lazy CA verifier
netrc.rs                ~/.netrc / $NETRC login lookup for mirrors
unpack.rs               tar.gz / tar.bz2 / tar / zip extraction with path sanitising and parallel writes
runner.rs               subprocess execution with controlled env, idle/total timeouts, signal handling
static_install.rs       x_static_install: 1 builds without Build.PL/Makefile.PL
store.rs                artifact repository, local::lib layout (Layout), rollout, build locks, file clash checks
perl.rs                 target perl probe (%Config, @INC, version, core_count, hidden_inc, plenv_choice)
perls.rs                bead perl management, relocatable-perl downloads, .perl-version pins
version.rs              version.pm parsing and comparison
requirements.rs         CPAN::Meta::Requirements parsing, merging, and formatting
meta.rs                 META.json / META.yml / MYMETA.* parsing and v1->v2 conversion
pmfile.rs               dist provides via embedded Parse::PMFile; static $VERSION reader (Module::Metadata)
cpanfile.rs             cpanfile evaluation via embedded pure-Perl shim and --lines locator
cpanfile_edit.rs        surgical cpanfile edits for bead add / remove / audit --fix, with verification
target.rs               the main CLI's target grammar (modules, paths, dist:, git+, URLs, Foo@SOURCE) and the front ends', typed
cpmfile.rs              cpm.yml parser (Module::cpmfile)
snapshot.rs             cpanfile.snapshot parser and emitter (Carton/Carmel format + git commit pathnames)
project.rs              App: project operations (resolve, build, snapshot, rollout, list, tree, package)
project/main_cli.rs     main CLI project command dispatch, locking, errors, and exit codes
project/diff.rs         bead diff and carmel diff (dist, Changes, and source diffs)
project/exec.rs         bead exec/run and carmel exec/env environment setup and plenv shim bypass
project/integrity.rs    cpanfile.snapshot.sha256 generation and verification
project/outdated.rs     bead list --outdated [--dev] and bead audit [--fix]
project/test_deps.rs    bead test-deps parallel dependency test runner
carmel.rs               bead carmel front end (child module of project.rs)
carton.rs               bead carton front end (child module of project.rs)
cpanm.rs                bead cpanm front end on top of the engine
cpm.rs                  bead cpm front end
lib_install.rs          installing modules into a lib (bead lib install and bead cpm install)
libs.rs                 bead lib install/list/uninstall and the packlist reader
tool.rs                 bead tool install/list/upgrade/uninstall and launcher management
script.rs               bead run inline script environments and --with layered project environments
project_state.rs        .bead/env.json state and staleness checks
audit.rs                CPAN Security Group advisory feeds, version matching, [[audit.ignore]]
distroprefs.rs          CPAN.pm YAML distroprefs matching, patching, and build keys
event.rs                typed Event/Step enums, verbosity/UI modes, Cpanm/Live/Plain/Json renderers
event/cpm.rs            App::cpm-compatible terminal renderer and tty progress display
log.rs                  build.log writer, per-dist block buffering (cpanm-reporter), env redaction
sync.rs                 priority semaphore and concurrency primitives
atomic.rs               atomic file writes, multi-file publish, file and directory flocks
platform.rs             what differs by OS, behind one API; Windows-invalid file names, retry
platform/unix.rs        flock, process groups and signals, exec, symlinks, modes, mmap (all of libc)
platform/windows.rs     LockFileEx, job objects, console control handler, spawn-and-wait, junctions
trace.rs                BEAD_TRACE timeline and setting diagnostics
runtime/                embedded Perl helpers: Bead::Isolate, Bead::HasCompiler, Carmel,
                        Carmel::Preload, Carmel::Runtime, Carmel::Setup, Parse::PMFile
```

### Platforms

bead runs on macOS and Linux. It compiles for Windows (`x86_64-pc-windows-gnu` and `-msvc`), and that port is not finished or tested: see the list below.

- **System calls live in `platform/`.** No other module uses `libc`, `std::os::unix`, `std::os::windows` or a `cfg(unix)` / `cfg(windows)` of its own (a few older `cfg(unix)` blocks in `http.rs`, `netrc.rs` and `perl.rs` remain, and tests may be gated). A module calls `platform::flock`, `platform::exec`, `platform::symlink` and so on, and each OS's file implements them.
- **`unix.rs` is the reference.** `windows.rs` gives each call its nearest equivalent, after uv:

| Unix | Windows |
|---|---|
| `flock(2)` on a file or a directory | `LockFileEx` through std's `File::lock`; a directory's lock is `BEAD_HOME\locks\<sha256 of its canonical path>.lock`, which every bead of the user shares. A build lock's file stays when it's released (an open file can't be removed for the next holder to make anew). The lock ends with the process, so a child that outlives bead doesn't keep it |
| `exec` (`bead exec`, `bead run`, `carton exec`) | spawn, wait, exit with the command's whole exit code. bead ignores Ctrl-C meanwhile (the console sends it to the command too). The program is looked up through `PATHEXT` (`prove` is `prove.bat`). A kill-on-close job object ends the command if bead is killed (started as a build step is, below) |
| a build step's process group, `SIGTERM` then `SIGKILL` on a timeout | a job object, terminated. The step is started suspended, put in the job, then resumed, so everything it starts is in it. When the job can't be made or joined, the step alone is terminated. The interrupt handler and a finishing step share a lock, so it never ends a job whose handle is closed |
| `SIGINT` / `SIGTERM` / `SIGHUP` handler, then death by that signal | a console control handler (its own thread), then the default handler ends bead |
| symlinks | a symlink where the user may make one (Developer Mode), else a junction for a directory (`platform::symlink_dir`, for a target that isn't there yet), a hard link for a file, or a copy where there can't be one. Nothing already at the link's path is replaced |
| `rename` | the same, tried again for about 10s while another process (a virus scanner) holds the file; not when the target is a directory |
| `renamex_np` / `renameat2` exchange | unsupported; callers fall back to two renames |
| `mmap` of the package index | the file is read (a mapped file can't be replaced) |
| mode bits | only the owner's write bit, as the read-only attribute |
| `:` in `PATH`, `PERL5LIB`, `BEAD_HIDE_INC` | `;` |
| `/bin/sh -c` | `cmd.exe /D /S /C` |
| `$HOME` | set from `%USERPROFILE%` at startup when unset, for bead and what it starts |
| `file:///abs/x` for `/abs/x` | `file:///C:/dir/x` for `C:\dir\x` (and for canonicalize's `\\?\C:\dir\x`), `file:////server/share/x` for a UNC path; a relative `file:vendor/x` has `/` for the path's `\`. Read back the same way (`http::file_url`, `file_url_path`, `encode_path`) |
| removing a symlink | a link to a directory (a symbolic link or a junction) is removed as a directory (`platform::remove_link`) |
| a symlink's target, as an archive or bead writes it with `/` | written with `\`: Windows makes a link whose target has a `/` and then can't follow it |
| `patch -N -t --fuzz=3` for a distroprefs patch | GNU patch gets `--binary` too, or it reads an LF patch as text and refuses it |

- **Decided for Windows.**
  - `BEAD_HOME` defaults to `%USERPROFILE%\.bead`, as on Unix: short, which matters for the 260-character path limit during builds.
  - The perl is the one on `PATH` (usually Strawberry Perl, whose `gmake` and `gcc` bead finds through `%Config`). `bead perl install` from Strawberry's portable zips comes later. ActiveState, Cygwin and MSYS perls are out of scope.
  - The main CLI comes first. The front ends' parity with their tools' own Windows behaviour (`.bat` wrappers, `%USERPROFILE%\.cpanm`, `dmake` / `nmake` perls, `cmd.exe` quoting) comes later.
- **Archives.** On Windows an entry is left out, with a warning, when a path component has a reserved character (`< > : " | ? *`, a control character), is a device's name (`CON`, `NUL.txt`, `COM1`) or ends in a dot or a space, or when it differs from an earlier file only in case.
- **Static install is off on Windows.** It would have to write a `.bat` wrapper for each script, as `pl2bat` does; every dist is built with its `Makefile.PL` / `Build.PL` there, whose toolchain does that.
- **Not on Windows yet, and said so:** `bead perl install` (no prebuilt perls; use Strawberry Perl), `bead tool install` / `upgrade` (launchers are shell scripts), `--sudo`.
- **Not done, and not said:** paths handled as strings with `/` (`starts_with('/')` as the test for an absolute path or for "this argument is a path", `~`, messages that join a path with `/`), `.bat` wrappers for installed scripts, `#!` handling, the plenv lookups, the test suites' harness.

### Front ends and layering

The old front ends' command lines (`cpanm.rs`, `cpm.rs`, `carmel.rs`, `carton.rs`, `options.rs`'s parser, `cpmfile.rs` and `event/cpm.rs`) are no longer reached: `main.rs` runs every front-end name through `alias.rs`. What follows describes the layering they still have in the code.

`front::Front` (`src/front.rs`) has five variants: `Main`, `Cpanm`, `Cpm`, `Carmel`, and `Carton`. `main.rs` determines the active `Front` from `argv` once and passes it down. The engine does not know which front end is running.

| Layer | Modules | What it knows of the front end |
|---|---|---|
| Command lines | `main.rs`, `cpanm.rs`, `cpm.rs`, `carmel.rs`, `carton.rs`, `project/main_cli.rs` | Tool-specific arguments, defaults, messages, and exit codes |
| Project & lib operations | `project.rs` + `project/*.rs`, `lib_install.rs` | `App` holds its `Front` for wording (`prog()`, `full_stop()`) and conventions (`.bead/env.json` vs `.carmel/MySetup.pm`, perl ceiling, `bead.toml` indexes); `lib_install.rs` branches on `InstallExtra::lib_dest` |
| Resolver | `resolve.rs` | `Resolver::front`, for error wording |
| Engine | `engine.rs`, `resolve/picker.rs`, `store.rs`, ... | Nothing by front-end name. `options::Options` passes policy as named fields (`ui`, `no_summary`, `store_install`, `strict_pins_no_dev`, `fetch_failures_explained`, `cpanm_log`, etc.). Reports via events and decides no exit codes |

`carmel.rs`, `carton.rs`, and `project/main_cli.rs` are child modules of `project.rs` so they share `App`'s private operations. `project::command` dispatches shared Carmel-compatible commands that the main CLI falls through to.

A few places still read process-wide state instead of a handed-down value:
- `store.rs` checks `event::cpm::mode()` to choose `WARN ` vs `! ` on file-clash warnings.
- `lib_install.rs` checks `event::cpm::mode()` to leave out log tails and report failures as cpm does.
- `perls.rs` (download/selection progress lines and hints) and `cpanfile.rs` (`require` typo hint) read `front::process()` (set once from `argv` via `front::set_process`; reading before that panics in debug builds).
- `event::cpm::mode()` and `event::verbosity()` are process-wide output settings, and `sources::restrict` sets a process-wide network mode.

### Crates and TLS

Key crates (`Cargo.toml`): `clap` + `clap_mangen`, `ureq` (with `rustls` + `ring`, `webpki-roots`, `socks-proxy`), `rustls-native-certs`, `url`, `flate2` (`rust_backend`), `bzip2-rs`, `tar`, `zip`, `serde_json`, `yaml-rust2`, `toml` (parser only), `regex`, `sha2`, `libc`, `anyhow`. No async runtime (`tokio`): work is mostly subprocesses and bounded I/O, so plain OS threads are simpler.

`http::Verifier` checks server certificates against `webpki-roots` (plus `SSL_CERT_FILE` / `SSL_CERT_DIR`) first. Only if none match does it lazily load the OS trust store via `rustls-native-certs` once per run, avoiding eager keychain reads on every invocation. Setting `SSL_CERT_FILE` or `SSL_CERT_DIR` replaces the platform store, matching OpenSSL and `curl`. The crate is `rustls-native-certs`, not `rustls-platform-verifier`, on purpose: it adds roots to rustls' own verifier instead of handing the check to the OS, so verification is the same on every platform and the Linux build stays static.

Mirror credentials from `~/.netrc` / `$NETRC` (`netrc.rs`, `machine` entries only, skipping world/group-readable files) are sent as an `Authorization` header (`Http::netrc_auth`), never embedded in URLs or logs. `Http::call` follows redirects itself and forwards credentials only on the same scheme/host/port or from `http` to `https` on the same host.

bead asks for gzip and decodes it itself, except for URLs that end in an archive extension (`.gz`, `.tgz`, `.bz2`, `.zip`, ...), which are kept as sent. `ureq`'s gzip feature stays off: it decodes whatever is labelled gzip, and some mirrors label a `.tar.gz` that way.

## Perl reimplemented in Rust

Where bead does in Rust what a Perl library does for cpanm, Carton, Carmel or cpm. Each one can drift from the module it copies, so each row gives a reason to exist (usually a hot path, or avoiding a CPAN module) and how it's checked, from unit cases taken from the original's behaviour to differential and integration suites. The ported cpanm, Carton and Carmel logic isn't listed: that's the product.

**Keep this table current.** Add a row, with its reason and its check, when bead takes over something a Perl library did. Remove the row when the work goes back to perl.

| bead | Reimplements | Why in Rust | Checked by | Notes |
|---|---|---|---|---|
| `static_install.rs` | `Module::Build::Tiny` 0.053's build, as `App::cpm::Builder::Static` does it (`x_static_install: 1` builds, `pm_to_blib`, `ExtUtils::Helpers` `#!perl` scripts) | Implements the static-install spec (as `cpm` does) | `tests/cpm/t/25_static_install.t`, `tests/diff`, `tests/static-build-diff/run` (MBT's blib: paths, executable bits, contents, man page titles) | Plain copies in Rust, perl where Rust stops: a dist that uses `AutoLoader` has `lib` copied by `pm_to_blib` in perl (autosplit), man pages go through perl's `pod2man`. Omits `lib/*.PL` and XS, as `cpm` does |
| `audit.rs` | `CPAN::Audit` matching (`advisories_for`, `Version::in_range`) | `bead audit` runs without `perl` or `CPAN::Audit` | Unit tests, `tests/audit-diff/run` | Conditions within one range are ANDed, any range of the list matches, `fixed_versions` are excluded. Reads the live feed's `=V` as `==V` (as MetaCPAN does). Checks the snapshot's own version, so a release newer than the data still matches an open range |
| `version.rs` | `version.pm` parse and compare | Hot path in every resolution step | Unit tests, `tests/version-diff/run` | Lenient on `1.23-TRIAL` (reads `1.23`). Clamps components above `2^31 - 1`, as `version.pm` does |
| `requirements.rs` | `CPAN::Meta::Requirements` (ranges, `==`, `!=`, merging, string formatting) | Hot path in every resolution step | Unit tests, `tests/version-diff/run`, `tests/version-diff/strings` | Strings as CMR prints them: equal bounds keep the newer spelling, a redundant `>= 0` is dropped, dotted versions normalize, exclusions keep their order, an empty operand is an error. A requirement is kept as its string, so after `0, != X` a later `!= 0` prints `!= 0` where CMR prints `> 0`; the accepted versions are the same. Strict merge (an error on conflicting ranges or non-LAX versions) for the user's `cpanfile`/`cpm.yml` and within one dist's own `META`; lenient (`Requirements::add`) across separate dists, so the resolver reports those conflicts. Only installed relationships are merged (`conflicts` never are) |
| `meta.rs` | `CPAN::Meta`, `CPAN::Meta::Converter` (v1→v2), `CPAN::Meta::YAML` | Read for every dist | Unit tests, suites, `tests/meta-diff/run` | Keeps YAML scalars as written; last repeated key and last document win; first existing META/MYMETA file wins (as in `cpanm`). Prereqs are cleaned as Converter does: v1 spec rules, invalid module names dropped, malformed versions cleaned before the strict merge. No `CPAN::Meta` validation (a META with no name or version is still used). Rejects a few YAML forms `CPAN::Meta::YAML` takes (`key:\tval`, `\x41`) |
| `pmfile.rs` (`static_version`) | `Module::Metadata` (`$VERSION` extraction) | Hundreds of installed-module checks per run | Unit tests, `tests/static-version-diff/run` | Handles plain literal `$VERSION` assignments and POD rules; falls back to `Module::Metadata` in `perl` for dynamic expressions (`eval`, `version->declare`). A dist's `provides`, only when META has none, comes from the embedded `Parse::PMFile` run in `perl`, with PAUSE's indexing and `no_index` rules (`tests/provides-diff/run`) |
| `dist.rs` | `CPAN::DistnameInfo` (`cpanid`, `filename`, `dist`, `version`) | Every index lookup and snapshot entry | Unit tests, `tests/distname-diff/run` | Hand-ported regex; same archive extensions as `CPAN::DistnameInfo` |
| `http.rs` (`file_url_path`, `encode_path`) | `URI` 5.34's `file:` decoding (`URI->new($url)->file`) and `URI::file->new($path)` encoding | Used for `cpanfile` URLs, mirrors, and downloads; `URI` is not core | Unit tests (expected values taken from URI 5.34) | Decodes `%XX`, leaves an invalid escape as written, rejects `%2F`/`%00`, strips `?query`/`#fragment`/`;params`. `file://localhost/x` is `/x`. Treats `file://rel` as relative to the `cpanfile`, where URI reads a host. Written URLs encode everything but ASCII letters, digits and `-._~!$&'()*+,=:@/` |
| `cpmfile.rs` | `Module::cpmfile` 1.0 (`load`, `effective_requirements`) | Avoids requiring `YAML::PP` for `cpm.yml` | Unit tests, `tests/cpm/t/19_cpmfile.t`, `39_final_install.t` | Maps into the `cpanfile` model: known phases and relationships only, versions merged through `requirements.rs`, a module's later options replace earlier ones, first YAML document only. Scalars stay as written (`1.10` isn't read as 1.1); `dev: false` is false. Relative `file:` URLs resolve from `cpm.yml`'s directory |
| `cooldown.rs` (`parse_checksums`) | PAUSE `CHECKSUMS` Perl hash literal (`mtime` extraction), which CPAN.pm evals in a Safe compartment | Avoids `eval`ing downloaded files in `perl` | Unit tests, `tests/bead/t/cooldown_checksums.t` | Parses quoted strings, barewords, numbers, and nested hashes only; any other syntax gives no dates. The PGP clear-signature wrapper is skipped, not verified |
| `engine/makemaker.rs` | Two things `make` does for a Makefile `ExtUtils::MakeMaker` wrote: the `blib` directory rules (`mkdir -p`, `chmod $(PERM_DIR)`, `touch .exists`) and the `$(NOECHO) $(NOOP)` recipe lines | A dist's `make` otherwise starts some 30 processes for them, about a fifth of a cold install | Unit tests, `tests/bead/t/makemaker_shortcuts.t` (the same `blib` tree, file for file, with the shortcuts off) | Only for a Makefile that says exactly what MakeMaker writes: every `.exists` rule is MakeMaker's three lines with `CHMOD`, `TOUCH`, `NOECHO`, `DFSEP` and `PERM_DIR` at their defaults, all of them or none; `NOOP` is `$(TRUE)` and never part of a larger command, in sub-Makefiles too. Anything it can't read (a directive, a variable set twice, `+=`) leaves the Makefile to `make`, as do `make` arguments and `MAKEFLAGS`. `BEAD_DISABLE=mm-dirs,mm-noop` |
| `index.rs` | `02packages` and MetaDB readers | Simple formats, hot path | Unit tests, integration suites | Compiles `02packages` to a sorted mmap'd text table |
| `snapshot.rs` | `Carton::Snapshot` parser and emitter | Core lockfile format | Unit round-trips, `tests/carton`, `tests/carmel` | Follows `Carton::Snapshot::Emitter` ordering; normalizes requirements via `requirements.rs`, as Carton reads them through CMR |
| `unpack.rs` | `Archive::Tar` / `tar`, `Archive::Zip` | No external `tar` needed; parallel extraction | Unit tests, suites, `tests/diff` | Sanitises paths (logging skipped entries); wraps rootless archives; `BEAD_DISABLE=par-unpack` |
| `store.rs` (`Layout`), `project.rs` (`setup_pm_text`, `.bead/Bead/Setup.pm`), `project/exec.rs` | `local::lib` paths/env and `Carmel::Setup` | Core runtime setup | Integration suites | |
| `libs.rs` (`bead lib list`/`uninstall`) | `ExtUtils::Packlist`, `ExtUtils::Installed`, `cpanm -U`'s packlist-based removal | Reads plain files directly without `perl` | Unit tests, `tests/bead/t/lib.t` | Reads only the target lib's `.meta/*/install.json` and `auto/**/.packlist`, not all of `@INC`. A packlist line's `relocate_as=` attribute (a relocatable perl's) wins over the recorded path and resolves against the packlist's directory. Verifies paths stay inside the target, keeps files another packlist lists, and removes emptied directories only up to the target's own |
| `distroprefs.rs` | `CPAN::Distroprefs` matching and `CPAN::Distribution` patching | Reads CPAN.pm prefs without `CPAN.pm` or `YAML.pm` | Unit tests, `tests/bead/t/distroprefs.t`, `distroprefs_patch.t` | Uses Rust regexes (a document with look-around or backreferences is reported and skipped). `module` matches the dist's main module, taken from the dist name, so prefs apply before download. Picks `-p0` when every file the patch names exists as written, else `-p1`, as CPAN.pm guesses it, ignoring a context diff's hunk headers. Local patch files only |

## Cache, artifact repository, and lock layout

### Directory layout

| Path | Contents |
|---|---|
| `$BEAD_HOME/builds/<perl-ver>-<arch>[-pp]/<CPANID>[@<key>]/<Dist-Ver>/` | Shared artifact repository (`~/.bead/builds/` by default) |
| `$BEAD_HOME/perls/<release>/` | Managed `relocatable-perl` installations |
| `$BEAD_HOME/perls/known-sha256.json`, `perls/.lock` | Trust-on-first-use digests and the install lock, shared by all managed perls |
| `$BEAD_HOME/scripts/<hash>/` | Hidden project environments for inline scripts and `bead run --with` |
| `$BEAD_HOME/tools/<Dist>/` | Hidden project environments for `bead tool` |
| `$BEAD_CACHE_DIR/dists/<namespace>/<PAUSE-path>` | Downloaded archive cache (`$BEAD_HOME/cache/dists/` by default) |
| `$BEAD_CACHE_DIR/sources/<escaped-mirror-url>/` | Cached `02packages.details.txt.gz`, `.validators`, and mmap'd `02packages.details.txt.table` |
| `$BEAD_CACHE_DIR/audit/` | Cached CPANSA release file, live feed, and `.validators` |
| `$BEAD_CACHE_DIR/perls-releases.json` | Cached GitHub `relocatable-perl` release list (1-hour TTL) |
| `.bead/` (or `.bead/projects/<id>/`) | Per-cpanfile project state (`env.json`, `Bead/Setup.pm`) and project-wide `.bead/lock` |
| `local/` | Optional rolled-out runtime library (`.bead-rollout`, `.bead-cpanfile`) |
| `vendor/cache/` | Offline archive bundle (`bead package` / `carton bundle` / `carmel package`) |

### Artifact repository

Each built distribution lives at `<builds_dir>/<CPANID>[@<key>]/<Dist-Version>/`. The artifact is the whole build tree, with bead's records in `blib/meta/`:
- `install.json`: provides with versions, configure requirements (implicit ones too, so the snapshot can pin them), source pathname, `sha256`, and where they apply `source` key, `source_fingerprint` (directories), `git_rev` (git), `build_key`, build options, and a `distroprefs` record (`{file, fingerprint}`). Other prerequisites are read from MYMETA.
- `MYMETA.json`: copied from `MYMETA.json` or converted from `MYMETA.yml`. An artifact without the copy is read from the build root's MYMETA files.
- `bead-files.json`: the manifest of what the build installs. The import writes it last, so its presence marks a whole import, and its mtime is the artifact's import stamp.

The repository is keyed by the perl's version and archname. There is no hash of the perl binary or of a dist's XS dependencies. Several versions of a dist live side by side.

Artifacts are shared and normally immutable: the first complete import wins, because another process may already be installing from it. One is replaced only when the build was forced (`--reinstall`), when it's incomplete or failed the hash lock, or when it comes from a mutable source (below). The replacement is one atomic directory swap where the OS has one.

A release with a PAUSE path and no author uses `_` as `<CPANID>`. Non-PAUSE builds (URLs outside `authors/id/`, local archive files, directories, git repositories) use `_<12-hex-sha256>` via `engine::source_key` (`url:URL`, `file:<real>`, `dir:<real>`, `git:URL@COMMIT`, or `git:URL#REF`), so distinct sources with the same dist name never collide. `install.json` records the key as `source`, which a cpanfile `url` pin matches (`Artifact::built_from`; a build without it is matched by its `target`). A build of a non-PAUSE source always replaces the one at its path.
- **Directories** record `source_fingerprint` (`store::dir_fingerprint`: file names, sizes, and mtimes excluding build leftovers, VCS dirs, `local`, `.bead`, `.o`, `.bs`, and `.c` next to `.xs`). A cpanfile `url` pin takes the build only while the fingerprint matches. A build without a fingerprint counts as changed.
- **Non-PAUSE archives** record `sha256`. A local archive file is hashed again, once per run (`Artifact::source_unchanged`). A remote URL that's already built isn't downloaded again by a project install, so a change there is seen only when something downloads it; then a build from different bytes replaces the artifact (`store::import_replaces`), and the same bytes keep the first build.
- **Limit of `--frozen` for these.** `cpanfile.snapshot.sha256` has no entry for a non-PAUSE archive, so `--frozen` doesn't check its bytes.
- **Naming.** A non-PAUSE dist with no META file, or whose archive isn't named for it (GitHub's `v1.0.tar.gz`), is named by what its configure writes to MYMETA, so the snapshot, the summary and `bead list` agree with the build. Otherwise the archive's name stays (`Try-Tiny-0.32-patched`).
- **Build options / distroprefs** append `@<key>` (`distroprefs::build_key`), separating customized builds from plain ones.
- **Static install** is on by default for a dist with a META.json or META.yml that says `x_static_install: 1`, as in `cpm` and `cpanm --static-install`. cpanfile build options, a recipe that changes the build, sudo, `--uninst-shadows`, `--no-static-install` and `BEAD_DISABLE=static` turn it off. All other dists run `Makefile.PL`/`Build.PL` and `make`/`./Build`.

A requirement that an artifact satisfies (by its provides) needs no fetch or build. A dist being built gets its dependencies' blib directories on `PERL5LIB`, not an installed tree.

### Pure-Perl builds

Pure-Perl builds (`PUREPERL_ONLY=1` in `PERL_MM_OPT`, `--pureperl-only` in `PERL_MB_OPT`) live in a separate `<perl-ver>-<arch>-pp/` repository (`App::builds_dir`), so compiled and pure-Perl artifacts never stand in for each other. Nothing in `install.json` says which a build is: the repository does.

- **Precedence (`Ctx::pure_perl`)**: CLI (`--pure-perl` / `--no-pure-perl`) > `.bead/env.json` explicit choice > `BEAD_PURE_PERL` > shell (`PUREPERL_ONLY=1` / `--pureperl-only`) > `bead.toml` `install.pure-perl` > off. A choice made on the command line is recorded in `env.json` as explicit. `add`, `update`, `remove` and `run` keep an explicit choice and recompute an inherited one. A plain `bead install` chooses again, without the recorded choice. Commands that read the installed state (`Ctx::as_installed`: `list`, `tree`, `show`, `package`, `test-deps`) use whatever `env.json` recorded. `project_state::check` reports `Stale::PurePerl` when an inherited source changes.
- **Not in the snapshot.** The snapshot doesn't record the mode. `BEAD_PURE_PERL` and `bead.toml` count only in a main CLI project, so a script's own environment follows only the shell. A tool records `pure_perl` in `tool.json` and `bead tool upgrade` keeps it. `bead run --with` builds its extras as the project's `env.json` records.
- **Compiled fallback warning**: After resolution, every artifact in a pure-Perl install, built now or reused, is checked for compiled libraries ending in `dlext` (`store::warn_compiled`). A dist with no pure-Perl fallback still installs, with a warning naming its compiled files, repeated whenever it's reused (not with `-q`). So the `-pp` repository doesn't guarantee an XS-free build.
- **Builds made in the default repository** under the shell's `PUREPERL_ONLY=1` can't be told apart from compiled-free builds. `--reinstall` rebuilds one.
- **Local directories**: An ordinary build of a user's directory runs in place. A pure-Perl build of one is made in a clean copy in the work dir (`store::clean_source_copy`), so compiled files left in the source tree's `blib/` are excluded.
- **`bead lib install --pure-perl` and `bead tool install --pure-perl`**: Build into `-pp` with the same warning. In a lib that already has a compiled install, `Options::replace_compiled` ignores modules in the arch dir and `drop_left_behind` removes stale compiled files from the previous `.packlist` so they cannot shadow the pure-Perl copy.
- **Front ends**: `bead cpanm --pp` runs real installs; `bead cpm install --pp` and shell `PUREPERL_ONLY=1` for `cpm`, `carmel`, and `carton` build into `-pp` without the warning.

### Download cache

Remote archives with a PAUSE path are cached under `$BEAD_CACHE_DIR/dists/<namespace>/<PAUSE-path>`. A `file:` mirror is read in place.
- **Namespaces (`cache_namespace`)**: Public CPAN hosts share `cpan`, over `http` and `https` alike. An `https` host root with no credentials uses its host name. Any other mirror uses its sanitized host/path plus a 12-hex hash of scheme, credentials, host, and path, so those never share across schemes or logins. Credentials are only ever in the hash.
- **Immutability**: A PAUSE path names one archive for good. A cached archive is never fetched again, even under `--reinstall`. An archive is written to the cache only after unpacking and passing any integrity check; a cached archive that fails either is evicted and re-downloaded. There is no command to clear the cache: deleting files under `$BEAD_CACHE_DIR/dists/` makes bead fetch them again when it next builds them, which, with `bead lib install --reinstall` (the build made from the old archive is otherwise reused), is the answer for a mirror that republished a path. A project's `cpanfile.snapshot.sha256` then names the changed archive until its line is removed.
- **`bead package`** puts the archive of every snapshot entry into `vendor/cache`, with a `modules/02packages.details.txt.gz`: pins another OS or perl needs and test pins included; without a snapshot, the resolved artifacts. It looks only in the cache namespaces of each dist's own mirrors (its `dist` pin's `mirror`, else the project's), never another mirror's archive at the same path, and downloads what's missing from those mirrors. Cached and fetched archives are checked against the lock's hash. `--cached` fetches nothing. A dist with no PAUSE path (`url`, `git`) is left out with a warning.

### Locks and atomic writes

| Lock | Path / target | Purpose |
|---|---|---|
| Build lock (`store::BuildLock`) | `<builds_dir>/<owner>/.<Dist-Ver>.lock` (flock, unlinked on drop) | Deduplicates concurrent builds of the same CPAN release across processes. Best effort: where locking fails, the atomic import still protects the artifact, but a dist can be built twice |
| Project lock | `.bead/lock` (flock) | Serialises the main CLI's installs and snapshot writers for one root, whichever cpanfile (`install`, `add`, `remove`, `update`, `reinstall`, `test-deps`, `audit --fix`, `run` auto-install) |
| Rollout lock | `flock` on the parent directory of `local/` (via `atomic::FileLock::take_dir`) | Serialises concurrent rollouts across the main CLI and front ends without creating a lock file. Best effort, where the file system can lock a directory |
| Index dir lock | `flock` on the index cache directory | Serialises replacing `02packages` and its `.validators` file. Best effort |
| Script environment lock | `$BEAD_HOME/scripts/<hash>/.lock` | Serialises installs of one script environment |
| Perl install lock | `$BEAD_HOME/perls/.lock` | Serialises managed perl installs |
| Tool lock | `$BEAD_HOME/tools/.lock` (flock) | Serialises `bead tool` installs, upgrades, and uninstalls |

- **Build-lock protocol**: The engine holds a release's build lock while it fetches, configures, builds and imports it. It lets go while the task waits for dependencies, so two processes never wait on each other, and takes it again afterwards, checking again for an artifact another process made meanwhile. Under `split-deps` it also lets go after the build, before the import. The other process polls (`Next::Later`) and uses the artifact.
- **Artifact import**: Stages into `<owner>/.<Dist-Ver>.tmp.<pid>.<thread>.<n>` (`atomic::temp_path`) and swaps into place. An import that finds a complete artifact there (its manifest and `install.json`) keeps it, unless it must replace it (above). `Repository::load` ignores all dot-names. It sweeps a staging dir only when its PID is dead and it hasn't changed for an hour: a repository shared between machines holds other machines' PIDs.
- **Project state publication (`atomic::publish`)**: After builds and rollout succeed, writes temp files and renames in order: `cpanfile.snapshot.sha256` → `cpanfile.snapshot` → `Bead/Setup.pm` → `env.json`. A failed install leaves all of them as they were. Publication is ordered, not transactional: a crash between renames leaves a stale `env.json` (which `bead run` and `bead exec` check) or a `.sha256` that hashes an archive the snapshot doesn't list (which `--frozen` refuses, saying how to repair it).
- **Other files**: Standalone state and cache files are replaced with `atomic::write_atomic` (a temp name unique per process, thread and call, then a rename). A few are written inside a staged directory that is swapped in whole (a tool's environment, a rollout's marks) or by a command's own logic (`bead init`, `bead perl pin`).

### Staged installs, rollouts, and file clashes

Parallel real installs into one library race on packlists, `perllocal.pod` and shared directories. So every dist builds in its own work dir against its dependencies' blib directories, the result is imported into the artifact repository, and nothing is written into the target until the end. A dependent can start as soon as its dependencies are built. Only the **runtime closure** (`ResolvedGraph::runtime_closure` for projects; `Engine::graph` for `bead lib install` and `cpm`) is copied into `local/` or `-L DIR`. That also leaves out test modules a dist misdeclares as build requirements.

- **Which roots (`App::deploy_set`)**: The main CLI resolves, builds and pins the runtime, test and develop requirements and every feature. `--local` copies the runtime requirements of the selected features and their closure. `--with-test` and `--with-develop` add those phases for that rollout only; a later plain `bead install` syncs `local/` back to the runtime requirements and removes what it didn't roll out. `.bead/env.json`'s `@INC` keeps every phase, so `bead exec` still finds test and develop tools. Phases and features are separate: a cpanfile `feature 'test'` is not the test phase.
- **Rollout (`store::rollout_all`)**: Copies runtime artifacts via the target perl's `ExtUtils::Install`. After each ordinary artifact it verifies that the manifest's lib, arch, script and bin files landed in the target (man pages, dists with an `INSTALL.SKIP` and metadata-only copies aren't checked), and fails when they didn't: `ExtUtils::Install` installs nothing, silently, when the directory it reads is swapped away. A rollout whose artifact was replaced under it retries from the new one. For `bead install --local` and `bead carton install`, rollout also writes `<arch>/.meta/<dist>/install.json` and `MYMETA.json`: Carton rebuilds a snapshot from those and drops every dist without one. `bead carmel rollout` writes no `.meta/`.
- **Atomic `local/` swap (`swap_rollout`, `recover_rollouts`)**: Under the parent-directory flock, bead builds the new tree in `.local.tmp-<pid>` (marked with `.bead-rollout-scratch`), hard-links any user-owned files in `bin/` and `man/`, and swaps `lib/perl5/`, `bin/`, `man/`, and marks into `local/` via renames (moving old entries to `.local.old-<pid>` and rolling back on failure). Unrelated files in `local/` (e.g., `notes.txt`, `lib/App.pm`, `vendor/cache`) are untouched. A file in `bin/` or `man/` that no artifact of the old rollout installed is kept, unless the new rollout has that path; when an old artifact is gone, its files are unknown and kept too.
- **Recovery**: On entry under the lock, `recover_rollouts` removes a killed rollout's `.local.tmp-<pid>` and puts a `.local.old-<pid>` back. Only a directory a rollout made counts (`is_scratch`): that name with a process id, a real directory, holding `.bead-rollout-scratch`. An empty directory with a rollout's name counts too, and so does one holding nothing but an empty mark: a rollout killed before it wrote the file, or between making it and writing it. A user's `.local.old-backup` or a link is never read or removed. Old entries are removed only once each is back in place; one that can't be put back is an error naming the directory, and the next run tries again. Without the lock nothing is swept.
- **Ownership & marks**: `.bead-rollout` lists each artifact's path and import stamp, and says whether the lib has install records; an install that would write the same mark skips the rollout. Every later install of the cpanfile keeps its rollout in sync, and `bead exec` puts that `local/` ahead of the artifact paths. The main CLI writes `.bead-cpanfile`, the cpanfile that owns `local/`, and refuses to roll another cpanfile out over it; a rollout without that file belongs to the root `cpanfile`. The Carton and Carmel front ends don't apply that check.
- **Taking over a `local/`**: It must be new, empty, marked (`.bead-rollout` or Carmel's `.carmel`), or what an installer such as Carton or `cpanm -L` left (in `lib/`, `bin/`, `man/` and `share/`, only files under `lib/perl5/` or listed in one of its `.packlist`s). Other files in those directories (a `lib/Project.pm`, a `bin/mine`) make an unmarked `local/` refused before anything is built or written. Unrelated top-level entries don't count.
- **File clashes (`store::file_clashes`)**: When two dists install the same file in `lib/perl5`, arch, or `bin/`, bead warns once per file naming the winner (`! ` normally, `WARN ` in `cpm` mode; not with the main CLI's `-q`). Man pages and dists with an `INSTALL.SKIP` aren't counted. cpanm and Carton say nothing; the later install overwrites. Who wins:
  - A rollout: the first in walk order, as the first on `@INC` is the one perl loads. `rollout_chunks` installs clashing artifacts in reverse order. The main CLI, Carton and Carmel use the resolver's walk order, which is also `bead exec`'s `@INC` order, so `local/` and `bead exec` load the same copy. `bead lib install` and `cpm` use `GraphRec::walk_order`, not the order builds finished.
  - `--use-install-command`: the last one, dependencies first.
  - `bead cpanm`: the last one installed, in completion order (`store::note_installed`). With parallel builds that order can vary.
- **`--use-install-command`** (`bead lib install` and `bead cpm install`): Runs each dist's `make install` / `./Build install` one at a time via `Engine::install_command`, in `GraphRec::runtime_order`. The build was configured for bead's staging lib, so the destination goes on the command line. For `-l`/`-L`: `INSTALL_BASE` plus `SITEARCHEXP`/`VENDORARCHEXP` pointing into it, so the `.packlist` `ExtUtils::Install` merges is the destination's own (`--install_base` for Module::Build). For the site library: the Config `INSTALL*` dirs. Afterwards bead relinks XS modules and installs `.meta/<dist>`, as a rollout does. A static build has neither Makefile nor Build and is rolled out as usual.
- **`bead lib install --dry-run`**: The engine's scandeps mode (cpanm's `--scandeps`) with `format = "plan"`: dists are resolved and fetched, and configured only when their META leaves the requirements to Makefile.PL/Build.PL (`dynamic_config`). Configure requirements aren't installed first, so a dist whose Makefile.PL needs a missing module is marked in the plan with only its META's requirements; for a target that fails the run. `Options::scan_requirements` (`-v`) records each dist's requirements with their phases for the plan. Nothing is built or rolled out, and the destination needn't be writable.
- **`bead cpanm`** doesn't use the artifact repository for its installs. It runs each dist's real install target in its work dir right after its build and tests, one at a time under the install lock.

## Resolution, indexes, and sources

### Package indexes

In the main CLI, package indexes (`indexes.rs`) come from three layers merged by `indexes::merge` (deduped by URL, nearest layer's default wins):
1. Command line: `-i`/`--index`, `--default-index`
2. Environment: `BEAD_INDEX` (comma-separated), `BEAD_DEFAULT_INDEX`
3. Project: top-level `cpanfile` `mirror` lines, then `bead.toml` `[[index]]` entries

A module pin (`requires 'X', mirror => URL` without `dist`/`url`/`git`, or `bead.toml` `[sources]`) routes that module to a single index; `explicit = true` indexes serve only pinned modules.

- **Validation**: `bead.toml` is checked when read, with `path:line`: duplicate index names, two defaults, a default that is also `explicit`, a `[sources]` entry naming no `[[index]]`, and a URL with a login, query or fragment are errors. Logins go in `.netrc`; one given by a flag or the environment is used and never written. The settings the indexes replaced (`BEAD_MIRROR`, `BEAD_MIRROR_ONLY`, `install.mirror-only`, `--mirror` / `--mirror-only` on `bead lib install` and `bead tool install`) are errors naming their replacement.
- **Saving**: `bead add -i URL` saves the index as an `[[index]]` named by its host, ahead of `bead.toml`'s others, and restores both files together on failure or a signal. `bead audit --fix --force` changes only the version of the declaration it widens and saves no index.
- **Conditional re-check (`index::mirror_index`, `Http::mirror_checked`)**: On every run that looks modules up, bead re-checks each remote `02packages.details.txt.gz` with a conditional request using the stored `ETag` and `Last-Modified` from `<file>.validators` (bound to the final post-redirect URL without credentials). It sends the server's validators, not the copy's download time: a mirror synced with `rsync -t` can republish an index with an older mtime. `BEAD_INDEX_MAX_AGE` (or `bead.toml` `[install]` `index-max-age`, default `0`) skips the request while the last check is within that age (future timestamps are never fresh). A `304` touches `.validators` without rewriting the archive so the compiled table stays valid. A `200` is validated before replacing the cached copy, and the table is written from that same read (`index::Checked`, tied to the file by its length and gzip trailer), so a new index is decompressed and parsed once. On transient failure (`http::Unreachable`: connection error, timeout, 5xx/429 after retries, refused proxy, or invalid body), bead uses the cached copy with one warning per run; `404`/`410` or failure with no cached copy is an error. A `file:` mirror's index is read directly each run. Offline (`--cached`), no index request is made: the cached copy, or an error. A run fully covered by the snapshot makes no index request.
- **Index table**: `02packages.details.txt.gz` is parsed once into a sorted tab-separated text table (`02packages.details.txt.table`) under `$BEAD_CACHE_DIR/sources/<escaped-mirror-url>/` and memory-mapped (`Mmap`) on later runs. Lookups are local, which removes cpanm's per-module cpanmetadb round trips.
- **Strict ownership (`Lookup::Owner`)**: Configured indexes are searched in order, default last. A public CPAN mirror in the list keeps its place. The first index listing a module owns it at every version: a version it can't satisfy fails, naming the index, and never falls through to a later index. One exception: when the default is public CPAN, an unpinned module a public index owns can still take an older release from CPAN's history. An unreachable index or a broken `02packages` line for the module (`PackagesIndex::lookup_checked`) is an error, not absence; the lookahead fetches nothing for such a module and the task's own lookup reports it. An index with no usable release at all (`PackagesIndex::has_release`) is a failed download.
- **Public vs private default**: A public CPAN default (`indexes::public_cpan`) keeps `cpanmetadb` and MetaCPAN for version history and dev releases. Its archives come from a named public default first, then the built-in chain (`www.cpan.org`, `cpan.metacpan.org`, BackPAN), deduplicated. A non-public default (`IndexSet::replaces_cpan`) runs mirror-only with no public metadata lookups: no history, no dev releases, no CHECKSUMS dates.
- **Private isn't automatic.** With a private index ahead of a public default, a name the private index doesn't list still reaches `cpanmetadb` and MetaCPAN. That is accepted, and `-i`'s help says so. To keep names private, make the private index the default.
- **Archives follow the owner (`Dist::exclusive`)**: A listed or pinned index, public or not, serves its own archives and gets no lookup service's host and no `www.cpan.org` fallback. A pinned module, or one a non-public index owns, takes a build from the artifact repository only if it's of the archive its index lists, takes no developer release from MetaCPAN, and takes no older release from elsewhere for the cooldown or the perl ceiling. A snapshot's archive, whose index isn't recorded, is tried on the searched indexes in order, then on the default's chain.
- **Update and unversioned packages**: When a module's index entry has no version, `bead update` uses a versioned package of the same release instead. For a pinned module it's looked up on the pinned index and pinned to it for the run (`App::update_pins`), so public CPAN's dist of the same name doesn't answer for it.
- **Latest must be readable**: For the main CLI's "latest" (`bead list --outdated`, `bead update`), an index that can't be read is an error, not "nothing newer". A front end's mirror stays best effort.
- **Multi-index integrity**: With several indexes a pathname alone doesn't say where an archive came from. When any index besides the default is configured (`IndexSet::has_others`), `--frozen` requires `cpanfile.snapshot.sha256` with an entry for every archive (`Engine::require_hashes`), checked when the archive is fetched, before any of its code runs. In that case `Engine::check_cached_builds` / `passes_lock` also verifies existing artifacts against the lock before putting them on `PERL5LIB`. A build that fails is rebuilt from a checked download and stays rejected for the run, by directory and import stamp (`Engine::rejected`), so the archive its rebuild fetches can't vouch for the old build. Refusals report `engine::REFUSED`, not a failed download. `BEAD_NO_INTEGRITY=1` disables this. Otherwise the project's check after the install compares the hashes.
- **Default (no configured indexes)**: Uses `cpanmetadb`, MetaCPAN, and `02packages` (`cpan.metacpan.org`, or `www.cpan.org` for `bead lib install`) best-effort, with no owners and no early build checks.
- **Front ends** keep their own flags and never read `BEAD_INDEX`, `BEAD_DEFAULT_INDEX`, or `bead.toml`: cpanm's `--mirror`/`--mirror-only`/`-M`/`--cascade-search`, cpm's `--mirror`/`--mirror-only`/`--resolver`, Carton's `PERL_CARTON_MIRROR`, and Carmel's first cpanfile `mirror`, used as `-M`. For them a broken index line is skipped with one warning.
- Index URLs in traces and diagnostics have passwords and query values masked (`log::redact_uri`).

### Source policy

`sources.rs` says which services a run may contact. Every lookup goes through it. The mode is process-wide and `sources::restrict` only ever makes it stricter.

| Service | Normal | Mirror-only | Offline |
|---|---|---|---|
| Project / configured index (`02packages`, archives) | yes | yes | `vendor/cache` only |
| Public CPAN `02packages` and archives | yes | no | no |
| `cpanmetadb` / MetaCPAN lookups | yes | no | no |
| Release data (dates, perl ceiling, history, `--dev`) | yes | public CPAN mirror only | no |
| CPANSA advisory feeds | yes | yes | cached copy only |
| GitHub API (`relocatable-perl`) | yes | yes | no |

- **Modes**: Mirror-only is a default index that replaces public CPAN, a front end's `--mirror-only`, and Carton's `--cached` (its `vendor/cache` as a `file:` mirror, with no CPAN fallback). Offline is `bead install --cached`, whose index is `vendor/cache`, and `bead package --cached`, which copies from the download cache and fetches nothing.
- A front end's mirror-only with no mirror stays mirror-only, so a DarkPAN's names never reach the metadata services.
- Release data under mirror-only stays allowed when every mirror is public CPAN, whose names are public anyway. A DarkPAN's releases go undated.
- Advisory feeds and the perl release list are allowed under mirror-only because they name no package.
- Direct `git` and `url` requirements are outside the index model.

### One resolver (`Picker`)

`resolve/picker.rs` holds the ordered source list for both the project walk (`Picker::build`) and the engine's per-dist lookups (`Picker::release`). A source answers with a build when it has one, else with a release. A project install makes one Picker and gives it to both, and Pickers share the indexes they load, so a mirror's `02packages` is parsed once a run.

The order for the front ends (no index plan):
1. The run's own picks
2. Explicit dev releases
3. Snapshot pins
4. `cpanfile` `dist` / `url` / `git` sources
5. Modules deferred to the engine (under a cooldown it picks by date, since a build in the repository may be too new)
6. Artifact repository
7. Explicit targets (URL, path, git)
8. Index lookups (pin index, preferred mirror, `cpanmetadb`, MetaCPAN, mirrors' `02packages`)

The main CLI (with an index plan) moves dev releases and the artifact repository after explicit targets: a snapshot pin, the cpanfile's own source and an index pin come before a developer release, which is never looked for under `--frozen`.

- **MetaCPAN** is asked only when an exact or ranged version needs a release that isn't the latest, and for `Foo@1.23`. An exact `== V` can select a developer release; an ordinary range can't. The main CLI says so once per module when a run brings one into the snapshot (not with `-q`, not in the front ends).
- **cpm resolvers**: `--resolver` entries precede the defaults and `--no-default-resolvers` omits the defaults. When installing from a cpanfile, the project's `cpanfile.snapshot` is one of cpm's defaults: it follows the `--resolver` entries and isn't read with `--mirror-only` or `--no-default-resolvers`. `--resolver metadb[,URI,MIRROR]` asks the MetaDB at URI and downloads its answers from MIRROR alone, as cpm builds one download URL; a bare `metadb` takes `--mirror` the same way.
- **`--cascade-search` (`Picker::cascade`)**: An index's answer that doesn't satisfy the requirement is passed over for the next source's, also when the answer came from the pins' index.
- `Picker` also owns cooldown filtering, the perl ceiling, and front-end queries (`Picker::latest_index`, `Picker::latest`, `Picker::newest`, `Picker::has_release`).

### What a new requirement resolves to

- With a `cpanfile.snapshot`, a requirement the pinned dist satisfies resolves to that dist with no network lookup.
- In an install (not `--frozen`), a requirement new to the snapshot (all of them, without a snapshot) resolves to the index's version exactly: the project mirror's if there is one, else CPAN's. It doesn't take another satisfying build from the artifact repository.
- A cpanfile `dist => 'AUTHOR/Dist-1.0.tar.gz'` pins the module to that archive and that author's release, even when the repository has a newer build that satisfies the version. Without an author it pins the dist name and version.
- A requirement that core satisfies stays with core on the first install too, in the main CLI and `bead carton`, so the snapshot doesn't depend on whether core lags CPAN. `bead carmel` raises it to the latest, as Carmel does.
- In the main CLI, `bead update` with no arguments keeps on core what the snapshot doesn't pin and keeps updating what's pinned from CPAN. `bead update Time::Local` takes CPAN's release.
- `bead update` and `bead carton update` stay within the cpanfile's ranges. `bead carmel update` takes the latest and reports a conflict when the range excludes it.

### Core modules and cross-perl snapshots

- **One core rule (`CoreList::count`, `perl::core_count`)**: `Engine::have` and the project resolver (`App::core`) both go by it. For self-contained libs and projects, a module counts as core at the version in the core list (`--target-perl`, the `requires 'perl'` floor, or the running perl's `Module::CoreList`), provided its file actually exists in perl's core lib. With no list (cpanm into this perl) it counts at the version installed there. Deprecated core modules never count as satisfied by core, so snapshots pin them from CPAN.
- **One process, one version**: When core meets a runtime requirement but another dist needed a newer release of that module, the runtime closure follows the graph's build.
- **Cross-perl floor (main CLI only)**: When `cpanfile` declares `requires 'perl', R`, a module counts as core only if every stable perl from `R` up (including the running perl) has it in core, at the lowest of their versions. So the snapshot also pins what older or newer perls lack, and the engine is handed the same list. `bead carmel` and `bead carton` use the running perl.
- **Newer core over an older pin (main CLI only)**: Resolution stays against the floor (`requires 'perl'`, else the running perl), so `requires 'Carp', '1.50'` with `requires 'perl', '5.024'` pins CPAN's Carp-1.50 on any perl. A pin stays in the snapshot while it's reached, whatever the running perl's core has: without `requires 'perl'`, a pin core satisfies is kept too (`Resolver::keep_pins`), as the snapshot may have been made on an older perl. At install, the snapshot's dists whose every package is in the running perl's core at the pinned version or newer, with its file on the project's isolated `@INC` (a minimal OS perl can lack a module its CoreList names), are candidates (`App::core_substitutes`). The walk leaves a module to core when its snapshot dist is one and core's version meets what's asked so far (`Resolver::subst`, `on_core`); a dist whose core versions a final merged requirement rules out (`< 1.52`) is dropped from the candidates and the pass runs again, so the state is the last pass's. Such a dist isn't built (the engine's dependency checks count it met: `Engine::set_core_substitutes`, under `--frozen` too), isn't on `@INC` or in `local/`, and `bead list` marks it (`Carp (1.54, core; cpanfile.snapshot pins Carp-1.50)`). When core is newer than the pin, the install says `Using core Carp 1.54 (perl 5.44.0) in place of the pinned Carp-1.50`; at the same version it says nothing. A plain `bead update` keeps such a pin (core meets every requirement on it); `bead update Carp` re-picks it against the floor (`App::repick`). Writing the snapshot keeps the reached pins left to core, and what they require (`keep_core_pins`). A pin this run added is left to core by a walk over the snapshot as written (`core_regraph`). `hidden_inc` keeps a vendor dir holding a module core by the floor or by the running perl. `ENV_VERSION` 3 makes older environments install again. A requirement nothing on the floor satisfies, where a later perl's core does, fails naming that perl (`perl::first_core_satisfying`): `raise the cpanfile's requires 'perl' to '5.026'`.
- **Cross-OS snapshots (main CLI only)**: The snapshot is a union of pins with no markers. An install ignores an entry it doesn't reach. Writing the snapshot keeps old entries another OS or perl needs: those reached from the requirements the old snapshot recorded for dists still pinned at the same release, which keep both machines' recorded requirements. When unreached old entries exist (only then), the `cpanfile` is also evaluated under the other `$^O` values among `darwin`, `linux` and `MSWin32` (`CpanFile::load_for_os`), and those requirements (runtime, test, develop, every feature) reach old entries too. An OS whose evaluation dies is skipped. A requirement this machine resolved itself keeps nothing: an old entry it left out is now core's.
- **Perl ceiling**: A release that needs a newer perl than `requires 'perl'` allows (or than the running perl in `bead carmel` and `bead carton`) is passed over for the newest older release that fits, before it's built. The perl a release needs comes from the artifact's MYMETA when built, MetaCPAN's cached answer (`release-perl-metacpan`), else the archive's META once fetched. Not under `--frozen` or `--cached`, and not for snapshot pins, `== V`, `dist`/`url`/`git` sources or privately owned modules. When nothing older is known to fit, or META disagrees with MYMETA, the release is built and the main CLI's check after the build puts `< V` on the modules it was picked for and resolves again. When release metadata shows that no release in a range runs on the perl, resolution fails before building. A cpanfile pin (`== V`, `dist`) to a too-new release is an error and no snapshot is written.
- **Dynamic configuration**: Static prereqs come from `META`; when `dynamic_config` is true or `META` is missing, `MYMETA` after configure is authoritative and the scheduler grows the dependency DAG dynamically.

### Release cooldown

`cooldown.rs` holds back releases newer than `cooldown` (`--cooldown TIME`, `BEAD_COOLDOWN`, or `bead.toml` `install.cooldown`). It doesn't apply to an exact `==` requirement or a snapshot pin.
- **Dates** come from MetaCPAN (cached) with a fallback to PAUSE's `CHECKSUMS` on `www.cpan.org` (`cooldown::checksums_date`, `parse_checksums`, fetched once per author directory per run, `mtime` treated as end of UTC day, cached with MetaCPAN's dates). A fresh upload is in `02packages` and on the mirrors before MetaCPAN's API has it, which is why there is a fallback.
- **Missing from `CHECKSUMS` means old.** A file `CHECKSUMS` doesn't list is taken as deleted from CPAN and BackPAN-only (`cooldown::NOT_NEW`); it isn't held back and nothing is cached for it. PAUSE writes `CHECKSUMS` at upload, before it indexes. The accepted risk is an upload that reaches `02packages` before its `CHECKSUMS` entry, which would pass as old.
- **Unreadable means too new.** When the date source can't be read (`www.cpan.org` unreachable, a 404, not a `CHECKSUMS` file), a public CPAN release with no known date counts as too new.
- **Public CPAN is a fixed host list** (`indexes::public_cpan_host`: `www.cpan.org`, `cpan.org`, `cpan.perl.org`, `backpan.perl.org`, `cpan.cpantesters.org`, and `metacpan.org` hosts). Any other mirror, regional ones included, is treated like a DarkPAN: an undated release is used, and a dated one is still held back.
- **Layers**: The duration and the exemptions resolve independently (`cooldown::resolve`). `BEAD_COOLDOWN=` (set but empty) is unset; `BEAD_COOLDOWN=0` turns a lower layer's cooldown off. An exemption list a layer sets replaces the lower ones' and never merges; an empty list clears them. A bad value fails at startup, and a value a higher layer overrides is never looked at.
- **Exemptions** (`--cooldown-exempt`, `BEAD_COOLDOWN_EXEMPT`, `install.cooldown-exempt`) match a package name, or the dist name of the release that provides it, exactly (`cooldown::Policy::applies`). Where the dist isn't known yet (the lookahead) only the package name counts. A name with whitespace is rejected.

## Concurrency and scheduling

Each distribution is a task in `engine/sched.rs`:

```
resolve -> fetch -> unpack -> [configure requires] -> configure -> (read MYMETA)
        -> [build, runtime and enabled test requires] -> build + test (+ install) -> import -> done
```

- **Fixed worker pool**: `jobs.max(1) * 2 + 16` worker threads run ready steps (`Work`). Each step runs to the next point where the task has to wait and returns `Next`: `Wait` parks the task on the tasks it depends on, `Cpu` asks for a build slot, `Go` continues at once, `Later` polls while another process holds the dist's build lock, `Done` ends it. A waiting task holds no thread, so the thread count doesn't grow with the dependency tree.
- **Resource limits**:
  - Build slots (`-j`, default CPU count): shared by configure steps and the combined build, test and install step. Static installs without tests take no build slot.
  - `make -jN`: a build borrows up to seven free slots besides its own, with a floor of `min(4, jobs)`, and is retried serially when the parallel make fails. The floor is there because `-j` is fixed when make starts.
  - First steps: at most 16 lookup/download/unpack steps run at once (`IO_STEPS = 16`).
  - Unpack gate: 2 concurrent unpacks, shared with the lookahead.
  - Lookahead pool (`engine/lookahead.rs`): 8 more I/O threads that resolve (from already-loaded indexes), fetch, and unpack `META` `requires` recursively as soon as a dist unpacks. It reads a dynamic META's requires too, but nothing is configured or built on a guess. Not at `-j1`.
- **Priority order for build slots**:
  1. `config-first`: modules needed before a dist can configure
  2. `discover-first`: configure steps, which uncover the rest of the graph
  3. `xs-first`: builds compiling C code, the longest steps
  4. Everything else

  Within a level, `chain-first` picks the step with the longest estimated chain of unfinished dependents (using running step means with priors of 250 / 300 / 1000 ms for configure / pure-Perl build / C build); ties break by arrival order.
- **Early starts & dependency splitting**: `static-early` starts a dist's build and runtime dependencies at unpack when `dynamic_config: 0`, since MYMETA can't change them. `split-deps` starts the build as soon as build dependencies finish, while runtime-only dependencies continue in parallel; the task waits for them before its artifact is saved, fails when one fails, and retries a failed build once they're there. Both apply only to parallel installs into the artifact repository with tests off.
- **Cycles and failures**: `reaches()` detects edges that would close a cycle, of any phase, and marks them satisfied ("Already tried"); the dependency check afterwards decides. A failing dist fails its dependents ("Bailing out") while unrelated branches finish. With `-j1`, dependencies install sequentially in `cpanm` order.
- **Signals**: `runner::forward_signal` catches `SIGINT`, `SIGTERM`, and `SIGHUP`, sets `runner::interrupted` (suppressing further event output via `event::unless_interrupted`), clears any live status line, runs registered cleanup (`runner::undo_on_signal`, e.g., restoring `cpanfile` on `bead add`), sends `SIGTERM` to the child process groups, flushes buffered `build.log` blocks if it can take the locks without waiting, and re-raises the signal.
- **Tests that guard the scheduler**: cycles (`tests/cpm/t/31_circular_dep.t`, `tests/bead/t/global_merge_inflight.t`), a failing dist failing exactly its dependents (`tests/cpm/t/36_fail.t`, `tests/cpanm/t/bailout.t`, `tests/bead/t/build_failure.t`), timeouts (`28_timeout.t`, `configure_timeout.t`), the thread count (`thread_budget.t`), parallel make (`parallel_make.t`), configure ordering (`config_deps.t`, `22_toolchain.t`), MYMETA dropping a META requirement (`mymeta.t`, `features.t`), a build that needs an undeclared runtime requirement (`build_needs_runtime.t`), and the build lock and import (`build_lock.t`, `import_staging_dir.t`, `rollout_replaced_artifact.t`, `rollout_installs_nothing.t`).

### Build shortcuts (`BEAD_DISABLE`)

`BEAD_DISABLE` (or `bead.toml` `install.disable`) accepts `all` or a comma-separated list of flags to isolate build issues:

| Flag | What bead normally does |
|---|---|
| `static` | Build `x_static_install: 1` dists directly without `Makefile.PL`/`Build.PL` |
| `make-j` | Pass `-jN` to `make` using free build slots |
| `split-deps` | Start building while runtime-only dependencies are still installing |
| `config-first` | Prioritise dependencies needed to run `Makefile.PL`/`Build.PL` |
| `discover-first` | Prioritise configure steps over builds |
| `xs-first` | Prioritise C/XS builds over pure-Perl builds |
| `chain-first` | Order steps within a priority level by estimated dependent chain length |
| `static-early` | Start build/runtime dependencies at unpack when `dynamic_config: 0` |
| `lookahead` | Fetch and unpack `META` `requires` on 8 I/O threads while builds run |
| `cc-probe` | Cache the C compiler probe per perl and compiler |
| `mm-shell` | Have MakeMaker create directories with `mkdir -p` instead of Perl (Unix only, as are `mm-dirs` and `mm-noop`) |
| `mm-dirs` | Make the `blib` directories and their `.exists` files before `make`, when the Makefile's rules for them are exactly MakeMaker's |
| `mm-noop` | Pass `NOOP=` to `make`, when the Makefile only uses `$(NOOP)` as a recipe line of its own |
| `quiet-cc` | Suppress repeated clang warnings from Perl headers |
| `par-unpack` | Write tar entries in parallel |
| `par-rollout` | Copy multiple builds into the target directory in parallel |
| `distroprefs` | Apply CPAN.pm distroprefs from `vendor/prefs` and `BEAD_DISTROPREFS` |
| `plenv-shim` | Bypass a `plenv` shim on `PATH` in `bead exec` and `bead run` |

## Project workflow

### Projects and multiple cpanfiles

Main CLI project commands search upward from the working directory for `cpanfile`, stopping at a `.git` directory or file (`$HOME/cpanfile` counts only when invoked in `$HOME`). Mutating commands run from the project root; `exec` and `run` keep the working directory. Outside a project they say so and point to `bead init` and `bead cpanm`.

- **Nested projects**: `bead init` below a project's root refuses without `--force`, because the nested cpanfile would shadow the root's. `bead perl pin` writes the root's `.perl-version`.
- **`--cpanfile FILE`** (or `PERL_CARMEL_CPANFILE`) selects another cpanfile on every project command. A relative path is from the invocation directory, and the file's directory is the project root. Its snapshot is `FILE.snapshot` (+ `.sha256`), and its state lives in `.bead/projects/<id>/` (the root `cpanfile` uses `.bead/`), where `<id>` is its path from the root with `%` and `/` escaped. `exec` reads only its own file's `env.json` and never falls back to another's.
- **Shared per root**: All cpanfiles of one root share `.bead/lock`, `vendor/cache` and the one `local/`. All these paths come from `project_state::project()`.
- **Scripts**: `bead run --cpanfile FILE --with X` adds X to FILE's project. `--cpanfile` on the command line with `--script` is an error.
- **`bead add` outside a project** initializes one in an empty directory or a Git root (not `$HOME`, not with `PERL_CARMEL_CPANFILE` set), and removes what it created on failure or a signal.
- **Vendor cache location (`App::vendor_cache`)**: beside the cpanfile for the main CLI, from any subdirectory; beside the install path for Carton, so it follows `PERL_CARTON_PATH`; the working directory's for Carmel.

### `cpanfile` and editing

`cpanfile.rs` evaluates `cpanfile` in `perl` using an embedded pure-Perl shim implementing `Module::CPANfile`'s DSL (including `dist`, `mirror`, `url`, `git`, `ref`, `configure_args`, `env`, `osname`, `feature`), writing JSON to a saved stdout while redirecting user output to stderr. `tests/cpanfile-diff` checks the shim against `Module::CPANfile`.

- **Exact semantics**: The code is evaluated as `Module::CPANfile` does it: errors name the cpanfile and its line, a module declared twice keeps the last declaration, and the evaluation failed when `$@` is set, whatever it returned.
- **One evaluation**: Each `cpanfile` is cached per `(real path, mtime, size, perl dev/ino)`. Perl selection and the install read the same evaluation; `add` and `remove` drop it when they rewrite the file. `exec` and `run` don't evaluate it while `env.json` is current.
- **Streams**: A cpanfile that isn't a regular file (process substitution) is copied once to temp for `bead cpm install` and `bead cpanm --installdeps`, and its relative sources resolve from the working directory. Project commands reject one, because the snapshot sits beside the `cpanfile`.
- **Relative sources**: Relative `file:` URLs and `mirror`s resolve against the `cpanfile`'s real directory (`CpanFile::absolute_mirrors`), so a symlinked cpanfile finds files next to its target. `--mirror` on a command line stays relative to the working directory.

`bead add`, `bead remove`, and `bead audit --fix` locate declarations via the shim's `--lines` mode (`cpanfile::declaration_lines`): perl says which line declares what, not a Rust reading of Perl.

- **What is edited**: Only a plain literal single-line statement (a keyword, a quoted module, an optional version, `key => 'value'` options, `;`, an optional comment). Anything else is refused with `cpanfile:LINE` and left to be changed by hand.
- **`add`** rewrites the declaration in effect for the chosen phase, outside any feature, keeping its keyword and comment. A new one goes after the last plain top-level line of its phase, or into the top-level `on 'P' => sub {` block, else a new block is appended. `--test`, `--develop`, `--build`, `--configure` or `--phase P` choose the phase.
- **`remove`** deletes every line declaring the module's `requires`, `recommends` and `suggests`, in every phase, feature and evaluated OS branch.
- **Checked before writing**: Options, versions and sources are all validated first; a module given twice or a range `CPAN::Meta::Requirements` can't read is an error. `bead add` validates module names against the indexes (`Picker::has_release`); an index that can't be read isn't a miss. `cpanfile_edit::verify` evaluates the old and new text and requires that the requirements changed exactly as asked and nothing else did (other modules, options, features, mirrors).
- **Restored on failure**: If the install after the edit fails, or a signal ends bead, the cpanfile is restored. The signal handler writes the old bytes back with plain system calls.
- **Local sources** given to `add` are read from the invocation directory and written relative to the cpanfile. `bead add` writes `file:` URLs encoded.

### Targets (`target.rs`)

The main CLI's commands that take a target (`bead lib install`, `bead lib look`, `bead add`) read each argument on its own, by its spelling, into `target::Target`: a module (`Foo`, `Foo@1.2`, `'Foo>=1,<2'`), a source (`target::Source`), or `Foo@SOURCE`. A source is a path written as one (`.`, `..`, `./`, `../`, `/`, `~/`, and `.\`, `..\`, `\`, `~\`, `C:\` on Windows; a directory or an archive by what's there; `~` is `platform::home`, an error when no home is known), `dist:AUTHOR/FILE`, `git+URL[#REF]`, or a bare http(s) URL that isn't a repository's: one whose path ends in `.git`, or has `.git@REF`, is an error naming `git+URL.git#REF`, since it would download a web page. `git+URL.git@REF` is an error too, naming `#REF`. `Foo@` splits at the first `@`: a digit (or `v` and a digit) after it is a version, anything else a source. Nothing else is guessed, and the filesystem is read only to check a source or word an error, never to decide what an argument is (cpanm's `resolve_name` takes any argument naming an existing file as a local archive, before trying it as a PAUSE path or a module): `lib` is the pragma with a `lib/` here, and `AUTHOR/X.tar.gz` is the same error (suggesting `./` and `dist:`) whether or not that file exists. `=` binds nothing (`Foo=X` is an error naming `Foo@X` or `'Foo==X'`), and another tool's spelling (`file:`, `url+`, `git://`, `.git@ref`) is an error naming bead's. A module may also be written as perl names its file, `Foo/Bar.pm` (`Foo::Bar`; `target::module_file`): a relative argument, not path-shaped, whose parts before `.pm` are all package-name parts, with an `@` version or source after it. The disk isn't read for it. cpanm (`run`, before `resolve_name`) turns every argument ending in `.pm` (any case) into a module, so `lib/Foo/Bar.pm` becomes `lib::Foo::Bar`. bead makes `lib/Foo/Bar.pm` and path-shaped `….pm` an error naming `Foo::Bar`. `bead add` requires the module name; `bead lib` takes a source alone too. `DIST` is the one place `dist:`'s spelling is set.

The front ends keep their own spellings (cpanm's paths and archives that exist, `URL.git@REF`, PAUSE paths, `Foo~RANGE`, cpm's `Foo@dev`), read by `target::legacy` into the same types at the alias boundary. The engine's `Target` carries the `Source`, and `Picker::target` takes it as it is: no string is classified downstream. A named source (`Foo@SOURCE`, or a cpanfile `url`/`dist`/`git` pin in a main-CLI project) that doesn't seem to have its module is a warning, "warning: SOURCE doesn't seem to provide Foo (it provides ...)", and the install, add or look carries on (`Engine::named_check`). It has the module when META's `provides` (else the packages found) lists it, or its `.pm` is in `lib/` or the top directory whatever the indexing metadata says (a partial `provides`, a `no_index` package). A built dist is checked by its artifact's provides and `blib/` files. A dist that may make the module in its build (a `.pm.PL`, or no `lib/`) is checked after the build, against its `blib/`. Each name for the same source is checked against what that build has, whichever task builds it (`named_wait`): every task that unpacks a source, or uses its prebuilt, in a run with a named source records what it has, named or not, and one checked after its build that doesn't get one is checked by what it had before (`named_unbuilt`). A URL is CPAN-shaped (a release by PAUSE path) only when what follows `authors/id/` is a valid PAUSE path; otherwise it's a plain archive URL, on the command line and in a cpanfile's `url =>`. `ftp://` is refused when it's read: the downloader speaks only http(s).

### `cpanfile.snapshot` and integrity

`snapshot.rs` reads and writes Carton/Carmel format (`# carton snapshot format: version 1.0`) with sorted distributions, provides, and requirements, and no unknown keys: Carton's parser throws on an unknown per-dist key. A snapshot pin is its PAUSE pathname, author included: a snapshot's dist is reused only from a build of that pathname.

- **Git pins**: Recorded in `pathname`, the one place Carton takes any text, as `git+URL?ref=REF#COMMIT` (or `git+URL#COMMIT` for the default branch), with credentials masked. Carton and Carmel read such a snapshot and write it back unchanged; neither can install a git dist from it.
- **Finding the commit (`App::resolve_git_pins`)**: The snapshot's commit is used when it was recorded for the cpanfile's URL and ref. Otherwise `git ls-remote` answers without cloning: a peeled tag before a branch, HEAD with no ref. A ref that is a full commit ID is taken as it is. A ref `ls-remote` can't name, or an unreachable repository, is left to the clone, which reports the commit it checked out.
- **Building**: The engine fetches the single commit (`git fetch --depth 1 origin COMMIT`, falling back to a full clone). The build is keyed by the commit, so refs that name the same commit share a build.
- **Updating**: `bead update` refreshes every git source's commit; `bead update Module` only that module's or its dist's. A changed commit is a change in the summary and in `bead diff` even at the same version; `bead carmel diff` compares versions only.
- **`--frozen`** takes the snapshot's commit. One recorded for another URL or ref than the cpanfile's is an error. An entry with no commit builds what the ref names now, with a warning, and the next ordinary install records it.
- **Front ends**: Direct git targets in `bead cpanm` and `bead cpm` have no snapshot; they clone and check out the ref.
- **Integrity (`cpanfile.snapshot.sha256`)**: Sorted `<sha256>  <pathname>` lines written beside the snapshot by default (`BEAD_NO_INTEGRITY=1` disables it). Each build records its archive's hash in `install.json`. The ordinary fetch path checks a download against the lock before unpacking; the lookahead can unpack earlier, and the task that uses the archive checks its hash before configuring or building it. An artifact built from other bytes than the lock fails the install before any state is published. An artifact without a recorded hash gets it from its own mirrors' cached archive. Under `--frozen`, a build from another pathname than the snapshot's is refused when the lock has a hash for the snapshot's archive. Non-PAUSE and git dists have no `.sha256` entry (git uses its commit ID).

### Distroprefs

`distroprefs.rs` reads CPAN.pm's build recipes: every `*.yml` under the project's `vendor/prefs`, then under the directories in `BEAD_DISTROPREFS` / `bead.toml` `install.distroprefs`, sorted by path. Per-user recipes such as `~/.cpan/prefs` are read only when named there, so a project builds the same on every machine. Only the project's own engine reads `vendor/prefs`: never `bead lib`, `cpanm`, `cpm`, scripts, or tools.

- **Matching**: The first document whose `match` fits applies: the release's PAUSE path, its main module, this perl's path and `%Config`, `%ENV`, and the `not_` forms. It's looked up from the PAUSE path, before the release is fetched.
- **Actions**: `pl.args`, `pl`/`make`/`test`/`install` `env` and `args`, an echo-only `test.commandline` to skip tests, `disabled`, `depends` (added to configure prereqs and `MYMETA.json`), and local `patches` applied with `patch -N -t` (`--fuzz=3` with GNU patch), stdin from `/dev/null`, under a 60s timeout. The cpanfile's `configure_args` and `env` win over a recipe's. Anything else (`expect`, other `commandline`s, `cpanconfig`, `goto`, `features`) is reported once per document and ignored.
- **Build identity**: `distroprefs::build_key` hashes the cpanfile's build options with the recipe's fingerprint: what bead does with it and each patch's contents. The resolver computes the same key for each candidate artifact, so a plain build isn't used where a recipe applies, and an edited recipe or patch builds again. Only a recipe that changes the build turns static install off and adds a key; one with only ignored actions leaves the build plain.
- **Not in the snapshot**: Recipes are the user's. A teammate without them builds the plain release.
- **Unparseable YAML** fails the snapshot-writing commands of the main CLI and `bead carmel` before anything resolves (`Prefs::check`), and warns elsewhere, as CPAN.pm does.

### Security advisories, `--outdated --dev`, and `test-deps`

- **Advisories (`audit.rs`)**: Fetches the CPAN Security Group release file and live feed concurrently (conditional GET with `.validators`) into `$BEAD_CACHE_DIR/audit/`. Live feed entries override release file entries (inheriting `fixed_versions` when affected ranges match). `bead audit`, `update`, and `list --outdated` refresh both; `bead diff` and `audit --offline` read the cache only.
- **When it runs**: Installs don't audit. `BEAD_NO_AUDIT=1` disables the checks `update`, `list --outdated` and `diff` make; an explicit `bead audit` still runs. `bead audit` exits 1 on an open advisory, and so does `audit --fix` while one stays open.
- **`audit --fix`** stays within the cpanfile's ranges and the cooldown. `--force` widens the declaration when the cpanfile alone keeps the fix out. Acknowledged advisories get no fix.
- **Acknowledged advisories**: `bead.toml` `[[audit.ignore]]` entries (`id`, `reason`, optional UTC date `until`) are filtered centrally in `App::advisory_data` / `Data::affecting`, so every command agrees. An entry without an id or a reason, with an unknown key, with an `until` that isn't a calendar date, or with an id given twice is an error. An acknowledgement expires at the start of `until` (`today >= until`): a day early, not a day late. Unused IDs warn unless a feed was unreadable. `bead audit` says how many it left out, and `--json` lists them under `acknowledged`. There is no flag or variable for this: it's committed and reviewed.
- **`bead list --outdated --dev`**: Queries MetaCPAN (`cooldown::dev_releases`, 50 dists per batch) for developer releases newer than both the pinned and latest stable versions. Informational only (does not set exit 1). The cooldown doesn't hide one, but one within the cooldown says so with the `--cooldown-exempt` hint. When release data is refused or MetaCPAN doesn't answer, `--dev` says it can't check and the rest of the output stays.
- **`bead test-deps`**: Runs the dependencies' own suites against the project's versions, in parallel (`-j`), with `PERL5OPT=-MBead::Isolate`; the shell's `PERL5OPT` isn't passed on. It builds missing test requirements and records them in `cpanfile.snapshot`. `bead install` keeps those entries while the suites still need them and the versions still fit; a full `bead update` drops them. The extra modules are on `@INC` only for the tests. Each suite runs in a disposable copy of its artifact and has its own log, and the command fails if any suite fails.

### `exec`, `run`, `@INC` isolation, and scripts

- **Environment (`project/exec.rs`)**: `install` writes `.bead/env.json` (`project_state::ENV_VERSION = 2`) with artifact `inc`/`path` dirs, `perl.requires`, `features` and `features_from`, `pure_perl`, and `Perl::hidden_inc`. `bead exec` sets `PERL5LIB` and `PATH` from it. The shell's `PERL5LIB` is dropped unless `BEAD_KEEP_PERL5LIB=1`; the shell's `PERL5OPT` stays, ahead of bead's, because it holds per-run switches such as `-d` or `-MDevel::Cover`.
- **Isolation**: `PERL5OPT` gets `-I<runtime> -MBead::Isolate` (the runtime goes first on `PERL5LIB` instead when its path has whitespace). `Bead::Isolate` takes the site dirs and vendor dirs off `@INC`. A vendor dir stays when it holds a core module that no other kept dir has; its other modules are then visible too. When the command is a perl, bead also puts `-MBead::Isolate` first on its command line, so `perl -MFoo` can't load Foo from `site_perl`. Under taint (`-T`/`-t`), perl ignores `PERL5OPT` and `PERL5LIB`, so bead passes `-I` flags directly. Paths containing `:` are refused before building (`engine::lib_paths_fit`) or running.
- **Limits of isolation**: A perl the program starts itself (`$^X -MFoo`) gets only `PERL5OPT`, so its own `-M` runs before `Bead::Isolate` (its `require`s are isolated). `-d:Foo` loads `Devel::Foo` before any `-M`. A `#! -T` script the kernel starts directly (`bead exec ./script`) gets none of bead's switches; `bead run script` handles it.
- **`bead run` vs `bead exec`**: `bead exec` never installs or accesses the network; it warns if `env.json` is stale. `bead run` checks `env.json` (cpanfile/snapshot hashes, perl version/archname, artifact presence, `ENV_VERSION`, inherited features/pure-perl) and auto-installs on mismatch before running, with the snapshot's versions and the last feature selection. `bead run --frozen` is `install --frozen`.
- **Dispatch**: `bead run` sends a script (`.pl`, `.t`, or a perl `#!`) and perl switches (`-e`, `-MFoo`) to the project's perl. Anything else runs as with `exec`.
- **Features**: `env.json` records `features_from`: `explicit` (`--feature`, `--all-features`, `--no-features`), `BEAD_FEATURES`, `bead.toml` or `default`. `add`, `update` and `run` keep an explicit selection and recompute an inherited one; a plain `bead install` chooses again. An `env.json` without the field counts a non-empty selection as explicit.
- **plenv shim bypass**: Without a pin, when `perl` on `PATH` is a `plenv` shim, `bead exec` and `bead run` (`Runner::plenv_bin`, `perl::plenv_choice`) resolve the version as `plenv` does (`PLENV_VERSION`, then version files from `PLENV_DIR` and `$PWD` upward, then the global version), place its `bin` dir immediately ahead of the shims on `PATH`, and export `PLENV_VERSION`. Entries ahead of the shims keep their place, and the choice holds when the command changes directory. bead runs no plenv hooks. It falls back to the shim for `system`, missing versions, `exec`/`which` hooks, an ambiguous `PLENV_DIR`, or `BEAD_DISABLE=plenv-shim`. `bead carmel exec` and `bead carton exec` still run the shim.
- **Inline scripts (`script.rs`)**: A script with a `=begin cpanfile` ... `=end cpanfile` POD block (or `--script`, for `#!/usr/bin/env -S bead run --script`) gets its own environment in `$BEAD_HOME/scripts/<hash>/`, in a project or not. The hash covers its cpanfile text and the perl (`BEAD_PERL` as set, else the `PATH` perl's path, version and archname). The block's relative sources resolve beside the script, so the same block in two directories is two environments. The environment keeps its snapshot until `--refresh`. Outside a project, or with `--script`, a script without a block gets core modules only.
- **`--with` in a project**: Without a block or `--script`, `bead run --with SPEC` makes one environment of the project's modules and the extras. It uses the project's perl, `bead.toml`, distroprefs, feature selection and pure-Perl mode, and starts from a copy of the project's snapshot with every versioned package constrained to `== version` (`Ctx::locked`). The hash also covers the project's snapshot.
  - **Held dists**: The pins hold each project dist to its release (`Locked::held`: package to dist name, dist name to release). A package the project holds is its dist's to provide: another dist's copy doesn't count when the resolver checks a release against what's wanted (`Resolver::accepts`). So Types-Serialiser, which declares `JSON::PP::Boolean 1.01` in `Types/Serialiser.pm`, isn't ruled out by JSON-PP-4.19's `JSON::PP::Boolean == 4.19`, and the reverse. That exemption is for a release's other packages only: for a held package itself, only a project dist is the pick, in every source (`Source::Picked` too), so a freshly built extra that declares it doesn't take it over. The resolver also takes no other release of a held dist (`Resolver::usable`). A package two project dists provide isn't pinned.
  - **Layer check**: `script::check_layer` then verifies that every project dist is there at the same release, that no extra's build has a `.pm` file a project build has (`Artifact::module_files`, the builds found from the two `env.json` `inc` lists; a shared package name in separate files is fine). A dist on neither `inc` (only built with, or of a feature left out) hides nothing and is skipped; only a build on `inc` whose file list can't be read falls back to the package name. Known limits, as before: only packages both declare lead to comparing files, so a `.pm` an extra ships without declaring its package isn't caught; XS objects (`auto/`), executables and case-insensitive file systems aren't compared. The check also verifies that the perl version and archname match, and that every build on the project's `@INC` is on the environment's.
  - **Messages**: A conflict that includes a snapshot pin ends with the hint to `bead add` (`Held::hint`, from the resolver's conflicts and the missing-module explanation); other failures don't. `--with perl>=V` is checked against the perl bead names to the install, as the extra's requirement, before installing (`check_with_perl`).
  - Nothing is written into the project, and there is no override: `bead add` puts a module in the project.
- **`--with` targets**: `--with` reads its argument with `target::parse_add_as` (with `module_file`), as `bead add` does: a module, a version or range, `Foo/Bar.pm`, or `Foo@SOURCE` (`./dir`, an archive, `dist:`, `git+URL#REF`, an http(s) URL). A source goes on the generated cpanfile line as `url`, `dist` or `git`/`ref`. A local path is made absolute against the caller's directory (parent canonicalized) and written as a `file://` URL, since the environment's cpanfile is elsewhere. The script block's compact specs stay modules only (`spec_line`).

### `bead lib` and `bead tool`

- **`bead lib` (`libs.rs`, `lib_install.rs`)**: Manages modules outside projects in the site library, `-l DIR`, or `-L DIR` using `Perl::find_unpinned` (`--perl`, `BEAD_PERL` or `PATH`'s; no `.perl-version`, no `cpanfile`). `-l` and the site library count what's on the perl's `@INC` as installed; `-L` counts only the directory and core. It strips `PERL5LIB`, `PERL_MM_OPT`, `PERL_MB_OPT`, and `PERL_LOCAL_LIB_ROOT` before running, refuses unwritable site libs (no `~/perl5` fallback), refuses rolled-out `.bead-rollout`/`.carmel` dirs, and refuses running under `sudo` with another user's `~/.bead`. An upgrade removes the install record it replaced. `uninstall` never touches dependencies. Tests use `BEAD_TEST_SITE_DIR` to avoid touching real site libraries.
- **`bead tool` (`tool.rs`)**: Installs a distribution's own executables (`Artifact::executables`, not its dependencies') into a bin dir (`$BEAD_TOOL_BIN_DIR` > `$BEAD_HOME/bin` when `BEAD_HOME` is set > `$XDG_BIN_HOME` > `~/.local/bin`) as `# bead-tool: <Dist>` POSIX sh launchers pointing to a hidden project in `$BEAD_HOME/tools/<Dist>/` (with `tool.json` and `.perl-version`). A dist without executables is refused.
  - **Perl**: A tool keeps the perl it was installed with (`Perl::find_unpinned`, never a project's pin). Upgrades stay on it unless `--perl` rebinds them. `tool list` flags a missing perl or launcher.
  - **Launchers** run a perl script with the recorded perl and `-MBead::Setup`, keeping a shebang's taint switch, and exec a non-perl script with the tool's perl first on `PATH`. They strip `PERL5LIB`, `BEAD_HIDE_INC`, and `Bead::Isolate` from `PERL5OPT` so tools work inside `bead exec`. bead never replaces or removes a file without its marker for that dist unless `--force`.
  - **Staging**: Install and upgrade build in `tools/.new-<pid>` and swap directories before writing launchers, so a failed build leaves the old tool working.
  - **Upgrades**: One bead process builds one environment, so `bead tool upgrade` with several tools runs a child `bead` per tool.

## Perls

`perl::MIN_PERL` is `5.012`. `Perl::check_minimum` refuses an older perl wherever a target perl is chosen; `bead perl list` still shows one, marked too old. Before 5.12, `@INC` placed core ahead of `site_perl`, so upgraded dual-life modules overwrote core and could not be isolated by `Bead::Isolate`.

Support policy: 5.24 and newer is supported and run in CI (`perl::SUPPORTED_PERL`). 5.12 to 5.22 is expected to work, without CI; installing one warns. The supported minimum follows the toolchain's ten-year rule and is raised deliberately, at most once a year.

- **`bead perl install [VERSION]`**: Downloads prebuilt `relocatable-perl` archives (Linux and macOS, amd64 and arm64) into `$BEAD_HOME/perls/<release>`. It verifies GitHub's published SHA-256 digest. A release without one is trusted on first use, recorded in `perls/known-sha256.json`; `--no-verify` accepts a changed first-use digest, but a mismatch with a published digest always fails. The GitHub release list is cached for 1 hour in `$BEAD_CACHE_DIR/perls-releases.json` (a stale cache is used if GitHub is unreachable). A matching perl bead already manages is returned without fetching the list, unless `--reinstall` or `latest` is given.
- **Versions**: `relocatable-perl` tags have four parts (`5.44.0.1`). A request is a prefix at component boundaries, so `5.44` takes the newest build of the newest 5.44. Managed perls win ties. A release candidate is picked only by its full name. A managed perl's pin is written as its three-part version.
- **`bead perl list` / `find`**: Discovers managed perls, `plenv` (`~/.plenv/versions`), `perlbrew` (`~/perl5/perlbrew/perls`), and `PATH` perl (`Perl::detect_cached`). `perls::list_note` flags perls below `MIN_PERL` and release candidates. `find` never downloads.
- **Pins**: Selected by `--perl` > `BEAD_PERL` > nearest `.perl-version`. A pin is `system`, a version, an installed perl's name, or a path to a perl; anything else is refused. `exec`, `run`, and `carton exec` check pins via `perls::check_pin`: they never download a missing pinned perl and never fall back to the `PATH` perl (`run` checks before its automatic install). `bead install`, `carmel`, and `carton` download missing pinned versions unless `BEAD_NO_PERL_DOWNLOAD` is set, which also skips the release-list request; `bead perl install` still works. `bead cpanm` ignores pins.
- **`requires 'perl'`**: Project perl selection (`Perl::find`) checks that the chosen perl satisfies `cpanfile`'s `requires 'perl'`, for every command line but `bead cpanm`. A full version that isn't installed is checked by its number before it's downloaded. The main CLI's `exec` and `run` check against `env.json`'s recorded requirement (`perls::check_pin_requirement`) without evaluating the cpanfile. `bead lib`, `bead tool` and `bead cpm install -g` use `Perl::find_unpinned` and ignore project requirements. Without a pin, an unsatisfied `requires 'perl'` selects the highest compatible installed perl or downloads the newest compatible stable release (skipping RCs and odd-minor dev perls).
- **Decimal versions**: `requires 'perl'` compares as `CPAN::Meta` does, as decimal numbers. `5.36` means `5.360`, so `>= 5.36, < 5.38` matches no 5.36.x. Write `5.036` or `v5.36.0`. Errors carry that hint.

## Settings and precedence

`bead.toml` (`bead_toml.rs`) provides committed project defaults for the main CLI's project commands only. It is read from the selected cpanfile's directory alone: no parent directory's is merged, and a `bead.toml` alone doesn't make a project. Front ends, `bead lib`, `bead tool`, and inline scripts ignore it; the environment `bead run --with` adds to a project takes the project's. It is TOML, not YAML: YAML's implicit typing turns `5.40` into a number and `no` into false.

**Precedence (`bead_toml::pick`):** command line > environment (`BEAD_*`) > `bead.toml` > default. Higher-layer lists replace lower-layer lists (an empty value clears); package indexes are the sole exception and merge across layers. Boolean env vars (`bead_toml::env_bool`): unset/empty = unset, `0` = off, anything else = on.

### `bead.toml` keys and environment variables

| `bead.toml` key | Environment variable | Default | Notes |
|---|---|---|---|
| `[install]` `cooldown` | `BEAD_COOLDOWN` | unset | Duration (`7d`, `24h`, etc.); `0` disables |
| `[install]` `cooldown-exempt` | `BEAD_COOLDOWN_EXEMPT` | empty | Comma-separated module/dist names |
| `[install]` `features` | `BEAD_FEATURES` | empty | Main CLI projects only |
| `[install]` `test` | `BEAD_TEST` | `false` | Main CLI projects only; `--test`/`--no-test` |
| `[install]` `distroprefs` | `BEAD_DISTROPREFS` | empty | Paths in `bead.toml` resolve relative to the file |
| `[install]` `disable` | `BEAD_DISABLE` | empty | `all` or comma-separated shortcut names |
| `[install]` `show-logs` | `BEAD_SHOW_LOGS` | auto | Append build log tails on failure. Auto: when stderr isn't a terminal or the live status line was used. `bead cpanm` shows them only with `BEAD_SHOW_LOGS=1`; in cpm mode there are none |
| `[install]` `configure-timeout` | `BEAD_CONFIGURE_TIMEOUT` | `300` (main CLI) / `60` (front ends) | Idle seconds (`MAIN_CLI_CONFIGURE_TIMEOUT` vs `Timeouts::default`) |
| `[install]` `build-timeout` | `BEAD_BUILD_TIMEOUT` | `3600` | Idle seconds |
| `[install]` `test-timeout` | `BEAD_TEST_TIMEOUT` | `1800` | Idle seconds |
| `[install]` `retries` | `BEAD_RETRIES` | `2` | Backoff: 1s, 3s, 9s, 27s, 30s |
| `[install]` `index-max-age` | `BEAD_INDEX_MAX_AGE` | `0` | Seconds/duration before re-checking `02packages` |
| `[install]` `pure-perl` | `BEAD_PURE_PERL` | `false` | Also honors shell `PUREPERL_ONLY=1` below `BEAD_PURE_PERL` |
| `[[index]]` / `[sources]` | `BEAD_INDEX` / `BEAD_DEFAULT_INDEX` | public CPAN | Merged across layers (`indexes::merge`) |
| `[perl]` `download` | `BEAD_NO_PERL_DOWNLOAD` | `true` | Inverted env var |
| `[exec]` `keep-perl5lib` | `BEAD_KEEP_PERL5LIB` | `false` | Append shell `PERL5LIB` instead of dropping it |
| `[[audit.ignore]]` | (none — `bead.toml` only) | empty | `{ id, reason, until? }` |

Unknown keys fail with `path:line`. Keys that weaken security (`no-integrity`, `no-audit`, `audit.disable`, `force`) or execute commands (hooks) are explicitly refused. Per-machine and diagnostic variables (`BEAD_HOME`, `BEAD_CACHE_DIR`, `BEAD_TOOL_BIN_DIR`, `BEAD_PERL`, `BEAD_NO_AUDIT`, `BEAD_NO_INTEGRITY`, `BEAD_TRACE`, `BEAD_EVENTS`, proxies, `SSL_CERT_FILE`, `SSL_CERT_DIR`) stay out of `bead.toml`.

`Ctx` (`context.rs`) holds resolved project settings per install. Six settings needed below the project layer—`disable`, `perl_download`, `cooldown`, `timeouts`, `retries`, and `index_max_age`—are bundled in `Settings` (`settings.rs`) and handed down through `Options::settings` (non-project callers use `Settings::env()`). `Settings::check` validates the cooldown, retries, index age and timeouts: the environment's at startup, `bead.toml`'s once it's read. Nothing of a project's `bead.toml` is process-wide. Distroprefs dirs pass via `Options::prefs_dirs`.

**Limits**: Step timeouts measure idle time without output, so a step that keeps making progress on a busy machine isn't stopped; `0` turns a timeout off. Total runtime is capped at `max(3 * timeout, 3600s)` (`runner::total_for`), sending `SIGTERM` then `SIGKILL` to the process group. A front end's timeout flag wins over the settings. The main CLI's configure default is longer because a `Makefile.PL` may compile a library without printing anything. A fetch is retried after a transport error, a body cut short, a 429 or a 5xx (`http::Fail::Retry`). `build.log` retains the first 1 MiB and last 4 MiB of each command's output.

**Diagnostics**:
- `BEAD_TRACE=1`: prints per-dist scheduling events (with the estimated time of the chain waiting on a queued step), the most workers busy at once, and resolved setting sources to stderr.
- `BEAD_EVENTS=json` (or `json:FILE`): emits one JSON object per event to stdout (or appends to `FILE` while keeping terminal output).
- The other internal variables (test hooks) are in `reference.rs`'s `SETTINGS`, marked `Kind::Internal`.

## Events, renderers, logging, and help

The engine doesn't print. It emits typed `event::Event` values through `log::Job` (`Resolved { module, dist, pathname, uri }`, `Working`, `Started(Step)`, `Ended`, `Failed`, `UsingArtifact`, `WaitingForBuild`, `Finished`, `Message`, plus typed lookup events `Resolving`, `ResolveFailed`, `Satisfied`). Post-engine lines (`Installed`, `Summary`, `RolledOut`, `Failures`) go through `event::report(verbose, ui, ev)`, outside any job (job 0), and don't enter `build.log`.

- **`build.log` (`log.rs`)**: Always written in `cpanm` text format, whatever the renderer. After the header, `Engine::run_header` logs redacted settings and relevant env vars (`log::env_for_log`, stripping URL credentials and secret-like values). For `bead cpanm` (`Options::cpanm_log`), `Logger::in_blocks` buffers each task's lines (`TaskScope` / `log::set_block`) and flushes them on task completion so dependencies precede dependents and parallel builds do not interleave, matching `cpanm-reporter`'s layout (`Entering Foo-1.0`, `latest-build/Foo-1.0/`). The first line names bead, not cpanm, so the stock `cpanm-reporter` rejects it; `tests/bead/t/cpanm_reporter.t` runs the reporter with that check patched.
- **Renderers (`event.rs`, `event/cpm.rs`)**:
  - `Cpanm`: used by `cpanm`, `carmel`, `carton`, and main CLI `-v` (step lines) and `-vv` (the commands' output too).
  - `Live`: main CLI on a terminal (`event::live_wanted`), redrawing one stderr status line every 80ms; cleared on `Sink::finish`, `event::above_line`, and signals.
  - `Plain`: main CLI when non-interactive or `-q`.
  - `Cpm`: `App::cpm`-compatible stderr output (`DONE build`, `FAIL <phase>`, `-v` timings without the commands' output, `--progress tty` 250ms worker lines).
  - `Json`: `BEAD_EVENTS=json`. `job` ties a dist's events together and `ms` is the time since bead started.
- **Main CLI output**: Progress and summaries go to stderr; stdout is for what a command was asked for. An install that built nothing and changed nothing says `Up to date`. Up to 10 snapshot changes are listed; past that, only the cpanfile's own requirements and `… and N more` (all with `-v`). A change for a feature the install didn't select is marked.
- **Errors**: Main CLI fatal errors start with one `error: ` line (`main::print_error`); a message's other lines keep their text, and further `error:` lines stay. `main::error_style` lower-cases a fixed list of English openings (a module name never is), and shared messages omit the trailing full stop at the source through `Front::full_stop`. Custom argument parsers format usage errors via `main::UsageError` (exit 2). `engine::failure_message` omits `--force` hints on configure/build failures in the main CLI and suggests `-f` only on commands that accept it (`Options::force_flag`).
- **Help and man pages (`help.rs`)**: Clap definitions (with doc-only structs in `help.rs` for custom-parsed commands) are the single source for `-h`, `--help`, `bead help CMD` (opens `man bead-CMD` on a terminal when installed), and `bead generate man DIR` (generating `bead(1)`, `bead-CMD(1)`, `bead-toml(5)`, and `bead-env(7)` from `reference.rs`). A command's `-h` is at most 25 lines, checked by a unit test; options marked `hide_short_help` appear only in the long help and man pages. Unit tests verify `reference.rs` matches every `BEAD_*` var in code, every `bead_toml.rs` key, and the variables the README names.
- **Front-end help**: Each front end has one concise help page (`help::front_end_help`) and no man page. Every help entry point prints it, with the tool's exit status: Carmel's help exits 1, and `carton help UNKNOWN` says "No documentation found".

## Front ends and intentional differences

Parity means installing the same distributions at the same versions into the same paths with the same exit status as upstream `cpanm`, `cpm`, Carton, and Carmel. Each front end has its tool's commands and its tool's way of failing on an unknown one:

- `bead carmel test-deps`: "Can't find command 'test-deps'", exit 255. `bead carmel install --deployment`: Carmel's usage, exit 1. Carmel has no `bundle`, `vendor`, `install --deployment` or `test-deps`.
- `bead carton` with an unknown command or option exits 255. `bead cpm` rejects an unknown option.
- `bead cpanm --no-verbose`: "Unknown option: no-verbose", a warning, and the install goes on, as cpanm does.
- The main CLI's own commands (`add`, `remove`, `test-deps`, `tree MODULE`) aren't in the front ends.

### Additions over upstream

| Front end | Addition | Reason |
|---|---|---|
| All four | `--cooldown TIME`, `--cooldown-exempt LIST` | Shared release-age safety control wherever bead resolves versions |
| `cpanm` | `-j N`, `--jobs N` | Parallel build scheduler |
| `cpanm` | `--perl VERSION` | Accepts an installed managed version in addition to a path (never downloads; `AUTO_INSTALL = false`) |
| `cpm` | `--perl PERL` | Install for another perl (path or version; downloads if missing) |
| `carton` | `--cpanfile FILE` on `update`, `list`, `tree`, `show`, `bundle` | Carton takes it for `install` and `check` only; the rest need to read the same file |
| `carmel` | `install --frozen` | Install strictly from `cpanfile.snapshot` without modifying it |

### Known differences, left as they are

- **All four front ends**:
  - Minimum target perl 5.12 is enforced (`Perl::check_minimum`).
  - `bead.toml`, `BEAD_INDEX`, and `BEAD_DEFAULT_INDEX` are ignored.
  - Logs and progress output differ from upstream (only behaviour and exit codes are part of parity).
  - A file two dists both install gets a warning naming the winner.
- **Module targets (`bead cpanm`, `bead cpm`)**: A bare module-like name is a module even when a file or directory of that name exists; `./Foo` names the path. A name with a `/` is tried as a local path first, then as a PAUSE path. An existing archive file name is taken as the file.
- **`bead cpanm`**:
  - `--self-upgrade` is not supported.
  - `--prompt`, `--lwp`, `--wget`, `--curl`, and `--verify` are accepted no-ops (`--verify` warns; `CHECKSUMS` verification from the same mirror can't catch a tampered mirror, and its signature check had CVE-2020-16154).
  - Options are matched by their full names. A `Getopt::Long` abbreviation (`--verb` for `--verbose`) is an unknown option, and a value on a flag (`--notest=1`) is taken, where cpanm refuses it.
  - `--interactive` doesn't ask "Install the N optional module(s)?" for a dist's optional features. They're skipped, as without `--interactive`.
  - A file path that isn't valid UTF-8, given as a target (`bead cpanm ./caf\xe9.tar.gz`), is reported as not found. Arguments passed through `bead run` and `bead exec` keep their bytes.
  - `-U` also removes bead's `.meta/` install record (and honors `-S`/`--sudo`).
  - `build.log`'s header identifies `bead`, not `cpanm`.
  - Static install is on by default for dists that declare `x_static_install: 1` (`--no-static-install` turns it off).
  - With parallel builds (`-j`), dists install in completion order.
- **`bead cpm`**:
  - Only `cpm install` (plus `version`/`help`) is supported; no `--sudo`, no plugins, and `cpm.yml`'s `distribution_custom` is ignored (use distroprefs).
  - `--home`, `--prebuilt`, `--retry`, `--show-progress`, `--exclude-vendor`, `--report-perl-version`, and `--http-backend` are accepted no-ops.
  - `--target-perl VERSION` checks core and perl requirements without switching perls.
  - Runtime-only circular dependencies succeed where `cpm` refuses them.
  - `install --mirror -- -` (an empty mirror, then `-` for stdin) isn't refused before stdin is read: with empty stdin it exits 0, where cpm fails in `normalize_mirror` with exit 2.
  - Relative `file:` mirrors and URLs in `cpanfile` resolve relative to the `cpanfile`'s real directory rather than the working directory.
  - `install -g` uses `Perl::find_unpinned`, like `bead lib`; `-L` uses the project's pin. As cpm does, `-g` installs into an active `local::lib`'s install base when there is one (`cpm::implicit_install_base`), else the site library, with no `~/perl5` fallback.
- **`bead carton`**:
  - Runs on bead's artifact repository and resolver (`~/.bead/builds/`) rather than invoking `cpanm`. Carton's behaviour was largely an accident of its cpanm-based implementation; bead keeps its command surface and files.
  - `fatpack`, `exec -Ilib` (use `carton exec perl -Ilib`), and `perldoc`-based help are dropped; `run` is an alias for `exec`.
  - `install` always makes `local/`, beside the cpanfile unless `--path` or `PERL_CARTON_PATH` says otherwise, and writes no `.carmel/`. It writes `cpanfile.snapshot.sha256` and copies only the runtime closure (skipping `.packlist` and custom `make install` hooks, and not populating `local/cache`).
  - Roots: everything but the `--without` phases, plus the top-level `on build` requirements, as `cpanm --installdeps` takes them. `--without` names phases and features in one list. The snapshot always pins the whole cpanfile, every feature included, so a `--without` install never truncates it.
  - `--deployment` installs exactly what the snapshot says and never writes it. `--cached` installs from `vendor/cache` only.
  - `--cpanfile` / `PERL_CARTON_CPANFILE` select the cpanfile. These and `--path` / `PERL_CARTON_PATH` are tested for Perl truth, so an empty or `0` value means the default.
  - `PERL_CARTON_MIRROR` takes a URL or a directory. That mirror is asked first, then CPAN's `02packages` and BackPAN, with no database lookups. Outside `--deployment` the search cascades: a mirror's release that doesn't fit lets CPAN's be asked.
  - `update` stays within `cpanfile` ranges.
  - `install` and `update` report what changed in the snapshot (added, upgraded, downgraded, removed) instead of cpanm's install log.
  - `list`, `tree`, `show` and `check` read the snapshot, so they work on a fresh checkout with no builds.
  - `exec` sets `PERL5LIB` to the lib's `lib/perl5` alone and puts its `bin` first on `PATH`. It exits 255 on errors.
  - Skips releases that require a newer perl than the running perl (turning failing builds into working ones).
  - Shares no `local/` with the main CLI: after `bead carton install`, which puts the develop requirements into `local/`, a plain `bead install` takes them out again.
- **`bead carmel`**:
  - Nothing of Carmel's command set is omitted.
  - Builds live in `~/.bead/builds/` instead of `~/.carmel/`.
  - `install` writes `cpanfile.snapshot.sha256` and skips releases requiring a newer perl than the running perl.
  - `install` and `update` roll an existing `local/` out again. `rollout` builds nothing and fails on a missing artifact; it copies the runtime, test and develop requirements and their runtime closure.
  - `exec` keeps `.carmel/MySetup.pm`, `Carmel::Setup` with its module map, and `Carmel::Preload`. It appends the shell's `PERL5LIB`, and warns when the cpanfile is newer than `MySetup.pm`. Neither `exec` nor `run` installs first.
  - `carmel run` runs the command as a child, without replacing bead. It parses Carmel options only up to the command or `--` (upstream parsed `--help`/`--version`/`-v` anywhere on the line).
  - A relative `file:` mirror in the cpanfile resolves against the cpanfile's real directory.

## Testing

- **Unit tests (`cargo test`)**: Version parsing/comparison, requirement merging, `cpanfile` editing, snapshot round-trips, `02packages` and `META`/`MYMETA` parsing, `distroprefs`, `audit`, `reference.rs` completeness, and short-help line limits.
- **Integration suites (`tests/bin/prove`)**: Five suites—ported `tests/cpanm`, `tests/carmel`, `tests/carton`, `tests/cpm`, and bead's own `tests/bead`—using hermetic local `file://` mini-CPAN fixtures and `Bead::Test::Web` stand-ins. `BEAD_TEST_IMPL=orig` runs the ported suites against the original Perl tools.
- **Differential tests**: `tests/diff/run` compares bead against `cpanm` on real CPAN targets; targeted differential scripts check `tests/version-diff`, `tests/meta-diff`, `tests/distname-diff`, `tests/static-version-diff`, `tests/static-build-diff`, `tests/provides-diff`, `tests/cpanfile-diff`, and `tests/audit-diff`.
- **Benchmarks**: `bench/run` measures bead's own scenarios.
- **Safety**: Tests unset caller `PERL*`/`BEAD*`/proxy variables, install only into temp directories or a marked scratch perl (`tests/.scratch-perl`), and use `BEAD_TEST_SITE_DIR` so the host perl's libraries are never modified.
