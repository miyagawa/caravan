# Caravan — design

Caravan is a Rust port of `cpanm`, Carton, Carmel, and `cpm` in one statically linked binary ("uv for Perl"). It installs CPAN distributions, manages a project's `cpanfile` and `cpanfile.snapshot`, and runs code against pinned dependencies.

This document describes the current design. [RESOLVER.md](RESOLVER.md) has the resolver's details.

## Design rules

These are decisions. Each one is in force. Change one deliberately, never as a side effect of other work.

### Scope and compatibility

- **One command line, and aliases.** The main CLI (`caravan <subcommand>`, uv/npm style) has its own ergonomics and defaults and doesn't have to be compatible with any tool. `caravan cpanm`, `caravan cpm`, `caravan carmel` and `caravan carton` (or symlinks with those names) are aliases (`src/alias.rs`): each turns its tool's common commands and options into a main-CLI command line and runs it, and refuses the rest (exit 2) with a message naming the main-CLI form. They make moving over easy; they don't promise the old tools' behaviour or output.
- **Scope.** The main CLI does the jobs of cpanm, Carton, Carmel and cpm. The aliases keep each tool's common commands: cpanm's installs and `--installdeps .`, `cpm install`, `carton install`/`exec`/`list`/`tree`/`show`/`bundle`, `carmel install`/`exec`/`rollout`/`list`/`tree`/`show`/`look`/`diff`/`package` (each alias's `--help` has the table).
- **Logs and output are not part of parity.** Behaviour is. The ported test suites check behaviour.
- **Format compatibility is a hard requirement.** Caravan reads and writes full `Module::CPANfile` syntax and the Carton/Carmel `cpanfile.snapshot` format, byte-for-byte where the order is defined. A project can switch between Caravan, Carmel and Carton in either direction without regenerating a file. Caravan writes no snapshot field the others don't understand.

### Runtime

- **Zero runtime dependencies.** Caravan is one statically linked binary: TLS through `rustls`, no OpenSSL, no `libcurl`, no CPAN modules, no `cpanm`, `local::lib` or `CPAN::Meta` installed. Well-known crates are fine at build time.
- **What perl is for.** Caravan resolves, fetches, unpacks, parses metadata, sets up library paths and schedules builds itself. It runs the target perl to evaluate a `cpanfile`, to probe the perl (`%Config`, `@INC`, core modules, the compiler), for the metadata Rust doesn't read (dynamic `$VERSION`s, a dist's `provides`), for `Makefile.PL` / `Build.PL`, `make` / `./Build` and tests, for `pod2man` and autosplit, and for `ExtUtils::Install` during a rollout. What it runs is core perl or bundled with Caravan.
- **Target perl.** Any `perl` 5.12 or newer: the one on `PATH`, a pin (`.perl-version`, `CARAVAN_PERL`), or `--perl`. Every perl-specific value goes through a `Perl` handle (path, version, archname, `%Config`), never a global.
- **A `cpanfile` is Perl code, and perl evaluates it.** There is no Rust parser for it. One perl start buys exact semantics.
- **Perl libraries reimplemented in Rust are listed.** Each needs a reason and a check against the original. See "Perl reimplemented in Rust".

### Installing

- **Shared artifact repository.** A built distribution is an artifact under `~/.caravan/builds/`, shared by every project on that perl. `caravan exec` and `caravan run` load artifacts directly through `@INC`. Nothing is copied into a project unless asked for (`caravan install --local`, `caravan carmel rollout`, `caravan carton install`).
- **Project installs don't run dependency tests.** `caravan install`, `add`, `remove`, `update`, `prune` and `run` never do, and refuse `--test`/`--no-test` with a pointer to `caravan test-deps`, which runs the suites. `caravan lib install -t` tests outside a project, and `caravan cpanm Foo` keeps cpanm's default and runs them.
- **Static install only on `x_static_install: 1`.** Only a dist whose META.json or META.yml says so is built without its `Makefile.PL` / `Build.PL`. Never infer it from a simple `Makefile.PL` or a copy-only Makefile: those heuristics lost scripts and files when compared with cpanm on real dists. Caravan's speed comes from scheduling and from reusing artifacts.
- **Only the runtime closure is installed.** Configure, build and test dependencies are built and are on `@INC` while their dependents build. They aren't copied into a lib.
- **A new requirement takes the index's latest.** In an install, a requirement the snapshot doesn't pin resolves to the newest acceptable release of the index that applies, not to whichever satisfying build happens to be in the artifact repository. The repository never decides a project's versions.
- **CPAN requirements are merged strictly.** A conflict or an unreadable version in the user's `cpanfile` or in one dist's own META is an error, not something to paper over.

### Commands

- **`install` synchronizes a project.** It takes no module names and no destination. `caravan add` changes a project's requirements. `caravan lib install` installs modules outside a project. One noun per job keeps `install`'s options meaning one thing.
- **One `local/` per project.** A project's copy only ever goes to `local/` beside the cpanfile. That leaves one lib to keep in sync, to mark and to pick for `exec`.
- **One `local/` belongs to one cpanfile.** Another of the project's cpanfiles doesn't replace it unasked.

### Settings and safety

- **`caravan.toml` is for the project commands only** (the aliases' project forms included). `caravan lib`, `caravan tool` and scripts' own environments never read it.
- **A committed file can't weaken a check.** `caravan.toml` refuses keys that turn off integrity or the audit, force installs, or run commands. Those stay environment variables.
- **Credentials are never written.** Not into `caravan.toml`, a snapshot, a log or an event.
- **The minimum perl is raised deliberately.** See "Perls".

## Commands

Main CLI commands (`caravan --help` lists all options):

| Command | Upstream equivalent | Notes |
|---|---|---|
| `init [--perl VER]` | (new) | Create `cpanfile`. With `--perl`, write `.perl-version` if there is none. At a Git root, add the missing `local/` and `.caravan/` lines to `.gitignore` |
| `install` | `carmel install` | Resolve `cpanfile`, build into the artifact repository, write `cpanfile.snapshot`; `--frozen` (alias `--deployment`) uses only the snapshot; `--cached` uses `vendor/cache` only |
| `install --local` | `carmel rollout` / `carton install` | Install and copy runtime modules into `local/` (skipped when unchanged) |
| `install --frozen --local` | `carton install --deployment` | Deploy snapshot versions into `local/` |
| `add SPEC...` / `remove MOD...` | (new) | Edit `cpanfile` (`Foo`, `Foo@1.2`, `'Foo>=1.0,<2'`), then install |
| `update [MOD...]` | `carton update` | Update to newest versions allowed by `cpanfile` ranges |
| `list` / `tree` / `diff` | `carmel list/tree/diff` | Inspect resolved dependencies, outdated releases (`list --outdated [--dev]`), and snapshot diffs |
| `info MOD` | `carmel show` / `carton show` | Describe a module as the project has it: pin, metadata, requirements, what requires it, build directory (`--path` prints that alone) |
| `look MOD` | `carmel look` | Open `$SHELL` in the build directory of the snapshot's pinned build |
| `audit [--fix]` | `cpan-audit` | Check snapshot against CPAN Security Group advisories; `--fix` upgrades affected dists |
| `test-deps` | (new) | Run dependency test suites against the project's resolved set |
| `package` | `carmel package` / `carton bundle` | Bundle archives (including build tools) into `vendor/cache` |
| `exec -- CMD` / `run SCRIPT` | `carmel exec` / `uv run` | Run commands or scripts with `PERL5LIB`/`PATH` set to resolved artifacts (`run` installs first if stale) |
| `lib install/list/uninstall` | `cpanm` / `-l` / `-L` / `-U` | Manage modules in a perl's site library or a `local::lib` outside any project |
| `lib info MOD` | `cpanm --info` | Describe the release an install would pick and what the destination has, without downloading it |
| `lib look MOD` | `cpanm --look` | Unpack a release afresh under `~/.caravan/work/` and open `$SHELL` there |
| `tool install/list/upgrade/uninstall` | `uv tool` / `pipx` | Install a distribution's executables into `~/.local/bin` in an isolated environment |
| `perl list/install/pin/find/uninstall` | `plenv` / `perlbrew` | Manage prebuilt `relocatable-perl` installations and `.perl-version` pins |
| `version` | `cpanm --version` | Print the version, the same as `caravan --version` |

- `caravan install Foo`, `caravan install -L DIR` and `caravan install -g Foo` are errors (exit 2) that point to `caravan add`, `caravan lib install` and `caravan tool install`. `caravan rollout` is an error (exit 2) that points to `caravan install --local`: Carmel's `rollout` builds nothing and dies on a missing artifact, and the main CLI's command does more.
- `caravan tree` walks the resolved graph (`ResolvedGraph::tree_lines`) from each `cpanfile` requirement at the top level. It shows each dist once under the first dist that requires it and marks non-runtime edges `[configure]`, `[build]` or `[test]`.
- `caravan info MODULE` (`project/info.rs`) describes one module from local files: the snapshot's pin and where it came from, the build's `MYMETA` (abstract, license, links, requirements by phase), the graph's edges into it (`required by`) and the pin, `core` or `not pinned` for each requirement. Its `latest` line reads the index copy in the cache and fetches nothing; `--outdated` runs the checks of `caravan list --outdated` for that one dist. `caravan lib info TARGET` (`lib_info.rs`) picks a release as `caravan lib install` does (`Picker`, with the same index, cooldown and `--dev` rules) and asks the destination's perl what it has (`ModuleChecker`). It downloads no archive: metadata comes from a build of that release in `~/.caravan/builds/`, when there is one. MetaCPAN is asked for the release date only for a release public CPAN owns, under the rule that keeps private names off public services; `--offline` reads the cached index and asks nothing. Both share `info.rs` (`Info`), which prints the text or the `--json` object. `caravan show` is an error (exit 2) that names `caravan info`.
- Version ranges in the main CLI attach directly to the module name (`'Foo>=1.0,<2'`). `Foo~RANGE` works in `caravan cpanm` and `caravan cpm`.
- No project command takes `--test` / `--no-test` for dependency tests (see `test-deps`); `add --test` selects the cpanfile's test phase. `caravan lib install` takes `-t` and `-f`.

## Architecture

### Module map

One crate under `src/`:

```
main.rs                 main CLI (clap); runs an alias's translation first (argv[0] or first argument)
alias.rs                caravan cpanm/cpm/carton/carmel: their arguments as a main-CLI command line
help.rs                 clap definitions for custom-parsed commands, man page generation, alias help
reference.rs            single table of CARAVAN_* env vars and caravan.toml keys (renders man pages, tested)
context.rs              Ctx: per-install project context, settings, perl, and feature selection
caravan_toml.rs            caravan.toml parser, allowlist validation, and precedence helpers (pick, env_bool)
settings.rs             Settings: disable, perl.download, cooldown, timeouts, retries, index-max-age
options.rs              Options: what a project's builder and caravan lib install ask of the engine
engine.rs               builder: the tasks of a run (resolve, fetch, dependencies, configure, build, test), import into the artifact repository
engine/sched.rs         task scheduler on a fixed worker pool
engine/lookahead.rs     I/O lookahead for fetching and unpacking declared META requires
engine/fetch.rs         a release's download, the download cache, vendor/cache archives, unpack
engine/git.rs           git sources: ls-remote, clone once a run, ssh batch mode
engine/named.rs         sources named for a module, each checked for that module
engine/steps.rs         the commands a build runs: environment, compiler probe, configure, make, test, install command
engine/makemaker.rs     reads a MakeMaker Makefile for the work caravan can do in make's place
engine/plan.rs          caravan lib install --dry-run's plan
engine/workdir.rs       a run's work directory, build.log and per-dist logs
resolve.rs              project resolver, requirement merge, ResolvedGraph and runtime closures
resolve/picker.rs       Picker: ordered build/release sources, cooldown, perl ceiling, cascade search
indexes.rs              main CLI package indexes (IndexSet, ownership, archive URLs, public_cpan)
index.rs                02packages, MetaCPAN, cpanmetadb, and darkpan index readers and mmap table
sources.rs              Service/Sources policy: which network services normal, mirror-only, and offline allow
cooldown.rs             release cooldown, MetaCPAN dates/dev releases, PAUSE CHECKSUMS literal parser
pause.rs                a public CPAN archive against its CHECKSUMS, and PAUSE's OpenPGP clear-signature on it
pause_keys.rs           the PAUSE signing keys built in
dist.rs                 PAUSE paths (CPAN::DistnameInfo) and path validation (check_pause_path)
module_name.rs          module/package name validation rules
http.rs                 HTTP(S) client (ureq + rustls), conditional GET, file: URLs, lazy CA verifier
netrc.rs                ~/.netrc / $NETRC login lookup for mirrors
unpack.rs               tar.gz / tar.bz2 / tar / zip extraction with path sanitising and parallel writes
runner.rs               subprocess execution with controlled env, idle/total timeouts, signal handling
static_install.rs       x_static_install: 1 builds without Build.PL/Makefile.PL
store.rs                artifact repository: artifacts and their manifests, import, build locks
store/rollout.rs        installing artifacts into a lib: Layout, the ExtUtils::Install copy, file clash checks
store/relink.rs         paths baked into built files (Mach-O, ELF, .la), rewritten for where they end up
perl.rs                 target perl probe (%Config, @INC, version, core_count, hidden_inc, plenv_choice)
perls.rs                caravan perl management, relocatable-perl downloads, .perl-version pins
version.rs              version.pm parsing and comparison
requirements.rs         CPAN::Meta::Requirements parsing, merging, and formatting
meta.rs                 META.json / META.yml / MYMETA.* parsing and v1->v2 conversion
pmfile.rs               dist provides via embedded Parse::PMFile; static $VERSION reader (Module::Metadata)
cpanfile.rs             cpanfile evaluation via embedded pure-Perl shim and --lines locator
cpanfile_edit.rs        surgical cpanfile edits for caravan add / remove / audit --fix, with verification
target.rs               the main CLI's target grammar (modules, paths, dist:, git+, URLs, Foo@SOURCE) and the aliases' (`legacy`), typed
snapshot.rs             cpanfile.snapshot parser and emitter (Carton/Carmel format + git commit pathnames)
project.rs              App: project operations (resolve, build, snapshot, add/remove/update, list, tree)
project/main_cli.rs     main CLI project command dispatch, locking, errors, and exit codes
project/diff.rs         caravan diff (dist, Changes, and source diffs)
project/exec.rs         caravan exec/run environment setup and plenv shim bypass
project/explain.rs      why a resolve failed: where a module was looked for, frozen pins, the perl ceiling
project/integrity.rs    cpanfile.snapshot.sha256 generation and verification
project/outdated.rs     caravan list --outdated [--dev] and caravan audit [--fix]
project/info.rs         caravan info: a module's pin, requirements and requirers
project/package.rs      caravan package, vendor/cache archives and its 02packages index
project/rollout.rs      the copy into local/: marks, takeover check, atomic swap, recovery
project/test_deps.rs    caravan test-deps parallel dependency test runner
lib_install.rs          installing modules into a lib (caravan lib install and caravan lib look)
libs.rs                 caravan lib install/list/uninstall and the packlist reader
info.rs                 what caravan info and caravan lib info print: the fields, the text and the JSON
lib_info.rs             caravan lib info: the release an install would pick, and what a lib has
tool.rs                 caravan tool install/list/upgrade/uninstall and launcher management
script.rs               caravan run inline script environments and --with layered project environments
project_state.rs        .caravan/env.json state and staleness checks
audit.rs                CPAN Security Group advisory feeds, version matching, [[audit.ignore]]
distroprefs.rs          CPAN.pm YAML distroprefs matching, patching, and build keys
event.rs                typed Event/Step enums, verbosity/UI modes, Cpanm/Live/Plain/Json renderers
log.rs                  build.log and per-dist log writers, env redaction
sync.rs                 priority semaphore and concurrency primitives
atomic.rs               atomic file writes, multi-file publish, file and directory flocks
platform.rs             what differs by OS, behind one API; Windows-invalid file names, retry
platform/unix.rs        flock, process groups and signals, exec, symlinks, modes, mmap (all of libc)
platform/windows.rs     LockFileEx, job objects, console control handler, spawn-and-wait, junctions
trace.rs                CARAVAN_TRACE timeline and setting diagnostics
runtime/                embedded Perl helpers: Caravan::Isolate, Caravan::HasCompiler, Parse::PMFile
```

### Platforms

Caravan runs on macOS and Linux. It compiles for Windows (`x86_64-pc-windows-gnu` and `-msvc`), and that port is not finished or tested: see the list below.

- **System calls live in `platform/`.** No other module uses `libc`, `std::os::unix`, `std::os::windows` or a `cfg(unix)` / `cfg(windows)` of its own (a few older `cfg(unix)` blocks in `http.rs`, `netrc.rs` and `perl.rs` remain, and tests may be gated). A module calls `platform::flock`, `platform::exec`, `platform::symlink` and so on, and each OS's file implements them.
- **`unix.rs` is the reference.** `windows.rs` gives each call its nearest equivalent, after uv:

| Unix | Windows |
|---|---|
| `flock(2)` on a file or a directory | `LockFileEx` through std's `File::lock`; a directory's lock is `CARAVAN_HOME\locks\<sha256 of its canonical path>.lock`, which every Caravan of the user shares. A build lock's file stays when it's released (an open file can't be removed for the next holder to make anew). The lock ends with the process, so a child that outlives Caravan doesn't keep it |
| `exec` (`caravan exec`, `caravan run`, `carton exec`) | spawn, wait, exit with the command's whole exit code. Caravan ignores Ctrl-C meanwhile (the console sends it to the command too). The program is looked up through `PATHEXT` (`prove` is `prove.bat`). A kill-on-close job object ends the command if Caravan is killed (started as a build step is, below) |
| a build step's process group, `SIGTERM` then `SIGKILL` on a timeout | a job object, terminated. The step is started suspended, put in the job, then resumed, so everything it starts is in it. When the job can't be made or joined, the step alone is terminated. The interrupt handler and a finishing step share a lock, so it never ends a job whose handle is closed |
| `SIGINT` / `SIGTERM` / `SIGHUP` handler, then death by that signal | a console control handler (its own thread), then the default handler ends Caravan |
| symlinks | a symlink where the user may make one (Developer Mode), else a junction for a directory (`platform::symlink_dir`, for a target that isn't there yet), a hard link for a file, or a copy where there can't be one. Nothing already at the link's path is replaced |
| `rename` | the same, tried again for about 10s while another process (a virus scanner) holds the file; not when the target is a directory |
| `renamex_np` / `renameat2` exchange | unsupported; callers fall back to two renames |
| `mmap` of the package index | the file is read (a mapped file can't be replaced) |
| mode bits | only the owner's write bit, as the read-only attribute |
| `:` in `PATH`, `PERL5LIB`, `CARAVAN_HIDE_INC` | `;` |
| `/bin/sh -c` | `cmd.exe /D /S /C` |
| `$HOME` | set from `%USERPROFILE%` at startup when unset, for Caravan and what it starts |
| `file:///abs/x` for `/abs/x` | `file:///C:/dir/x` for `C:\dir\x` (and for canonicalize's `\\?\C:\dir\x`), `file:////server/share/x` for a UNC path; a relative `file:vendor/x` has `/` for the path's `\`. Read back the same way (`http::file_url`, `file_url_path`, `encode_path`) |
| removing a symlink | a link to a directory (a symbolic link or a junction) is removed as a directory (`platform::remove_link`) |
| a symlink's target, as an archive or Caravan writes it with `/` | written with `\`: Windows makes a link whose target has a `/` and then can't follow it |
| `patch -N -t --fuzz=3` for a distroprefs patch | GNU patch gets `--binary` too, or it reads an LF patch as text and refuses it |

- **Decided for Windows.**
  - `CARAVAN_HOME` defaults to `%USERPROFILE%\.caravan`, as on Unix: short, which matters for the 260-character path limit during builds.
  - The perl is the one on `PATH` (usually Strawberry Perl, whose `gmake` and `gcc` Caravan finds through `%Config`). `caravan perl install` from Strawberry's portable zips comes later. ActiveState, Cygwin and MSYS perls are out of scope.
  - The main CLI comes first. The aliases translate into it and have no Windows behaviour of their own. `.bat` wrappers, `dmake` / `nmake` perls and `cmd.exe` quoting come later.
- **Archives.** On Windows an entry is left out, with a warning, when a path component has a reserved character (`< > : " | ? *`, a control character), is a device's name (`CON`, `NUL.txt`, `COM1`) or ends in a dot or a space, or when it differs from an earlier file only in case.
- **Static install is off on Windows.** It would have to write a `.bat` wrapper for each script, as `pl2bat` does; every dist is built with its `Makefile.PL` / `Build.PL` there, whose toolchain does that.
- **Not on Windows yet, and said so:** `caravan perl install` (no prebuilt perls; use Strawberry Perl), `caravan tool install` / `upgrade` (launchers are shell scripts).
- **Not done, and not said:** paths handled as strings with `/` (`starts_with('/')` as the test for an absolute path or for "this argument is a path", `~`, messages that join a path with `/`), `.bat` wrappers for installed scripts, `#!` handling, the plenv lookups, the test suites' harness.

### Front ends and layering

The front ends are aliases: `main.rs` runs every front-end name (`cpanm`, `cpm`, `carton`, `carmel`, as a command or as the program's name) through `alias.rs`, which rewrites the command line into the main CLI's before anything else reads it. Past that point nothing knows which name was typed: there's one wording and one set of conventions, the main CLI's.

| Layer | Modules | Role |
|---|---|---|
| Command lines | `main.rs`, `alias.rs`, `project/main_cli.rs` | Arguments, defaults, messages, and exit codes |
| Project & lib operations | `project.rs` + `project/*.rs`, `lib_install.rs` | `App` holds a project command's state; `lib_install.rs` takes the destination as `InstallExtra::dest` (`libs::Dest`: the site library, `-l DIR` or `-L DIR`) |
| Resolver | `resolve.rs` | Walks the cpanfile and snapshot over the artifact repository |
| Engine | `engine.rs`, `resolve/picker.rs`, `store.rs`, ... | Builds into the artifact repository and installs nothing: the layer above installs from it. `options::Options` passes policy as named fields (`project` for a project's builder, `final_lib`, `self_contained`, `scandeps`, etc.). Reports via events (rendered at the process-wide verbosity, `event::set_verbosity`) and decides no exit codes |

`project/main_cli.rs` is a child module of `project.rs` so it shares `App`'s private operations.

A few places read process-wide state instead of a handed-down value: `event::verbosity()` is a process-wide output setting, and `sources::restrict` sets a process-wide network mode.

### Crates and TLS

Key crates (`Cargo.toml`): `clap` + `clap_mangen`, `ureq` (with `rustls` + `ring`, `webpki-roots`, `socks-proxy`), `rustls-native-certs`, `url`, `flate2` (`rust_backend`), `bzip2-rs`, `tar`, `zip`, `serde_json`, `yaml-rust2`, `toml` (parser only), `regex`, `sha2`, `libc`, `anyhow`. No async runtime (`tokio`): work is mostly subprocesses and bounded I/O, so plain OS threads are simpler.

`http::Verifier` checks server certificates against `webpki-roots` (plus `SSL_CERT_FILE` / `SSL_CERT_DIR`) first. Only if none match does it lazily load the OS trust store via `rustls-native-certs` once per run, avoiding eager keychain reads on every invocation. Setting `SSL_CERT_FILE` or `SSL_CERT_DIR` replaces the platform store, matching OpenSSL and `curl`. The crate is `rustls-native-certs`, not `rustls-platform-verifier`, on purpose: it adds roots to rustls' own verifier instead of handing the check to the OS, so verification is the same on every platform and the Linux build stays static.

Mirror credentials from `~/.netrc` / `$NETRC` (`netrc.rs`, `machine` entries only, skipping world/group-readable files) are sent as an `Authorization` header (`Http::netrc_auth`), never embedded in URLs or logs. `Http::call` follows redirects itself and forwards credentials only on the same scheme/host/port or from `http` to `https` on the same host.

Caravan asks for gzip and decodes it itself, except for URLs that end in an archive extension (`.gz`, `.tgz`, `.bz2`, `.zip`, ...), which are kept as sent. `ureq`'s gzip feature stays off: it decodes whatever is labelled gzip, and some mirrors label a `.tar.gz` that way.

## Perl reimplemented in Rust

Where Caravan does in Rust what a Perl library does for cpanm, Carton, Carmel or cpm. Each one can drift from the module it copies, so each row gives a reason to exist (usually a hot path, or avoiding a CPAN module) and how it's checked, from unit cases taken from the original's behaviour to differential and integration suites. The ported cpanm, Carton and Carmel logic isn't listed: that's the product.

**Keep this table current.** Add a row, with its reason and its check, when Caravan takes over something a Perl library did. Remove the row when the work goes back to perl.

| Caravan | Reimplements | Why in Rust | Checked by | Notes |
|---|---|---|---|---|
| `static_install.rs` | `Module::Build::Tiny` 0.053's build, as `App::cpm::Builder::Static` does it (`x_static_install: 1` builds, `pm_to_blib`, `ExtUtils::Helpers` `#!perl` scripts) | Implements the static-install spec (as `cpm` does) | `tests/cpm/t/25_static_install.t`, `tests/diff`, `tests/static-build-diff/run` (MBT's blib: paths, executable bits, contents, man page titles) | Plain copies in Rust, perl where Rust stops: a dist that uses `AutoLoader` has `lib` copied by `pm_to_blib` in perl (autosplit), man pages go through perl's `pod2man`. Omits `lib/*.PL` and XS, as `cpm` does |
| `audit.rs` | `CPAN::Audit` matching (`advisories_for`, `Version::in_range`) | `caravan audit` runs without `perl` or `CPAN::Audit` | Unit tests, `tests/audit-diff/run` | Conditions within one range are ANDed, any range of the list matches, `fixed_versions` are excluded. Reads the live feed's `=V` as `==V` (as MetaCPAN does). Checks the snapshot's own version, so a release newer than the data still matches an open range |
| `version.rs` | `version.pm` parse and compare | Hot path in every resolution step | Unit tests, `tests/version-diff/run` | Lenient on `1.23-TRIAL` (reads `1.23`). Clamps components above `2^31 - 1`, as `version.pm` does |
| `requirements.rs` | `CPAN::Meta::Requirements` (ranges, `==`, `!=`, merging, string formatting) | Hot path in every resolution step | Unit tests, `tests/version-diff/run`, `tests/version-diff/strings` | Strings as CMR prints them: equal bounds keep the newer spelling, a redundant `>= 0` is dropped, dotted versions normalize, exclusions keep their order, an empty operand is an error. A requirement is kept as its string, so after `0, != X` a later `!= 0` prints `!= 0` where CMR prints `> 0`; the accepted versions are the same. Strict merge (an error on conflicting ranges or non-LAX versions) for the user's `cpanfile`/`cpm.yml` and within one dist's own `META`; lenient (`Requirements::add`) across separate dists, so the resolver reports those conflicts. Only installed relationships are merged (`conflicts` never are) |
| `meta.rs` | `CPAN::Meta`, `CPAN::Meta::Converter` (v1→v2), `CPAN::Meta::YAML` | Read for every dist | Unit tests, suites, `tests/meta-diff/run` | Keeps YAML scalars as written; last repeated key and last document win; first existing META/MYMETA file wins (as in `cpanm`). Prereqs are cleaned as Converter does: v1 spec rules, invalid module names dropped, malformed versions cleaned before the strict merge. No `CPAN::Meta` validation (a META with no name or version is still used). Rejects a few YAML forms `CPAN::Meta::YAML` takes (`key:\tval`, `\x41`) |
| `pmfile.rs` (`static_version`) | `Module::Metadata` (`$VERSION` extraction) | Hundreds of installed-module checks per run | Unit tests, `tests/static-version-diff/run` | Handles plain literal `$VERSION` assignments and POD rules; falls back to `Module::Metadata` in `perl` for dynamic expressions (`eval`, `version->declare`). A dist's `provides`, only when META has none, comes from the embedded `Parse::PMFile` run in `perl`, with PAUSE's indexing and `no_index` rules (`tests/provides-diff/run`) |
| `dist.rs` | `CPAN::DistnameInfo` (`cpanid`, `filename`, `dist`, `version`) | Every index lookup and snapshot entry | Unit tests, `tests/distname-diff/run` | Hand-ported regex; same archive extensions as `CPAN::DistnameInfo` |
| `http.rs` (`file_url_path`, `encode_path`) | `URI` 5.34's `file:` decoding (`URI->new($url)->file`) and `URI::file->new($path)` encoding | Used for `cpanfile` URLs, mirrors, and downloads; `URI` is not core | Unit tests (expected values taken from URI 5.34) | Decodes `%XX`, leaves an invalid escape as written, rejects `%2F`/`%00`, strips `?query`/`#fragment`/`;params`. `file://localhost/x` is `/x`. Treats `file://rel` as relative to the `cpanfile`, where URI reads a host. Written URLs encode everything but ASCII letters, digits and `-._~!$&'()*+,=:@/` |
| `cooldown.rs` (`parse_checksums`) | PAUSE `CHECKSUMS` Perl hash literal (`mtime`, `sha256` and `cpan_path`), which CPAN.pm evals in a Safe compartment | Avoids `eval`ing downloaded files in `perl` | Unit tests, `tests/caravan/t/cooldown_checksums.t` | Parses quoted strings, barewords, numbers, and nested hashes only; any other syntax gives nothing. The cooldown's dates don't need the PGP signature, which is skipped there |
| `pause.rs` (`verify`) | The signature check CPAN.pm leaves to `Module::Signature` and `gpg` (`CPAN::Distribution`'s `CHECKSUM_check_file`) | One static binary, with no `gpg` and no keyring; the keys are built in | Unit tests on real signed files, `tests/caravan/t/checksums.t` | RFC 4880 clear-signed text with one v4 RSA signature, as PAUSE writes it; anything else is an error |
| `engine/makemaker.rs` | Two things `make` does for a Makefile `ExtUtils::MakeMaker` wrote: the `blib` directory rules (`mkdir -p`, `chmod $(PERM_DIR)`, `touch .exists`) and the `$(NOECHO) $(NOOP)` recipe lines | A dist's `make` otherwise starts some 30 processes for them, about a fifth of a cold install | Unit tests, `tests/caravan/t/makemaker_shortcuts.t` (the same `blib` tree, file for file, with the shortcuts off) | Only for a Makefile that says exactly what MakeMaker writes: every `.exists` rule is MakeMaker's three lines with `CHMOD`, `TOUCH`, `NOECHO`, `DFSEP` and `PERM_DIR` at their defaults, all of them or none; `NOOP` is `$(TRUE)` and never part of a larger command, in sub-Makefiles too. Anything it can't read (a directive, a variable set twice, `+=`) leaves the Makefile to `make`, as do `make` arguments and `MAKEFLAGS`. `CARAVAN_DISABLE=mm-dirs,mm-noop` |
| `index.rs` | `02packages` and MetaDB readers | Simple formats, hot path | Unit tests, integration suites | Compiles `02packages` to a sorted mmap'd text table |
| `snapshot.rs` | `Carton::Snapshot` parser and emitter | Core lockfile format | Unit round-trips, `tests/carton`, `tests/carmel` | Follows `Carton::Snapshot::Emitter` ordering; normalizes requirements via `requirements.rs`, as Carton reads them through CMR |
| `unpack.rs` | `Archive::Tar` / `tar`, `Archive::Zip` | No external `tar` needed; parallel extraction | Unit tests, suites, `tests/diff` | Sanitises paths (logging skipped entries); wraps rootless archives; `CARAVAN_DISABLE=par-unpack` |
| `store.rs` (`Layout`), `project.rs` (`setup_pm_text`, `.caravan/Caravan/Setup.pm`), `project/exec.rs` | `local::lib` paths/env | Core runtime setup | Integration suites | |
| `libs.rs` (`caravan lib list`/`uninstall`) | `ExtUtils::Packlist`, `ExtUtils::Installed`, `cpanm -U`'s packlist-based removal | Reads plain files directly without `perl` | Unit tests, `tests/caravan/t/lib.t` | Reads only the target lib's `.meta/*/install.json` and `auto/**/.packlist`, not all of `@INC`. A packlist line's `relocate_as=` attribute (a relocatable perl's) wins over the recorded path and resolves against the packlist's directory. Verifies paths stay inside the target, keeps files another packlist lists, and removes emptied directories only up to the target's own |
| `distroprefs.rs` | `CPAN::Distroprefs` matching and `CPAN::Distribution` patching | Reads CPAN.pm prefs without `CPAN.pm` or `YAML.pm` | Unit tests, `tests/caravan/t/distroprefs.t`, `distroprefs_patch.t` | Uses Rust regexes (a document with look-around or backreferences is reported and skipped). `module` matches the dist's main module, taken from the dist name, so prefs apply before download. Picks `-p0` when every file the patch names exists as written, else `-p1`, as CPAN.pm guesses it, ignoring a context diff's hunk headers. Local patch files only |

## Cache, artifact repository, and lock layout

### Directory layout

| Path | Contents |
|---|---|
| `$CARAVAN_HOME/builds/<perl-ver>-<arch>[-pp]/<CPANID>[@<key>]/<Dist-Ver>/` | Shared artifact repository (`~/.caravan/builds/` by default) |
| `$CARAVAN_HOME/work/<epoch>.<pid>/` | A run's work directory: unpacked dists, `build.log` (the run's header and timeline) and `<Dist-Ver>.log` for each dist it builds. Removed after 7 days. With `CARAVAN_LOG_DIR`, the logs go to `$CARAVAN_LOG_DIR/<epoch>.<pid>/` instead, which Caravan never removes. No `latest-build` or `build.log` link to the last run |
| `$CARAVAN_HOME/perls/<release>/` | Managed `relocatable-perl` installations |
| `$CARAVAN_HOME/perls/known-sha256.json`, `perls/.lock` | Trust-on-first-use digests and the install lock, shared by all managed perls |
| `$CARAVAN_HOME/scripts/<hash>/` | Hidden project environments for inline scripts and `caravan run --with` |
| `$CARAVAN_HOME/tools/<Dist>/` | Hidden project environments for `caravan tool` |
| `$CARAVAN_CACHE_DIR/dists/<namespace>/<PAUSE-path>` | Downloaded archive cache (`$CARAVAN_HOME/cache/dists/` by default) |
| `$CARAVAN_CACHE_DIR/sources/<escaped-mirror-url>/` | Cached `02packages.details.txt.gz`, `.validators`, and mmap'd `02packages.details.txt.table` |
| `$CARAVAN_CACHE_DIR/checksums/<A%AU%AUTHOR>` | PAUSE's `CHECKSUMS` per author directory, and `.validators` |
| `$CARAVAN_CACHE_DIR/audit/` | Cached CPANSA release file, live feed, and `.validators` |
| `$CARAVAN_CACHE_DIR/perls-releases.json` | Cached GitHub `relocatable-perl` release list (1-hour TTL) |
| `.caravan/` (or `.caravan/projects/<id>/`) | Per-cpanfile project state (`env.json`, `Caravan/Setup.pm`) and project-wide `.caravan/lock` |
| `local/` | Optional rolled-out runtime library (`.caravan-rollout`, `.caravan-cpanfile`) |
| `vendor/cache/` | Offline archive bundle (`caravan package` / `carton bundle` / `carmel package`) |

### Artifact repository

Each built distribution lives at `<builds_dir>/<CPANID>[@<key>]/<Dist-Version>/`. The artifact is the whole build tree, with Caravan's records in `blib/meta/`:
- `install.json`: provides with versions, configure requirements (implicit ones too, so the snapshot can pin them), source pathname, `sha256`, and where they apply `source` key, `source_fingerprint` (directories), `git_rev` (git), `build_key`, build options, and a `distroprefs` record (`{file, fingerprint}`). Other prerequisites are read from MYMETA. So are the configure requirements a snapshot is checked against, except their versions: a configure can write the version it ran with (ExtUtils::MakeMaker::CPANfile does, and Module::Build when the dist declares none), so those come from the archive's `META` (`Artifact::asked_to_configure`). If `META` doesn't name an implicit requirement, any version will do. If a distroprefs `depends` sets the version, it stays.
- `MYMETA.json`: copied from `MYMETA.json` or converted from `MYMETA.yml`. An artifact without the copy is read from the build root's MYMETA files.
- `caravan-files.json`: the manifest of what the build installs. The import writes it last, so its presence marks a whole import, and its mtime is the artifact's import stamp.

The repository is keyed by the perl's version and archname. There is no hash of the perl binary or of a dist's XS dependencies. Several versions of a dist live side by side.

Artifacts are shared and normally immutable: the first complete import wins, because another process may already be installing from it. One is replaced only when the build was forced (`--reinstall`), when it's incomplete or failed the hash lock, or when it comes from a mutable source (below). The replacement is one atomic directory swap where the OS has one.

A release with a PAUSE path and no author uses `_` as `<CPANID>`. Non-PAUSE builds (URLs outside `authors/id/`, local archive files, directories, git repositories) use `_<12-hex-sha256>` via `engine::source_key` (`url:URL`, `file:<real>`, `dir:<real>`, `git:URL@COMMIT`, or `git:URL#REF`), so distinct sources with the same dist name never collide. `install.json` records the key as `source`, which a cpanfile `url` pin matches (`Artifact::built_from`; a build without it is matched by its `target`). A build of a non-PAUSE source always replaces the one at its path.
- **Directories** record `source_fingerprint` (`store::dir_fingerprint`: file names, sizes, and mtimes excluding build leftovers, VCS dirs, `local`, `.caravan`, `.o`, `.bs`, and `.c` next to `.xs`). A cpanfile `url` pin takes the build only while the fingerprint matches. A build without a fingerprint counts as changed.
- **Non-PAUSE archives** record `sha256`. A local archive file is hashed again, once per run (`Artifact::source_unchanged`). A remote URL that's already built isn't downloaded again by a project install, so a change there is seen only when something downloads it; then a build from different bytes replaces the artifact (`store::import_replaces`), and the same bytes keep the first build.
- **Limit of `--frozen` for these.** `cpanfile.snapshot.sha256` has no entry for a non-PAUSE archive, so `--frozen` doesn't check its bytes.
- **Naming.** A non-PAUSE dist with no META file, or whose archive isn't named for it (GitHub's `v1.0.tar.gz`), is named by what its configure writes to MYMETA, so the snapshot, the summary and `caravan list` agree with the build. Otherwise the archive's name stays (`Try-Tiny-0.32-patched`).
- **Build options / distroprefs** append `@<key>` (`distroprefs::build_key`), separating customized builds from plain ones.
- **Static install** is on by default for a dist with a META.json or META.yml that says `x_static_install: 1`, as in `cpm` and `cpanm --static-install`. cpanfile build options, a recipe that changes the build and `CARAVAN_DISABLE=static` turn it off. All other dists run `Makefile.PL`/`Build.PL` and `make`/`./Build`.

A requirement that an artifact satisfies (by its provides) needs no fetch or build. A dist being built gets its dependencies' blib directories on `PERL5LIB`, not an installed tree.

### Pure-Perl builds

Pure-Perl builds (`PUREPERL_ONLY=1` in `PERL_MM_OPT`, `--pureperl-only` in `PERL_MB_OPT`) live in a separate `<perl-ver>-<arch>-pp/` repository (`App::builds_dir`), so compiled and pure-Perl artifacts never stand in for each other. Nothing in `install.json` says which a build is: the repository does.

- **Precedence (`Ctx::pure_perl`)**: CLI (`--pure-perl` / `--no-pure-perl`) > `.caravan/env.json` explicit choice > `CARAVAN_PURE_PERL` > shell (`PUREPERL_ONLY=1` / `--pureperl-only`) > `caravan.toml` `install.pure-perl` > off. A choice made on the command line is recorded in `env.json` as explicit. `add`, `update`, `remove` and `run` keep an explicit choice and recompute an inherited one. A plain `caravan install` chooses again, without the recorded choice. Commands that read the installed state (`Ctx::as_installed`: `list`, `tree`, `show`, `package`, `test-deps`) use whatever `env.json` recorded. `project_state::check` reports `Stale::PurePerl` when an inherited source changes.
- **Not in the snapshot.** The snapshot doesn't record the mode. `CARAVAN_PURE_PERL` and `caravan.toml` count only in a main CLI project, so a script's own environment follows only the shell. A tool records `pure_perl` in `tool.json` and `caravan tool upgrade` keeps it. `caravan run --with` builds its extras as the project's `env.json` records.
- **Compiled fallback warning**: After resolution, every artifact in a pure-Perl install, built now or reused, is checked for compiled libraries ending in `dlext` (`store::warn_compiled`). A dist with no pure-Perl fallback still installs, with a warning naming its compiled files, repeated whenever it's reused (not with `-q`). So the `-pp` repository doesn't guarantee an XS-free build.
- **Builds made in the default repository** under the shell's `PUREPERL_ONLY=1` can't be told apart from compiled-free builds. `--reinstall` rebuilds one.
- **Local directories**: An ordinary build of a user's directory runs in place. A pure-Perl build of one is made in a clean copy in the work dir (`store::clean_source_copy`), so compiled files left in the source tree's `blib/` are excluded.
- **`caravan lib install --pure-perl` and `caravan tool install --pure-perl`**: Build into `-pp` with the same warning. In a lib that already has a compiled install, `Options::replace_compiled` ignores modules in the arch dir and `drop_left_behind` removes stale compiled files from the previous `.packlist` so they cannot shadow the pure-Perl copy.
- **Aliases**: `caravan cpanm --pp` and `caravan cpm install --pp` are `--pure-perl` on the translated command, so the rules above apply, warning included.

### Download cache

Remote archives with a PAUSE path are cached under `$CARAVAN_CACHE_DIR/dists/<namespace>/<PAUSE-path>`. A `file:` mirror is read in place.
- **Namespaces (`cache_namespace`)**: Public CPAN hosts share `cpan`, over `http` and `https` alike. An `https` host root with no credentials uses its host name. Any other mirror uses its sanitized host/path plus a 12-hex hash of scheme, credentials, host, and path, so those never share across schemes or logins. Credentials are only ever in the hash.
- **Immutability**: A PAUSE path names one archive for good. A cached archive is never fetched again, even under `--reinstall`. An archive is written to the cache only after unpacking and passing any integrity check; a cached archive that fails either is evicted and re-downloaded. There is no command to clear the cache: deleting files under `$CARAVAN_CACHE_DIR/dists/` makes Caravan fetch them again when it next builds them, which, with `caravan lib install --reinstall` (the build made from the old archive is otherwise reused), is the answer for a mirror that republished a path. A project's `cpanfile.snapshot.sha256` then names the changed archive until its line is removed.
- **`caravan package`** puts the archive of every snapshot entry into `vendor/cache`, with a `modules/02packages.details.txt.gz`: pins another OS or perl needs and the test-only pins of `lock-test-deps` included; without a snapshot, the resolved artifacts. It looks only in the cache namespaces of each dist's own mirrors (its `dist` pin's `mirror`, else the project's), never another mirror's archive at the same path, and downloads what's missing from those mirrors. Cached and fetched archives are checked against the lock's hash. `--cached` fetches nothing. A dist with no PAUSE path (`url`, `git`) is left out with a warning.

### Locks and atomic writes

| Lock | Path / target | Purpose |
|---|---|---|
| Build lock (`store::BuildLock`) | `<builds_dir>/<owner>/.<Dist-Ver>.lock` (flock, unlinked on drop) | Deduplicates concurrent builds of the same CPAN release across processes. Best effort: where locking fails, the atomic import still protects the artifact, but a dist can be built twice |
| Project lock | `.caravan/lock` (flock) | Serialises the main CLI's installs and snapshot writers for one root, whichever cpanfile (`install`, `add`, `remove`, `update`, `prune`, `reinstall`, `test-deps`, `audit --fix`, `run` auto-install) |
| Rollout lock | `flock` on the parent directory of `local/` (via `atomic::FileLock::take_dir`) | Serialises concurrent rollouts without creating a lock file. Best effort, where the file system can lock a directory |
| Index dir lock | `flock` on the index cache directory | Serialises replacing `02packages` and its `.validators` file. Best effort |
| Script environment lock | `$CARAVAN_HOME/scripts/<hash>/.lock` | Serialises installs of one script environment |
| Perl install lock | `$CARAVAN_HOME/perls/.lock` | Serialises managed perl installs |
| Tool lock | `$CARAVAN_HOME/tools/.lock` (flock) | Serialises `caravan tool` installs, upgrades, and uninstalls |

- **Build-lock protocol**: The engine holds a release's build lock while it fetches, configures, builds and imports it. It lets go while the task waits for dependencies, so two processes never wait on each other, and takes it again afterwards, checking again for an artifact another process made meanwhile. Under `split-deps` it also lets go after the build, before the import. The other process polls (`Next::Later`) and uses the artifact.
- **Artifact import**: Stages into `<owner>/.<Dist-Ver>.tmp.<pid>.<thread>.<n>` (`atomic::temp_path`) and swaps into place. An import that finds a complete artifact there (its manifest and `install.json`) keeps it, unless it must replace it (above). `Repository::load` ignores all dot-names. It sweeps a staging dir only when its PID is dead and it hasn't changed for an hour: a repository shared between machines holds other machines' PIDs.
- **Project state publication (`atomic::publish`)**: After builds and rollout succeed, writes temp files and renames in order: `cpanfile.snapshot.sha256` → `cpanfile.snapshot` → `Caravan/Setup.pm` → `env.json`. A failed install leaves all of them as they were. Publication is ordered, not transactional: a crash between renames leaves a stale `env.json` (which `caravan run` and `caravan exec` check) or a `.sha256` that hashes an archive the snapshot doesn't list (which `--frozen` refuses, saying how to repair it).
- **Other files**: Standalone state and cache files are replaced with `atomic::write_atomic` (a temp name unique per process, thread and call, then a rename). A few are written inside a staged directory that is swapped in whole (a tool's environment, a rollout's marks) or by a command's own logic (`caravan init`, `caravan perl pin`).

### Staged installs, rollouts, and file clashes

Parallel real installs into one library race on packlists, `perllocal.pod` and shared directories. So every dist builds in its own work dir against its dependencies' blib directories, the result is imported into the artifact repository, and nothing is written into the target until the end. A dependent can start as soon as its dependencies are built. Only the **runtime closure** (`ResolvedGraph::runtime_closure` for projects; `Engine::graph` for `caravan lib install`) is copied into `local/` or `-L DIR`. That also leaves out test modules a dist misdeclares as build requirements.

- **Which roots (`App::deploy_set`)**: The main CLI resolves, builds and pins the runtime, test and develop requirements and every feature. `--local` copies the runtime requirements of the selected features and their closure. `--with-test` and `--with-develop` add those phases for that rollout only; a later plain `caravan install` syncs `local/` back to the runtime requirements and removes what it didn't roll out. `.caravan/env.json`'s `@INC` keeps every phase, so `caravan exec` still finds test and develop tools. Phases and features are separate: a cpanfile `feature 'test'` is not the test phase.
- **Rollout (`store::rollout_all`)**: Copies runtime artifacts via the target perl's `ExtUtils::Install`. After each ordinary artifact it verifies that the manifest's lib, arch, script and bin files landed in the target (man pages, dists with an `INSTALL.SKIP` and metadata-only copies aren't checked), and fails when they didn't: `ExtUtils::Install` installs nothing, silently, when the directory it reads is swapped away. A rollout whose artifact was replaced under it retries from the new one. Every rollout also writes `<arch>/.meta/<dist>/install.json` and `MYMETA.json`: Carton rebuilds a snapshot from those and drops every dist without one.
- **Atomic `local/` swap (`swap_rollout`, `recover_rollouts`)**: Under the parent-directory flock, Caravan builds the new tree in `.local.tmp-<pid>` (marked with `.caravan-rollout-scratch`), hard-links any user-owned files in `bin/` and `man/`, and swaps `lib/perl5/`, `bin/`, `man/`, and marks into `local/` via renames (moving old entries to `.local.old-<pid>` and rolling back on failure). Unrelated files in `local/` (e.g., `notes.txt`, `lib/App.pm`, `vendor/cache`) are untouched. A file in `bin/` or `man/` that no artifact of the old rollout installed is kept, unless the new rollout has that path; when an old artifact is gone, its files are unknown and kept too.
- **Recovery**: On entry under the lock, `recover_rollouts` removes a killed rollout's `.local.tmp-<pid>` and puts a `.local.old-<pid>` back. Only a directory a rollout made counts (`is_scratch`): that name with a process id, a real directory, holding `.caravan-rollout-scratch`. An empty directory with a rollout's name counts too, and so does one holding nothing but an empty mark: a rollout killed before it wrote the file, or between making it and writing it. A user's `.local.old-backup` or a link is never read or removed. Old entries are removed only once each is back in place; one that can't be put back is an error naming the directory, and the next run tries again. Without the lock nothing is swept.
- **Ownership & marks**: `.caravan-rollout` lists each artifact's path and import stamp, and says whether the lib has install records; an install that would write the same mark skips the rollout. Every later install of the cpanfile keeps its rollout in sync, and `caravan exec` puts that `local/` ahead of the artifact paths. The main CLI writes `.caravan-cpanfile`, the cpanfile that owns `local/`, and refuses to roll another cpanfile out over it; a rollout without that file belongs to the root `cpanfile`.
- **Taking over a `local/`**: It must be new, empty, marked (`.caravan-rollout` or Carmel's `.carmel`), or what an installer such as Carton or `cpanm -L` left (in `lib/`, `bin/`, `man/` and `share/`, only files under `lib/perl5/` or listed in one of its `.packlist`s). Other files in those directories (a `lib/Project.pm`, a `bin/mine`) make an unmarked `local/` refused before anything is built or written. Unrelated top-level entries don't count.
- **File clashes (`store::file_clashes`)**: When two dists install the same file in `lib/perl5`, arch, or `bin/`, Caravan warns once per file naming the winner (`! `; not with `-q`). Man pages and dists with an `INSTALL.SKIP` aren't counted. Who wins:
  - A rollout: the first in walk order, as the first on `@INC` is the one perl loads. `rollout_chunks` installs clashing artifacts in reverse order. A project uses the resolver's walk order, which is also `caravan exec`'s `@INC` order, so `local/` and `caravan exec` load the same copy. `caravan lib install` uses `GraphRec::walk_order`, not the order builds finished.
  - `--use-install-command`: the last one, dependencies first.
- **`caravan lib install --use-install-command`**: Runs each dist's `make install` / `./Build install` one at a time via `Engine::install_command`, in `GraphRec::runtime_order`. The build was configured for Caravan's staging lib, so the destination goes on the command line. For `-l`/`-L`: `INSTALL_BASE` plus `SITEARCHEXP`/`VENDORARCHEXP` pointing into it, so the `.packlist` `ExtUtils::Install` merges is the destination's own (`--install_base` for Module::Build). For the site library: the Config `INSTALL*` dirs. Afterwards Caravan relinks XS modules and installs `.meta/<dist>`, as a rollout does. A static build has neither Makefile nor Build and is rolled out as usual.
- **`caravan lib install --dry-run`**: The engine's scandeps mode (cpanm's `--scandeps`) with `format = "plan"`: dists are resolved and fetched, and configured only when their META leaves the requirements to Makefile.PL/Build.PL (`dynamic_config`). Configure requirements aren't installed first, so a dist whose Makefile.PL needs a missing module is marked in the plan with only its META's requirements; for a target that fails the run. `Options::scan_requirements` (`-v`) records each dist's requirements with their phases for the plan. Nothing is built or rolled out, and the destination needn't be writable.

## Resolution, indexes, and sources

### Package indexes

In the main CLI, package indexes (`indexes.rs`) come from three layers merged by `indexes::merge` (deduped by URL, nearest layer's default wins):
1. Command line: `-i`/`--index`, `--default-index`
2. Environment: `CARAVAN_INDEX` (comma-separated), `CARAVAN_DEFAULT_INDEX`
3. Project: top-level `cpanfile` `mirror` lines, then `caravan.toml` `[[index]]` entries

A module pin (`requires 'X', mirror => URL` without `dist`/`url`/`git`, or `caravan.toml` `[sources]`) routes that module to a single index; `explicit = true` indexes serve only pinned modules.

- **Validation**: `caravan.toml` is checked when read, with `path:line`: duplicate index names, two defaults, a default that is also `explicit`, a `[sources]` entry naming no `[[index]]`, and a URL with a login, query or fragment are errors. Logins go in `.netrc`; one given by a flag or the environment is used and never written. The settings the indexes replaced (`CARAVAN_MIRROR`, `CARAVAN_MIRROR_ONLY`, `install.mirror-only`, `--mirror` / `--mirror-only` on `caravan lib install` and `caravan tool install`) are errors naming their replacement.
- **Saving**: `caravan add -i URL` saves the index as an `[[index]]` named by its host, ahead of `caravan.toml`'s others, and restores both files together on failure or a signal. `caravan audit --fix --force` changes only the version of the declaration it widens and saves no index.
- **Conditional re-check (`index::mirror_index`, `Http::mirror_checked`)**: On every run that looks modules up, Caravan re-checks each remote `02packages.details.txt.gz` with a conditional request using the stored `ETag` and `Last-Modified` from `<file>.validators` (bound to the final post-redirect URL without credentials). It sends the server's validators, not the copy's download time: a mirror synced with `rsync -t` can republish an index with an older mtime. `CARAVAN_INDEX_MAX_AGE` (or `caravan.toml` `[install]` `index-max-age`, default `0`) skips the request while the last check is within that age (future timestamps are never fresh). A `304` touches `.validators` without rewriting the archive so the compiled table stays valid. A `200` is validated before replacing the cached copy, and the table is written from that same read (`index::Checked`, tied to the file by its length and gzip trailer), so a new index is decompressed and parsed once. On transient failure (`http::Unreachable`: connection error, timeout, 5xx/429 after retries, refused proxy, or invalid body), Caravan uses the cached copy with one warning per run; `404`/`410` or failure with no cached copy is an error. A `file:` mirror's index is read directly each run. Offline (`--cached`), no index request is made: the cached copy, or an error. A run fully covered by the snapshot makes no index request.
- **Index table**: `02packages.details.txt.gz` is parsed once into a sorted tab-separated text table (`02packages.details.txt.table`) under `$CARAVAN_CACHE_DIR/sources/<escaped-mirror-url>/` and memory-mapped (`Mmap`) on later runs. Lookups are local, which removes cpanm's per-module cpanmetadb round trips.
- **Strict ownership (`Lookup::Owner`)**: Configured indexes are searched in order, default last. A public CPAN mirror in the list keeps its place. The first index listing a module owns it at every version: a version it can't satisfy fails, naming the index, and never falls through to a later index. One exception: when the default is public CPAN, an unpinned module a public index owns can still take an older release from CPAN's history. An unreachable index or a broken `02packages` line for the module (`PackagesIndex::lookup_checked`) is an error, not absence; the lookahead fetches nothing for such a module and the task's own lookup reports it. An index with no usable release at all (`PackagesIndex::has_release`) is a failed download.
- **Public vs private default**: A public CPAN default (`indexes::public_cpan`) keeps `cpanmetadb` and MetaCPAN for version history and dev releases. Its archives come from a named public default first, then the built-in chain (`www.cpan.org`, `cpan.metacpan.org`, BackPAN), deduplicated. A non-public default (`IndexSet::replaces_cpan`) runs mirror-only with no public metadata lookups: no history, no dev releases, no CHECKSUMS dates.
- **Private isn't automatic.** With a private index ahead of a public default, a name the private index doesn't list still reaches `cpanmetadb` and MetaCPAN. That is accepted, and `-i`'s help says so. To keep names private, make the private index the default.
- **Archives follow the owner (`Dist::exclusive`)**: A listed or pinned index, public or not, serves its own archives and gets no lookup service's host and no `www.cpan.org` fallback. A pinned module, or one a non-public index owns, takes a build from the artifact repository only if it's of the archive its index lists, takes no developer release from MetaCPAN, and takes no older release from elsewhere for the cooldown. A snapshot's archive, whose index isn't recorded, is tried on the searched indexes in order, then on the default's chain.
- **Update and unversioned packages**: When a module's index entry has no version, `caravan update` uses a versioned package of the same release instead. For a pinned module it's looked up on the pinned index and pinned to it for the run (`App::update_pins`), so public CPAN's dist of the same name doesn't answer for it.
- **Latest must be readable**: For the main CLI's "latest" (`caravan list --outdated`, `caravan update`), an index that can't be read is an error, not "nothing newer".
- **Multi-index integrity**: With several indexes a pathname alone doesn't say where an archive came from. When any index besides the default is configured (`IndexSet::has_others`), `--frozen` requires `cpanfile.snapshot.sha256` with an entry for every archive (`Engine::require_hashes`), checked when the archive is fetched, before any of its code runs. In that case `Engine::check_cached_builds` / `passes_lock` also verifies existing artifacts against the lock before putting them on `PERL5LIB`. A build that fails is rebuilt from a checked download and stays rejected for the run, by directory and import stamp (`Engine::rejected`), so the archive its rebuild fetches can't vouch for the old build. Refusals report `engine::REFUSED`, not a failed download. `CARAVAN_NO_INTEGRITY=1` disables this. Otherwise the project's check after the install compares the hashes.
- **Default (no configured indexes)**: Uses `cpanmetadb`, MetaCPAN, and `02packages` (`cpan.metacpan.org`, or `www.cpan.org` for `caravan lib install`) best-effort, with no owners and no early build checks.
- **Aliases** have no index policy of their own: a mirror option becomes `-i` or `--default-index` on the translated command (see [Front ends and intentional differences](#front-ends-and-intentional-differences)), and `CARAVAN_INDEX`, `CARAVAN_DEFAULT_INDEX` and `caravan.toml` apply as they do to that command.
- Index URLs in traces and diagnostics have passwords and query values masked (`log::redact_uri`).

### Source policy

`sources.rs` says which services a run may contact. Every lookup goes through it. The mode is process-wide and `sources::restrict` only ever makes it stricter.

| Service | Normal | Mirror-only | Offline |
|---|---|---|---|
| Project / configured index (`02packages`, archives) | yes | yes | `vendor/cache` only |
| Public CPAN `02packages` and archives | yes | no | no |
| `cpanmetadb` / MetaCPAN lookups | yes | no | no |
| Release data (dates, history, `--dev`) | yes | public CPAN mirror only | no |
| CPANSA advisory feeds | yes | yes | cached copy only |
| GitHub API (`relocatable-perl`) | yes | yes | no |

- **Modes**: Mirror-only is a default index that replaces public CPAN. Offline is `caravan install --cached`, whose index is `vendor/cache`, and `caravan package --cached`, which copies from the download cache and fetches nothing.
- Release data under mirror-only stays allowed when every mirror is public CPAN, whose names are public anyway. A DarkPAN's releases go undated.
- Advisory feeds and the perl release list are allowed under mirror-only because they name no package.
- Direct `git` and `url` requirements are outside the index model.

### One resolver (`Picker`)

`resolve/picker.rs` holds the ordered source list for both the project walk (`Picker::build`) and the engine's per-dist lookups (`Picker::release`). A source answers with a build when it has one, else with a release. A project install makes one Picker and gives it to both, and Pickers share the indexes they load, so a mirror's `02packages` is parsed once a run.

The order with no index plan (no index configured):
1. The run's own picks
2. Explicit dev releases
3. Snapshot pins
4. `cpanfile` `dist` / `url` / `git` sources
5. Modules deferred to the engine (under a cooldown it picks by date, since a build in the repository may be too new)
6. Artifact repository
7. Explicit targets (URL, path, git)
8. Index lookups (pin index, preferred mirror, `cpanmetadb`, MetaCPAN, mirrors' `02packages`)

The main CLI (with an index plan) moves dev releases and the artifact repository after explicit targets: a snapshot pin, the cpanfile's own source and an index pin come before a developer release, which is never looked for under `--frozen`.

- **MetaCPAN** is asked only when an exact or ranged version needs a release that isn't the latest, and for `Foo@1.23`. An exact `== V` can select a developer release; an ordinary range can't. The main CLI says so once per module when a run brings one into the snapshot (not with `-q`).
- **Cascade (`Picker::cascade`)**: In a project install with a snapshot, outside `--frozen`, an index's answer that doesn't satisfy the requirement is passed over for the next source's, also when the answer came from the pins' index (the snapshot).
- `Picker` also owns cooldown filtering, the perl ceiling, and the latest-release queries (`Picker::latest_index`, `Picker::latest`, `Picker::newest`, `Picker::has_release`).

### What a new requirement resolves to

- With a `cpanfile.snapshot`, a requirement the pinned dist satisfies resolves to that dist with no network lookup.
- In an install (not `--frozen`), a requirement new to the snapshot (all of them, without a snapshot) resolves to the index's version exactly: the project mirror's if there is one, else CPAN's. It doesn't take another satisfying build from the artifact repository.
- A cpanfile `dist => 'AUTHOR/Dist-1.0.tar.gz'` pins the module to that archive and that author's release, even when the repository has a newer build that satisfies the version. Without an author it pins the dist name and version.
- A requirement that core satisfies stays with core on the first install too, so the snapshot doesn't depend on whether core lags CPAN.
- `caravan update` with no arguments keeps on core what the snapshot doesn't pin and keeps updating what's pinned from CPAN. `caravan update Time::Local` takes CPAN's release.
- `caravan update` stays within the cpanfile's ranges.

### Core modules and cross-perl snapshots

- **One core rule (`CoreList::count`, `perl::core_count`)**: `Engine::have` and the project resolver (`App::core`) both go by it. For self-contained libs and projects, a module counts as core at the version in the core list (the `requires 'perl'` floor, or the running perl's `Module::CoreList`), provided its file actually exists in perl's core lib. A list that covers the running perl leaves out the extensions it was built without (in `Config`'s `known_extensions` but not its `extensions`: DB_File without Berkeley DB, Win32 on Unix) and their submodules, which `Module::CoreList` names anyway. With no list (`caravan lib install` into the site library or `-l DIR`) it counts at the version installed there. Deprecated core modules never count as satisfied by core, so snapshots pin them from CPAN.
- **One process, one version**: When core meets a runtime requirement but another dist needed a newer release of that module, the runtime closure follows the graph's build.
- **Cross-perl floor**: When `cpanfile` declares `requires 'perl', R`, a module counts as core only if every stable perl from `R` up (including the running perl) has it in core, at the lowest of their versions. So the snapshot also pins what older or newer perls lack, and the engine is handed the same list.
- **Newer core over an older pin**: Resolution stays against the floor (`requires 'perl'`, else the running perl), so `requires 'Carp', '1.50'` with `requires 'perl', '5.024'` pins CPAN's Carp-1.50 on any perl. A pin stays in the snapshot while it's reached, whatever the running perl's core has: without `requires 'perl'`, a pin core satisfies is kept too (`Resolver::keep_pins`), as the snapshot may have been made on an older perl. At install, the snapshot's dists whose every package is in the running perl's core at the pinned version or newer, with its file on the project's isolated `@INC` (a minimal OS perl can lack a module its CoreList names), are candidates (`App::core_substitutes`). The walk leaves a module to core when its snapshot dist is one and core's version meets what's asked so far (`Resolver::subst`, `on_core`); a dist whose core versions a final merged requirement rules out (`< 1.52`) is dropped from the candidates and the pass runs again, so the state is the last pass's. Such a dist isn't built (the engine's dependency checks count it met: `Engine::set_core_substitutes`, under `--frozen` too), isn't on `@INC` or in `local/`, and `caravan list` marks it (`Carp (1.54, core; cpanfile.snapshot pins Carp-1.50)`). When core is newer than the pin, the install says `Using core Carp 1.54 (perl 5.44.0) in place of the pinned Carp-1.50`; at the same version it says nothing. `caravan update`, plain or naming it, updates such a pin like any other, so the same update writes the same snapshot on every perl: when the lookup asks for another release, the dist is taken out of the candidates and re-picked against the floor (`App::repick`); without `requires 'perl'`, the new release is built though core satisfies the update's minimum (`Resolver::repin`, and the engine's core list without it), and the install then leaves it to core if core is newer. A pin the lookup leaves as it is stays with core, and its archive isn't fetched. Writing the snapshot keeps the reached pins left to core, and what they require (`keep_core_pins`). A pin this run added is left to core by a walk over the snapshot as written (`core_regraph`). `hidden_inc` keeps a vendor dir holding a module core by the floor or by the running perl. `ENV_VERSION` 3 makes older environments install again (4: after core lists stopped counting extensions the perl was built without). A requirement nothing on the floor satisfies, where a later perl's core does, fails naming that perl (`perl::first_core_satisfying`): `raise the cpanfile's requires 'perl' to '5.026'`.
- **Cross-OS snapshots**: The snapshot is a union of pins with no markers. An install ignores an entry it doesn't reach. Writing the snapshot keeps old entries another OS or perl needs: those reached from the requirements the old snapshot recorded for the dists the new one still pins. Old and new dists are matched by distribution name, so a renamed or split dist carries nothing. At the same release, the dist keeps both machines' recorded requirements. At another release, it keeps the old release's requirements on modules the new build doesn't require at all (IO-Socket-SSL-2.100 keeps 2.099's on Mozilla::CA), but never one on `perl`, so a release that lowers it still passes the `requires 'perl'` check. A carried requirement on a module this machine requires (its builds, their tests with `lock-test-deps`, or the cpanfile here, evaluated only for such a module) and doesn't pin keeps nothing, so a pin this run left to core doesn't come back. Neither is one carried that the new snapshot's pin doesn't satisfy. The kept entries never add a second release of a dist the new snapshot has, and the snapshot is checked for one release per dist after they're added. When unreached old entries exist, the `cpanfile` is also evaluated under the other `$^O` values among `darwin`, `linux` and `MSWin32` (`CpanFile::load_for_os`), and those requirements (runtime, test, develop, every feature) reach old entries too. An OS whose evaluation dies is skipped. A requirement this machine resolved itself keeps nothing: an old entry it left out is now core's. With no OS markers, a pin another OS needs can't be told from a stale one, so stale pins stay until `caravan prune` (`App::cmd_prune`): an install at the snapshot's versions, as `caravan install` does, whose snapshot merges none of the old snapshot's recorded requirements, follows none of them from the dists this run resolved, and keeps no test orphans. It still keeps the pins left to this perl's core (`keep_core_pins`) and what the cpanfile's `$^O` branches reach.
- **Perl ceiling**: A release that needs a newer perl than the cpanfile's `requires 'perl'` allows fails the install. The release's own META is the authority on the perl it needs: the fetched archive's META, read before it's configured, or a build's MYMETA (`Picker::check_perl`). MetaCPAN's and cpanmetadb's copies are never asked, and no older release is picked in its place. Every such release in the run is listed at once, with the builds the walk took that need one too (`Engine::perl_too_new`, `App::walk_too_new`). Each entry gives the perl the release needs and the cpanfile line that skips it (`requires 'Foo', '< 2.0';`; an older release may need a newer perl too). A release the cpanfile takes from a `dist`, `url`, git repository or path gets the advice to change that source instead. A git checkout or directory is named by its META. The other way out is to raise `requires 'perl'`. The command exits non-zero and the snapshot isn't written. That holds for `caravan update`, which raises a requirement to the index's newest release (`Picker::newest`, within the cooldown) whatever perl it needs, and for an explicit `Foo@2.0`. The finished snapshot is checked by the same rule before it's written, including the pins it keeps from the old one (core, test and other platforms' pins). Not under `--frozen` or `--cached`. Without `requires 'perl'`, the perl in use decides: a release that needs a newer one fails when it's configured, and the error gives the same line.
- **Dynamic configuration**: Static prereqs come from `META`; when `dynamic_config` is true or `META` is missing, `MYMETA` after configure is authoritative and the scheduler grows the dependency DAG dynamically.

### Release cooldown

`cooldown.rs` holds back releases newer than `cooldown` (`--cooldown TIME`, `CARAVAN_COOLDOWN`, or `caravan.toml` `install.cooldown`). It doesn't apply to an exact `==` requirement or a snapshot pin.
- **Dates** come from MetaCPAN (cached) with a fallback to PAUSE's `CHECKSUMS` on `www.cpan.org` (`cooldown::checksums_date`, `parse_checksums`, fetched once per author directory per run, `mtime` treated as end of UTC day, cached with MetaCPAN's dates). A fresh upload is in `02packages` and on the mirrors before MetaCPAN's API has it, which is why there is a fallback.
- **Missing from `CHECKSUMS` means old.** A file `CHECKSUMS` doesn't list is taken as deleted from CPAN and BackPAN-only (`cooldown::NOT_NEW`); it isn't held back and nothing is cached for it. PAUSE writes `CHECKSUMS` at upload, before it indexes. The accepted risk is an upload that reaches `02packages` before its `CHECKSUMS` entry, which would pass as old.
- **Unreadable means too new.** When the date source can't be read (`www.cpan.org` unreachable, a 404, not a `CHECKSUMS` file), a public CPAN release with no known date counts as too new.
- **Public CPAN is a fixed host list** (`indexes::public_cpan_host`: `www.cpan.org`, `cpan.org`, `cpan.perl.org`, `backpan.perl.org`, `cpan.cpantesters.org`, and `metacpan.org` hosts). Any other mirror, regional ones included, is treated like a DarkPAN: an undated release is used, and a dated one is still held back.
- **Layers**: The duration and the exemptions resolve independently (`cooldown::resolve`). `CARAVAN_COOLDOWN=` (set but empty) is unset; `CARAVAN_COOLDOWN=0` turns a lower layer's cooldown off. An exemption list a layer sets replaces the lower ones' and never merges; an empty list clears them. A bad value fails at startup, and a value a higher layer overrides is never looked at.
- **Exemptions** (`--cooldown-exempt`, `CARAVAN_COOLDOWN_EXEMPT`, `install.cooldown-exempt`) match a package name, or the dist name of the release that provides it, exactly (`cooldown::Policy::applies`). Where the dist isn't known yet (the lookahead) only the package name counts. A name with whitespace is rejected.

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
  2. `discover-first`: configure steps, which uncover the rest of the graph. With `long-first`, a long C build competes here too, even with `discover-first` off.
  3. `xs-first`: builds compiling C code, the longest steps
  4. Everything else

  Within a level, `chain-first` picks the step with the longest estimated chain of unfinished dependents (using running step means with priors of 250 / 300 / 1000 ms for configure / pure-Perl build / C build); ties break by arrival order.

  A C build's estimate is at least 1 ms per KB of its C sources (`.c`, `.xs`, `.cc`, `.cpp`, outside `blib`, `t` and `.git`; `c_source_kb`), the rate measured on an Apple M4 building the top 1,000 dists of the CPAN river one at a time. There, 12 of 773 builds took 3 s or more, and together they took 78% of the build time. With `long-first`, if a C build's sources alone come to 3 s at that rate (3 MB, `LONG_BUILD_MS`), the build competes at the `discover-first` level, by rank, instead of waiting for every configure step: DBD-SQLite's 10 MB `sqlite3.c` is a chain of its own. The threshold goes by size, not by the run's mean, because one slow build would raise the mean for every C build. Caravan measures only a dist that `compiles_c` counts as C. It walks 6 directory levels. With `long-first` off, nothing is measured and C builds are estimated by the mean, as before.

  While a long build runs, it competes for the CPU with every step that starts meanwhile, and that slows it down: DBD-SQLite's build took 18 s during a MojoMojo install on an Apple M4, against 9.7 s alone. Lowering the other steps' priority with `nice` changes nothing on macOS, and keeping build slots free doesn't help either. What helps is the QoS class. A process can't raise its QoS above the default, so Caravan lowers the other steps' instead. With `efficiency-cores`, on a Mac whose second kind of core is efficiency cores (`hw.perflevel1.name`), Caravan starts every other step at utility QoS while a long build runs (`Engine::makes_way`; `runner::run` puts `/usr/sbin/taskpolicy -c utility` in front of the command, and the QoS carries over to whatever the command starts). macOS then runs those steps mostly on the efficiency cores, and the long build, at the default QoS, mostly has the performance cores. DBD-SQLite's build took 11 s, and MojoMojo installed about 14% faster (21.2 s against 24.7 s with both off). If the step's environment has a `DYLD_` variable, Caravan leaves its QoS alone, because macOS drops those variables when it starts `taskpolicy`. On a Mac without efficiency cores, such as an M5 Max, utility steps only run slower (MojoMojo took 30% longer), so Caravan leaves the QoS alone there. With `long-first` off, no build is long, so `efficiency-cores` does nothing either.
- **Early starts & dependency splitting**: `static-early` starts a dist's build and runtime dependencies at unpack when `dynamic_config: 0`, since MYMETA can't change them. `split-deps` starts the build as soon as build dependencies finish, while runtime-only dependencies continue in parallel; the task waits for them before its artifact is saved, fails when one fails, and retries a failed build once they're there. Both apply only to parallel installs into the artifact repository with tests off.
- **Cycles and failures**: `reaches()` detects edges that would close a cycle, of any phase, and marks them satisfied ("Already tried"); the dependency check afterwards decides. A failing dist fails its dependents ("Bailing out") while unrelated branches finish. With `-j1`, dependencies install sequentially in `cpanm` order.
- **Signals**: `runner::forward_signal` catches `SIGINT`, `SIGTERM`, and `SIGHUP`, sets `runner::interrupted` (suppressing further event output via `event::unless_interrupted`), clears any live status line, runs registered cleanup (`runner::undo_on_signal`, e.g., restoring `cpanfile` on `caravan add`), sends `SIGTERM` to the child process groups, flushes buffered `build.log` blocks if it can take the locks without waiting, and re-raises the signal.
- **Tests that guard the scheduler**: cycles (`tests/cpm/t/31_circular_dep.t`, `tests/caravan/t/global_merge_inflight.t`), a failing dist failing exactly its dependents (`tests/cpm/t/36_fail.t`, `tests/cpanm/t/bailout.t`, `tests/caravan/t/build_failure.t`), timeouts (`28_timeout.t`, `configure_timeout.t`), the thread count (`thread_budget.t`), parallel make (`parallel_make.t`), configure ordering (`config_deps.t`, `22_toolchain.t`), MYMETA dropping a META requirement (`mymeta.t`, `features.t`), a build that needs an undeclared runtime requirement (`build_needs_runtime.t`), and the build lock and import (`build_lock.t`, `import_staging_dir.t`, `rollout_replaced_artifact.t`, `rollout_installs_nothing.t`).

### Build shortcuts (`CARAVAN_DISABLE`)

`CARAVAN_DISABLE` (or `caravan.toml` `install.disable`) accepts `all` or a comma-separated list of build shortcuts to turn off, to isolate build issues. The names and what each turns off are in one table, `reference::DISABLE`, which `caravan-env(7)`, `caravan-toml(5)` and the website's command reference list. If a name isn't in it, `Settings::disable` warns and goes on without it. A unit test checks that the code asks `Settings::disabled` only for names in the table, and for all of them.

`mm-perl` (`engine/steps.rs`): a `Makefile.PL` runs with `PERL=<perl>` first in `PERL_MM_OPT`, the perl's `$^X` as detection recorded it, so MakeMaker's `find_perl` doesn't run a shell and that perl again to check it (`tests/caravan/t/mm_perl.t`). The Makefile's `PERL` is the same either way. MakeMaker splits `PERL_MM_OPT` as a shell would, so Caravan leaves it out when the path has whitespace, a quote or a backslash (so on Windows): an unbalanced quote would make MakeMaker drop the whole variable. A `PERL=` later in `PERL_MM_OPT` or in `configure_args` wins.

`mm-make` (`engine/steps.rs`): a `Makefile.PL` runs with `MAKE=gmake` or `MAKE=gnumake` in its environment. MakeMaker recognizes GNU make by either name. If the make is called `make`, MakeMaker runs `make -v` through a shell for each kind of make it asks about, usually twice for a dist (`tests/caravan/t/mm_make.t`). The Makefile then says `MAKE = gmake` instead of `MAKE = make`, its only difference, and its `$(MAKE)` lines run that name. So Caravan uses a name only if it's on the step's `PATH`, which has the perl's directory first, and prints exactly what the `make` there prints for `-v`. It checks that once per run, or again if a dist's `PATH` has other makes. Debian and Ubuntu have `gmake`, and macOS has `gnumake`. Homebrew's `gmake` is a newer version than macOS's `make`, so Caravan goes on to `gnumake`. If neither name fits, or Caravan builds with a make that isn't called `make` (perl's `$Config{make}`), it sets nothing. If you set `MAKE`, or a distroprefs file sets it for the step, Caravan leaves it as it is. The make, test and install steps, and a `Build.PL`, don't get it.

## Project workflow

### Projects and multiple cpanfiles

Main CLI project commands search upward from the working directory for `cpanfile`, stopping at a `.git` directory or file (`$HOME/cpanfile` counts only when invoked in `$HOME`). Mutating commands run from the project root; `exec` and `run` keep the working directory. Outside a project they say so (exit 2) and point to `caravan init`, `caravan lib install` and `caravan tool install` (`main::enter_project`).

- **Nested projects**: `caravan init` below a project's root refuses without `--force`, because the nested cpanfile would shadow the root's. `caravan perl pin` writes the root's `.perl-version`.
- **`--cpanfile FILE`** selects another cpanfile on every project command (`caravan carmel` and `caravan carton` pass `PERL_CARMEL_CPANFILE` and `PERL_CARTON_CPANFILE` on as it; nothing else reads those variables). A relative path is from the invocation directory, and the file's directory is the project root. Its snapshot is `FILE.snapshot` (+ `.sha256`), and its state lives in `.caravan/projects/<id>/` (the root `cpanfile` uses `.caravan/`), where `<id>` is its path from the root with `%` and `/` escaped. `exec` reads only its own file's `env.json` and never falls back to another's.
- **Shared per root**: All cpanfiles of one root share `.caravan/lock`, `vendor/cache` and the one `local/`. All these paths come from `project_state::project()`.
- **Scripts**: `caravan run --cpanfile FILE --with X` adds X to FILE's project. `--cpanfile` on the command line with `--script` is an error.
- **`caravan add` outside a project** initializes one in an empty directory or a Git root (not `$HOME`, not with `--cpanfile`), and removes what it created on failure or a signal.
- **Vendor cache location (`App::vendor_cache`)**: beside the cpanfile for the main CLI, from any subdirectory; beside the install path for Carton, so it follows `PERL_CARTON_PATH`; the working directory's for Carmel.

### `cpanfile` and editing

`cpanfile.rs` evaluates `cpanfile` in `perl` using an embedded pure-Perl shim implementing `Module::CPANfile`'s DSL (including `dist`, `mirror`, `url`, `git`, `ref`, `configure_args`, `env`, `osname`, `feature`), writing JSON to a saved stdout while redirecting user output to stderr. `tests/cpanfile-diff` checks the shim against `Module::CPANfile`.

- **Exact semantics**: The code is evaluated as `Module::CPANfile` does it: errors name the cpanfile and its line, a module declared twice keeps the last declaration, and the evaluation failed when `$@` is set, whatever it returned.
- **One evaluation**: Each `cpanfile` is cached per `(real path, mtime, size, perl dev/ino)`. Perl selection and the install read the same evaluation; `add` and `remove` drop it when they rewrite the file. `exec` and `run` don't evaluate it while `env.json` is current.
- **Regular files only**: `--cpanfile` must name a regular file (`project_state::set_named`). One that isn't (a pipe from process substitution) is refused, because the snapshot sits beside the `cpanfile`; that holds for `caravan cpanm --installdeps . --cpanfile FILE` and module-less `caravan cpm install --cpanfile FILE` too, which are `caravan install --cpanfile FILE`.
- **Relative sources**: Relative `file:` URLs and `mirror`s resolve against the `cpanfile`'s real directory (`CpanFile::absolute_mirrors`), so a symlinked cpanfile finds files next to its target. `--mirror` on a command line stays relative to the working directory.

`caravan add`, `caravan remove`, and `caravan audit --fix` locate declarations via the shim's `--lines` mode (`cpanfile::declaration_lines`): perl says which line declares what, not a Rust reading of Perl.

- **What is edited**: Only a plain literal single-line statement (a keyword, a quoted module, an optional version, `key => 'value'` options, `;`, an optional comment). Anything else is refused with `cpanfile:LINE` and left to be changed by hand.
- **`add`** rewrites the declaration in effect for the chosen phase, outside any feature, keeping its keyword and comment. A new one goes after the last plain top-level line of its phase, or into the top-level `on 'P' => sub {` block, else a new block is appended. `--test`, `--develop`, `--build`, `--configure` or `--phase P` choose the phase.
- **`remove`** deletes every line declaring the module's `requires`, `recommends` and `suggests`, in every phase, feature and evaluated OS branch.
- **Checked before writing**: Options, versions and sources are all validated first; a module given twice or a range `CPAN::Meta::Requirements` can't read is an error. `caravan add` validates module names against the indexes (`Picker::has_release`); an index that can't be read isn't a miss. `cpanfile_edit::verify` evaluates the old and new text and requires that the requirements changed exactly as asked and nothing else did (other modules, options, features, mirrors).
- **Restored on failure**: If the install after the edit fails, or a signal ends Caravan, the cpanfile is restored. The signal handler writes the old bytes back with plain system calls.
- **Local sources** given to `add` are read from the invocation directory and written relative to the cpanfile. `caravan add` writes `file:` URLs encoded.

### Targets (`target.rs`)

The main CLI's commands that take a target (`caravan lib install`, `caravan lib look`, `caravan add`) read each argument on its own, by its spelling, into `target::Target`: a module (`Foo`, `Foo@1.2`, `'Foo>=1,<2'`), a source (`target::Source`), or `Foo@SOURCE`. A source is a path written as one (`.`, `..`, `./`, `../`, `/`, `~/`, and `.\`, `..\`, `\`, `~\`, `C:\` on Windows; a directory or an archive by what's there; `~` is `platform::home`, an error when no home is known), `dist:AUTHOR/FILE`, `git+URL[#REF]`, or a bare http(s) URL that isn't a repository's: one whose path ends in `.git`, or has `.git@REF`, is an error naming `git+URL.git#REF`, since it would download a web page. `git+URL.git@REF` is an error too, naming `#REF`. `Foo@` splits at the first `@`: a digit (or `v` and a digit) after it is a version, anything else a source. Nothing else is guessed, and the filesystem is read only to check a source or word an error, never to decide what an argument is (cpanm's `resolve_name` takes any argument naming an existing file as a local archive, before trying it as a PAUSE path or a module): `lib` is the pragma with a `lib/` here, and `AUTHOR/X.tar.gz` is the same error (suggesting `./` and `dist:`) whether or not that file exists. `=` binds nothing (`Foo=X` is an error naming `Foo@X` or `'Foo==X'`), and another tool's spelling (`file:`, `url+`, `git://`, `.git@ref`) is an error naming Caravan's. A module may also be written as perl names its file, `Foo/Bar.pm` (`Foo::Bar`; `target::module_file`): a relative argument, not path-shaped, whose parts before `.pm` are all package-name parts, with an `@` version or source after it. The disk isn't read for it. cpanm (`run`, before `resolve_name`) turns every argument ending in `.pm` (any case) into a module, so `lib/Foo/Bar.pm` becomes `lib::Foo::Bar`. Caravan makes `lib/Foo/Bar.pm` and path-shaped `….pm` an error naming `Foo::Bar`. `caravan add` requires the module name; `caravan lib` takes a source alone too. `DIST` is the one place `dist:`'s spelling is set.

The aliases keep their tools' spellings (cpanm's paths and archives that exist, `URL.git@REF`, PAUSE paths, `Foo~RANGE`, cpm's `Foo@dev`), read by `target::legacy` into the same types at the alias boundary. The engine's `Target` carries the `Source`, and `Picker::target` takes it as it is: no string is classified downstream. A named source (`Foo@SOURCE`, or a cpanfile `url`/`dist`/`git` pin in a main-CLI project) that doesn't seem to have its module is a warning, "warning: SOURCE doesn't seem to provide Foo (it provides ...)", and the install, add or look carries on (`Engine::named_check`). It has the module when META's `provides` (else the packages found) lists it, or its `.pm` is in `lib/` or the top directory whatever the indexing metadata says (a partial `provides`, a `no_index` package). A built dist is checked by its artifact's provides and `blib/` files. A dist that may make the module in its build (a `.pm.PL`, or no `lib/`) is checked after the build, against its `blib/`. Each name for the same source is checked against what that build has, whichever task builds it (`named_wait`): every task that unpacks a source, or uses its prebuilt, in a run with a named source records what it has, named or not, and one checked after its build that doesn't get one is checked by what it had before (`named_unbuilt`). A URL is CPAN-shaped (a release by PAUSE path) only when what follows `authors/id/` is a valid PAUSE path; otherwise it's a plain archive URL, on the command line and in a cpanfile's `url =>`. `ftp://` is refused when it's read: the downloader speaks only http(s).

### `cpanfile.snapshot` and integrity

`snapshot.rs` reads and writes Carton/Carmel format (`# carton snapshot format: version 1.0`) with sorted distributions, provides, and requirements, and no unknown keys: Carton's parser throws on an unknown per-dist key. A snapshot pin is its PAUSE pathname, author included: a snapshot's dist is reused only from a build of that pathname.

- **Git pins**: Recorded in `pathname`, the one place Carton takes any text, as `git+URL?ref=REF#COMMIT` (or `git+URL#COMMIT` for the default branch), with credentials masked. Carton and Carmel read such a snapshot and write it back unchanged; neither can install a git dist from it.
- **Finding the commit (`App::resolve_git_pins`)**: The snapshot's commit is used when it was recorded for the cpanfile's URL and ref. Otherwise `git ls-remote` answers without cloning: a peeled tag before a branch, HEAD with no ref. A ref that is a full commit ID is taken as it is. A ref `ls-remote` can't name, or an unreachable repository, is left to the clone, which reports the commit it checked out.
- **Building**: The engine fetches the single commit (`git fetch --depth 1 origin COMMIT`, falling back to a full clone). The build is keyed by the commit, so refs that name the same commit share a build.
- **Updating**: `caravan update` refreshes every git source's commit; `caravan update Module` only that module's or its dist's. A changed commit is a change in the summary and in `caravan diff` even at the same version.
- **`--frozen`** takes the snapshot's commit. One recorded for another URL or ref than the cpanfile's is an error. An entry with no commit builds what the ref names now, with a warning, and the next ordinary install records it.
- **Outside a project**: A git target of `caravan lib install` (and so of `caravan cpanm` and `caravan cpm`) has no snapshot; it clones and checks out the ref.
- **Integrity (`cpanfile.snapshot.sha256`)**: Sorted `<sha256>  <pathname>` lines written beside the snapshot by default (`CARAVAN_NO_INTEGRITY=1` disables it). Each build records its archive's hash in `install.json`. The ordinary fetch path checks a download against the lock before unpacking; the lookahead can unpack earlier, and the task that uses the archive checks its hash before configuring or building it. An artifact built from other bytes than the lock fails the install before any state is published. An artifact without a recorded hash gets it from its own mirrors' cached archive. Under `--frozen`, a build from another pathname than the snapshot's is refused when the lock has a hash for the snapshot's archive. Non-PAUSE and git dists have no `.sha256` entry (git uses its commit ID).
- **CHECKSUMS, before a hash is first recorded (`pause.rs`)**: An archive from public CPAN (`indexes::public_cpan`) with no entry in `cpanfile.snapshot.sha256` is compared with its author directory's `CHECKSUMS` on `www.cpan.org` when it's downloaded, before it's unpacked. An archive with an entry is checked against the lock alone, so `--frozen` asks for no `CHECKSUMS`. `caravan lib install` has no lock and doesn't check. The rules follow CPAN.pm's:

  | | Default | `verify-pause-signatures = true` |
  |---|---|---|
  | Listed with another sha256 | error | error |
  | Not listed, or no `CHECKSUMS` to be had | installs | error |
  | Not signed by a PAUSE key built in | ignored | error |

  - **The default** finds a damaged download, a bad mirror or a wrong archive in the cache. It proves nothing against a server that forges both files. It mustn't get in the way: `www.cpan.org` gets one try with short timeouts, and isn't asked again in a run where it can't be reached. CPAN.pm warns and asks about an unlisted archive, and about a `CHECKSUMS` for another directory; Caravan has no prompts and says nothing.
  - **`verify-pause-signatures = true`** is CPAN.pm's `check_sigs`, and stricter. `check_sigs` takes any key `gpg` can fetch, and lets an unlisted archive through: then an older signed `CHECKSUMS` hides the entry that a forged archive doesn't match. It's opt-in because it stops installs after PAUSE changes its key, until Caravan is updated, and for releases deleted from CPAN (about a third of the pins in old Carton snapshots).
  - **Signature**: One v4 RSA signature of a text document (SHA-512 or SHA-256), checked with `ring`, which `rustls` already uses. SHA-1 is accepted only by the three keys PAUSE signed SHA-1 with (2021 to 2023): directories that haven't changed since still have those signatures. Only the signed text is parsed, and every entry's `cpan_path` must be the directory asked for, so an author can't serve their own signed `CHECKSUMS` in another's place.
  - **Keys (`pause_keys.rs`)**: PAUSE makes a new signing subkey each summer, and a directory keeps the signature of the year it last changed in, so every subkey since 2021 is built in. PAUSE may use a new one within days. **When the daily `pause-keys` workflow fails, add the new subkey and release.** It runs `ci/pause-keys`, which compares the list with the keyserver, PAUSE's "About PAUSE" page, CPAN.pm's newest `PAUSE<year>.pub` and the `CHECKSUMS` files of the latest uploads.
  - **Builds made before** (with `verify-pause-signatures = true`): One that another project or `caravan lib install` made is checked before a build can load it (`Engine::passes_signature`), and built again from a checked download if it fails. If the resolver finds every module already built, the engine has nothing to build, and a build that fails ends the install with its directory named (`App::check_signatures`). By default these builds aren't compared with `CHECKSUMS`. `install.json`'s `cpan_archive` says the archive came from public CPAN. A build without it (an older Caravan's, or from a mirror) is checked if the project has no private source.
  - **`vendor/cache`**: Its archives don't say where they came from. With `verify-pause-signatures = true`, they're checked as builds are: before their hash is recorded, but after they're built.
  - **Cache**: `CHECKSUMS` files are kept, and the signature is checked at every read. If the kept copy lists the archive with its hash, there's no request. Otherwise it's asked for again with a conditional GET, once per run. `--cached` uses the kept copy only.
  - **`caravan audit`** checks every entry of `cpanfile.snapshot.sha256` with `verify-pause-signatures = true`, and exits 1 if one fails. What can't be reached is listed as not checked, and so is a failure when the project has a private source, as the archive may be from there. `--json` has the results under `archives`. `audit --fix` looks at advisories only.
  - **Limits of the signature**: `02packages`, cpanmetadb and MetaCPAN's answers aren't signed. A compromised index can still steer a resolve to an *older*, validly signed release; `caravan audit` reports the known-vulnerable ones. A malicious upload by a real PAUSE account is signed like any other; the cooldown is for that.

### Distroprefs

`distroprefs.rs` reads CPAN.pm's build recipes: every `*.yml` under the project's `vendor/prefs`, then under the directories in `CARAVAN_DISTROPREFS` / `caravan.toml` `install.distroprefs`, sorted by path. Per-user recipes such as `~/.cpan/prefs` are read only when named there, so a project builds the same on every machine. Only a project install reads `vendor/prefs` (`caravan cpanm --installdeps .` and module-less `caravan cpm install` included): never `caravan lib` (nor the aliases' module installs), scripts, or tools.

- **Matching**: The first document whose `match` fits applies: the release's PAUSE path, its main module, this perl's path and `%Config`, `%ENV`, and the `not_` forms. It's looked up from the PAUSE path, before the release is fetched.
- **Actions**: `pl.args`, `pl`/`make`/`test`/`install` `env` and `args`, an echo-only `test.commandline` to skip tests, `disabled`, `depends` (added to configure prereqs and `MYMETA.json`), and local `patches` applied with `patch -N -t` (`--fuzz=3` with GNU patch), stdin from `/dev/null`, under a 60s timeout. The cpanfile's `configure_args` and `env` win over a recipe's. Anything else (`expect`, other `commandline`s, `cpanconfig`, `goto`, `features`) is reported once per document and ignored.
- **Build identity**: `distroprefs::build_key` hashes the cpanfile's build options with the recipe's fingerprint: what Caravan does with it and each patch's contents. The resolver computes the same key for each candidate artifact, so a plain build isn't used where a recipe applies, and an edited recipe or patch builds again. Only a recipe that changes the build turns static install off and adds a key; one with only ignored actions leaves the build plain.
- **Not in the snapshot**: Recipes are the user's. A teammate without them builds the plain release.
- **Unparseable YAML** fails the snapshot-writing commands before anything resolves (`Prefs::check`), and warns elsewhere, as CPAN.pm does.

### Security advisories, `--outdated --dev`, and `test-deps`

- **Advisories (`audit.rs`)**: Fetches the CPAN Security Group release file and live feed concurrently (conditional GET with `.validators`) into `$CARAVAN_CACHE_DIR/audit/`. Live feed entries override release file entries (inheriting `fixed_versions` when affected ranges match). `caravan audit`, `update`, and `list --outdated` refresh both; `caravan diff` and `audit --offline` read the cache only.
- **When it runs**: Installs don't audit. `CARAVAN_NO_AUDIT=1` disables the checks `update`, `list --outdated` and `diff` make; an explicit `caravan audit` still runs. `caravan audit` exits 1 on an open advisory, and so does `audit --fix` while one stays open.
- **`audit --fix`** stays within the cpanfile's ranges and the cooldown. `--force` widens the declaration when the cpanfile alone keeps the fix out. Acknowledged advisories get no fix.
- **Acknowledged advisories**: `caravan.toml` `[[audit.ignore]]` entries (`id`, `reason`, optional UTC date `until`) are filtered centrally in `App::advisory_data` / `Data::affecting`, so every command agrees. An entry without an id or a reason, with an unknown key, with an `until` that isn't a calendar date, or with an id given twice is an error. An acknowledgement expires at the start of `until` (`today >= until`): a day early, not a day late. Unused IDs warn unless a feed was unreadable. `caravan audit` says how many it left out, and `--json` lists them under `acknowledged`. There is no flag or variable for this: it's committed and reviewed.
- **`caravan list --outdated --dev`**: Queries MetaCPAN (`cooldown::dev_releases`, 50 dists per batch) for developer releases newer than both the pinned and latest stable versions. Informational only (does not set exit 1). The cooldown doesn't hide one, but one within the cooldown says so with the `--cooldown-exempt` hint. When release data is refused or MetaCPAN doesn't answer, `--dev` says it can't check and the rest of the output stays.
- **`caravan test-deps`**: Runs the dependencies' own suites against the project's versions, in parallel (`-j`), with `PERL5OPT=-MCaravan::Isolate`; the shell's `PERL5OPT` isn't passed on. The suites are those of the selected features' requirements and what they need to configure, build or run (`dependency_closure`). What only the tests need is resolved for the run, with the snapshot's versions as constraints it can't change (`App::test_lock`), and `cpanfile.snapshot` isn't written. The extra modules are on `@INC` only for the tests. A suite that prints nothing for `test-timeout` seconds is stopped (`--timeout` for one run). Each suite runs in a disposable copy of its artifact and has its own log, and the command fails if any suite fails.

### Pinned test requirements (`lock-test-deps`)

`[install] lock-test-deps = true` in `caravan.toml` makes the snapshot cover what the dependencies' tests need, so `caravan test-deps` runs against a locked set. It's off by default: most projects never run their dependencies' suites, and the pins cost resolution, builds and snapshot churn.

- **The walk has a second stage** (`Resolver::queue_test_requirements`). The first is the walk as it always was: the cpanfile's requirements and what they need to configure, build and run, in the same order. When its queue is empty, each dist it reached has its MYMETA test requirements merged into what's wanted, as edges with the test phase, and the walk goes on over those and what they need. The test requirements of dists reached only in the second stage aren't followed: the pins are for the dependencies' suites, not for the suites of their test modules.
- **One version of a module.** A test requirement is merged like any other. It can raise a pick the first stage made (the module is picked again in another pass), and one that can't hold with another requirement is the usual conflict error, naming whose tests ask. That's what running the suites against the project's versions needs.
- **A core module a test requirement takes from CPAN** (A runs with core's `M`, its tests need a newer one) serves A too, so it's a dependency, and its own test requirements count. The walk is made again with the requirement in from the start (`Resolver::resolve`, `test_from`), which reaches the dist in the first stage; otherwise the next install, finding it pinned, would reach it first and only then pin what its tests need.
- **Nothing in the snapshot marks a test-only entry.** It's an ordinary entry with its configure, build and runtime requirements, so Carton and Carmel read the file as before; they'd install the extra dists. Test-only is derived: the entries the walk reaches only through test edges (`ResolvedGraph::dependency_closure` leaves them out). No entry records a test edge.
- **They stay off `@INC`.** env.json, `Caravan/Setup.pm` and `local/` follow runtime edges from the cpanfile's requirements, so a dependency's build-only and test-only modules aren't there. `caravan test-deps` puts them on `@INC` for the suites.
- **Only the cpanfile's requirements are roots** when the test edges are walked (`Resolver::own_roots`). `caravan update` adds minimums for other modules to the root requirements; those narrow the module where the walk reaches it. As roots they'd make a test-only module a dependency for that run, and pin its own test requirements.
- **`--frozen`**: `caravan install --frozen` doesn't walk test requirements, so a deploy doesn't build the test-only modules. `caravan test-deps --frozen` does, building what's pinned, and fails on a test requirement that has no pin (`"Foo (required by Bar-1.0's tests) isn't in cpanfile.snapshot..."`).
- **`caravan test-deps`** with the setting on installs first when the project is out of date (`project_state::install_if_stale`, as `caravan run`), then walks the snapshot and the builds with test edges (`App::pinned_test_graph`). A missing pin or build runs an install, which adds it.
- **Other OSes** (`App::keep_test_orphans`). A dist's test requirements can depend on the OS, so a snapshot written on Linux can pin test-only modules a macOS install never reaches, and with no test edge recorded, `keep_other_platform_pins` can't reach them either. The old snapshot's orphans are kept instead: entries nothing reaches from what the cpanfile requires on any OS (as it was before the edit too, for `caravan add` and `caravan remove`), following recorded requirements. An orphan stays, with what it requires, unless this run pinned it or the new snapshot has another release of one of its modules. A full `caravan update` keeps them too. `caravan prune` keeps none, which is how stale ones leave; the other OS adds its own again on its next install. With `lock-test-deps`, a removed dependency's test-only pins stay until then, whether `caravan remove` or a hand edit took it out of the cpanfile.
- **State**: env.json records `lock_test_deps`, and a change makes the install out of date (`Stale::LockTestDeps`): `caravan run` and `caravan test-deps` install first, `caravan exec` says so. Turned off, the next non-frozen install writes what it walked, which has no test-only entries.

### `exec`, `run`, `@INC` isolation, and scripts

- **Environment (`project/exec.rs`)**: `install` writes `.caravan/env.json` (`project_state::ENV_VERSION = 2`) with artifact `inc`/`path` dirs, `perl.requires`, `features` and `features_from`, `pure_perl`, and `Perl::hidden_inc`. `caravan exec` sets `PERL5LIB` and `PATH` from it. The shell's `PERL5LIB` is dropped unless `CARAVAN_KEEP_PERL5LIB=1`; the shell's `PERL5OPT` stays, ahead of Caravan's, because it holds per-run switches such as `-d` or `-MDevel::Cover`.
- **Isolation**: `PERL5OPT` gets `-I<runtime> -MCaravan::Isolate` (the runtime goes first on `PERL5LIB` instead when its path has whitespace). `Caravan::Isolate` takes the site dirs and vendor dirs off `@INC`. A vendor dir stays when it holds a core module that no other kept dir has; its other modules are then visible too. When the command is a perl, Caravan also puts `-MCaravan::Isolate` first on its command line, so `perl -MFoo` can't load Foo from `site_perl`. Under taint (`-T`/`-t`), perl ignores `PERL5OPT` and `PERL5LIB`, so Caravan passes `-I` flags directly. Paths containing `:` are refused before building (`engine::lib_paths_fit`) or running.
- **Limits of isolation**: A perl the program starts itself (`$^X -MFoo`) gets only `PERL5OPT`, so its own `-M` runs before `Caravan::Isolate` (its `require`s are isolated). `-d:Foo` loads `Devel::Foo` before any `-M`. A `#! -T` script the kernel starts directly (`caravan exec ./script`) gets none of Caravan's switches; `caravan run script` handles it.
- **`caravan run` vs `caravan exec`**: `caravan exec` never installs or accesses the network; it warns if `env.json` is stale. `caravan run` checks `env.json` (cpanfile/snapshot hashes, perl version/archname, artifact presence, `ENV_VERSION`, inherited features/pure-perl) and auto-installs on mismatch before running, with the snapshot's versions and the last feature selection. `caravan run --frozen` is `install --frozen`.
- **Dispatch**: `caravan run` sends a script (`.pl`, `.t`, or a perl `#!`) and perl switches (`-e`, `-MFoo`) to the project's perl. Anything else runs as with `exec`.
- **Features**: `env.json` records `features_from`: `explicit` (`--feature`, `--all-features`, `--no-features`), `CARAVAN_FEATURES`, `caravan.toml` or `default`. `add`, `update`, `prune` and `run` keep an explicit selection and recompute an inherited one; a plain `caravan install` chooses again. An `env.json` without the field counts a non-empty selection as explicit.
- **plenv shim bypass**: Without a pin, when `perl` on `PATH` is a `plenv` shim, `caravan exec` and `caravan run` (`Runner::plenv_bin`, `perl::plenv_choice`) resolve the version as `plenv` does (`PLENV_VERSION`, then version files from `PLENV_DIR` and `$PWD` upward, then the global version), place its `bin` dir immediately ahead of the shims on `PATH`, and export `PLENV_VERSION`. Entries ahead of the shims keep their place, and the choice holds when the command changes directory. Caravan runs no plenv hooks. It falls back to the shim for `system`, missing versions, `exec`/`which` hooks, an ambiguous `PLENV_DIR`, or `CARAVAN_DISABLE=plenv-shim`. `caravan carton exec` and `caravan carmel exec` are `caravan exec`, so they bypass it too.
- **Inline scripts (`script.rs`)**: A script with a `=begin cpanfile` ... `=end cpanfile` POD block (or `--script`, for `#!/usr/bin/env -S caravan run --script`) gets its own environment in `$CARAVAN_HOME/scripts/<hash>/`, in a project or not. The hash covers its cpanfile text and the perl (`CARAVAN_PERL` as set, else the `PATH` perl's path, version and archname). The block's relative sources resolve beside the script, so the same block in two directories is two environments. The environment keeps its snapshot until `--refresh`. Outside a project, or with `--script`, a script without a block gets core modules only. `--auto` (`scan.rs`) adds a guess from the script's `use` lines at the start of a line, so the environment's cpanfile, and its hash, change with the guess. It drops modules core has (and perl's own lib has the file), modules in `lib/` or `use lib` paths, and modules the block or `--with` names. Indented uses, `require`, POD, heredoc bodies and text after `__END__` or `__DATA__` don't count. Any module name counts, lowercase too, when what follows it reads as perl (`;`, a version, an import list, a bareword before `=>`, `,` or `(`), so a line of text in a multi-line string doesn't. `-M`/`-m` modules and the `use` statements in `-e`/`-E` code count too. `--dry-run` prints the guess on stdout and stops, and with `--write` prints the block as `--write` would leave it. When the block or `--with` already names modules, the notice says the guess is beyond them. `--write` puts the guess into the first block (the one `inline_block` reads) and doesn't run the script.
- **`--with` in a project**: Without a block or `--script`, `caravan run --with SPEC` makes one environment of the project's modules and the extras. It uses the project's perl, `caravan.toml`, distroprefs, feature selection and pure-Perl mode, and starts from a copy of the project's snapshot with every versioned package constrained to `== version` (`Ctx::locked`). The hash also covers the project's snapshot.
  - **Held dists**: The pins hold each project dist to its release (`Locked::held`: package to dist name, dist name to release). A package the project holds is its dist's to provide: another dist's copy doesn't count when the resolver checks a release against what's wanted (`Resolver::accepts`). So Types-Serialiser, which declares `JSON::PP::Boolean 1.01` in `Types/Serialiser.pm`, isn't ruled out by JSON-PP-4.19's `JSON::PP::Boolean == 4.19`, and the reverse. That exemption is for a release's other packages only: for a held package itself, only a project dist is the pick, in every source (`Source::Picked` too), so a freshly built extra that declares it doesn't take it over. The resolver also takes no other release of a held dist (`Resolver::usable`). A package two project dists provide isn't pinned.
  - **Layer check**: `script::check_layer` then verifies that every project dist is there at the same release, that no extra's build has a `.pm` file a project build has (`Artifact::module_files`, the builds found from the two `env.json` `inc` lists; a shared package name in separate files is fine). A dist on neither `inc` (only built with, or of a feature left out) hides nothing and is skipped; only a build on `inc` whose file list can't be read falls back to the package name. Known limits, as before: only packages both declare lead to comparing files, so a `.pm` an extra ships without declaring its package isn't caught; XS objects (`auto/`), executables and case-insensitive file systems aren't compared. The check also verifies that the perl version and archname match, and that every build on the project's `@INC` is on the environment's.
  - **Messages**: A conflict that includes a snapshot pin ends with the hint to `caravan add` (`Held::hint`, from the resolver's conflicts and the missing-module explanation); other failures don't. `--with perl>=V` is checked against the perl Caravan names to the install, as the extra's requirement, before installing (`check_with_perl`).
  - Nothing is written into the project, and there is no override: `caravan add` puts a module in the project.
- **`--with` targets**: `--with` reads its argument with `target::parse_add_as` (with `module_file`), as `caravan add` does: a module, a version or range, `Foo/Bar.pm`, or `Foo@SOURCE` (`./dir`, an archive, `dist:`, `git+URL#REF`, an http(s) URL). A source goes on the generated cpanfile line as `url`, `dist` or `git`/`ref`. A local path is made absolute against the caller's directory (parent canonicalized) and written as a `file://` URL, since the environment's cpanfile is elsewhere. The script block's compact specs stay modules only (`spec_line`).

### `caravan lib` and `caravan tool`

- **`caravan lib` (`libs.rs`, `lib_install.rs`)**: Manages modules outside projects in the site library, `-l DIR`, or `-L DIR` using `Perl::find_unpinned` (`--perl`, `CARAVAN_PERL` or `PATH`'s; no `.perl-version`, no `cpanfile`). `-l` and the site library count what's on the perl's `@INC` as installed; `-L` counts only the directory and core. It strips `PERL5LIB`, `PERL_MM_OPT`, `PERL_MB_OPT`, and `PERL_LOCAL_LIB_ROOT` before running, refuses unwritable site libs (no `~/perl5` fallback), refuses rolled-out `.caravan-rollout`/`.carmel` dirs, and refuses running under `sudo` with another user's `~/.caravan`. An upgrade removes the install record it replaced. `uninstall` never touches dependencies. Tests use `CARAVAN_TEST_SITE_DIR` to avoid touching real site libraries.
- **`caravan tool` (`tool.rs`)**: Installs a distribution's own executables (`Artifact::executables`, not its dependencies') into a bin dir (`$CARAVAN_TOOL_BIN_DIR` > `$CARAVAN_HOME/bin` when `CARAVAN_HOME` is set > `$XDG_BIN_HOME` > `~/.local/bin`) as `# caravan-tool: <Dist>` POSIX sh launchers pointing to a hidden project in `$CARAVAN_HOME/tools/<Dist>/` (with `tool.json` and `.perl-version`). A dist without executables is refused.
  - **Perl**: A tool keeps the perl it was installed with (`Perl::find_unpinned`, never a project's pin). Upgrades stay on it unless `--perl` rebinds them. `tool list` flags a missing perl or launcher.
  - **Launchers** run a perl script with the recorded perl and `-MCaravan::Setup`, keeping a shebang's taint switch, and exec a non-perl script with the tool's perl first on `PATH`. They strip `PERL5LIB`, `CARAVAN_HIDE_INC`, and `Caravan::Isolate` from `PERL5OPT` so tools work inside `caravan exec`. Caravan never replaces or removes a file without its marker for that dist unless `--force`.
  - **Staging**: Install and upgrade build in `tools/.new-<pid>` and swap directories before writing launchers, so a failed build leaves the old tool working.
  - **Upgrades**: One Caravan process builds one environment, so `caravan tool upgrade` with several tools runs a child `caravan` per tool.

## Perls

`perl::MIN_PERL` is `5.012`. `Perl::check_minimum` refuses an older perl wherever a target perl is chosen; `caravan perl list` still shows one, marked too old. Before 5.12, `@INC` placed core ahead of `site_perl`, so upgraded dual-life modules overwrote core and could not be isolated by `Caravan::Isolate`.

Support policy: 5.24 and newer is supported and run in CI (`perl::SUPPORTED_PERL`). 5.12 to 5.22 is expected to work, without CI; installing one warns. The supported minimum follows the toolchain's ten-year rule and is raised deliberately, at most once a year.

- **`caravan perl install [VERSION]`**: Downloads prebuilt `relocatable-perl` archives (Linux and macOS, amd64 and arm64) into `$CARAVAN_HOME/perls/<release>`. It verifies GitHub's published SHA-256 digest. A release without one is trusted on first use, recorded in `perls/known-sha256.json`; `--no-verify` accepts a changed first-use digest, but a mismatch with a published digest always fails. The GitHub release list is cached for 1 hour in `$CARAVAN_CACHE_DIR/perls-releases.json` (a stale cache is used if GitHub is unreachable). A matching perl Caravan already manages is returned without fetching the list, unless `--reinstall` or `latest` is given.
- **Versions**: `relocatable-perl` tags have four parts (`5.44.0.1`). A request is a prefix at component boundaries, so `5.44` takes the newest build of the newest 5.44. Managed perls win ties. A release candidate is picked only by its full name. A managed perl's pin is written as its three-part version.
- **`caravan perl list` / `find`**: Discovers managed perls, `plenv` (`~/.plenv/versions`), `perlbrew` (`~/perl5/perlbrew/perls`), and `PATH` perl (`Perl::detect_cached`). `perls::list_note` flags perls below `MIN_PERL` and release candidates. `find` never downloads.
- **Pins**: Selected by `--perl` > `CARAVAN_PERL` > nearest `.perl-version`. A pin is `system`, a version, an installed perl's name, or a path to a perl; anything else is refused. A version resolves (`perls::find_pinned`) to Caravan's, plenv's or perlbrew's perl, else to the `PATH` perl (a plenv shim resolved) when its version is exactly the pin's: a full `5.42.3`, never `5.42` or a release candidate, so CI's actions-setup-perl perl or a Docker image's `/usr/local/bin/perl` serves a plenv-style pin without a download. When relocatable-perl has no build of the version, the error (`perls::NoRelease`) names the nearest build (same minor version, else the newest older, else the oldest newer) and suggests pinning it or `CARAVAN_PERL=system`. `exec` and `run` (and so `carton exec` and `carmel exec`) check pins via `perls::check_pin`: they never download a missing pinned perl and never fall back to the `PATH` perl (`run` checks before its automatic install). `caravan install` (and so the aliases' project installs) downloads missing pinned versions unless `CARAVAN_NO_PERL_DOWNLOAD` is set, which also skips the release-list request; `caravan perl install` still works. Module installs (`caravan lib install`, and `caravan cpanm` and `caravan cpm install` with modules) ignore pins.
- **`requires 'perl'`**: Project perl selection (`Perl::find`) checks that the chosen perl satisfies `cpanfile`'s `requires 'perl'`, for every project command (`caravan cpanm --installdeps .` and module-less `caravan cpm install` included). A full version that isn't installed is checked by its number before it's downloaded. The main CLI's `exec` and `run` check against `env.json`'s recorded requirement (`perls::check_pin_requirement`) without evaluating the cpanfile. `caravan lib` (so the aliases' module installs) and `caravan tool` use `Perl::find_unpinned` and ignore project requirements. Without a pin, an unsatisfied `requires 'perl'` selects the highest compatible installed perl or downloads the newest compatible stable release (skipping RCs and odd-minor dev perls).
- **Decimal versions**: `requires 'perl'` compares as `CPAN::Meta` does, as decimal numbers. `5.36` means `5.360`, so `>= 5.36, < 5.38` matches no 5.36.x. Write `5.036` or `v5.36.0`. Errors carry that hint.

## Settings and precedence

`caravan.toml` (`caravan_toml.rs`) provides committed project defaults for the main CLI's project commands only. It is read from the selected cpanfile's directory alone: no parent directory's is merged, and a `caravan.toml` alone doesn't make a project. `caravan lib` (and so the aliases' module installs), `caravan tool`, and inline scripts ignore it; the aliases' project installs are `caravan install` and read it; the environment `caravan run --with` adds to a project takes the project's. It is TOML, not YAML: YAML's implicit typing turns `5.40` into a number and `no` into false.

**Precedence (`caravan_toml::pick`):** command line > environment (`CARAVAN_*`) > `caravan.toml` > default. Higher-layer lists replace lower-layer lists (an empty value clears); package indexes are the sole exception and merge across layers. Boolean env vars (`caravan_toml::env_bool`): unset/empty = unset, `0` = off, anything else = on.

### `caravan.toml` keys and environment variables

| `caravan.toml` key | Environment variable | Default | Notes |
|---|---|---|---|
| `[install]` `cooldown` | `CARAVAN_COOLDOWN` | unset | Duration (`7d`, `24h`, etc.); `0` disables |
| `[install]` `cooldown-exempt` | `CARAVAN_COOLDOWN_EXEMPT` | empty | Comma-separated module/dist names |
| `[install]` `features` | `CARAVAN_FEATURES` | empty | Main CLI projects only |
| `[install]` `lock-test-deps` | `CARAVAN_LOCK_TEST_DEPS` | `false` | Main CLI projects only: installs pin what the dependencies' tests need. `[install]` `test` and `CARAVAN_TEST` are gone: the key is an error, the variable a warning |
| `[install]` `verify-pause-signatures` | `CARAVAN_VERIFY_PAUSE_SIGNATURES` | `false` | Public CPAN's archives need PAUSE's signature before their hash is recorded |
| `[install]` `distroprefs` | `CARAVAN_DISTROPREFS` | empty | Paths in `caravan.toml` resolve relative to the file |
| `[install]` `disable` | `CARAVAN_DISABLE` | empty | `all` or comma-separated shortcut names |
| `[install]` `show-logs` | `CARAVAN_SHOW_LOGS` | auto | Append build log tails on failure. Auto: when stderr isn't a terminal or the live status line was used |
| `[install]` `configure-timeout` | `CARAVAN_CONFIGURE_TIMEOUT` | `300` | Idle seconds (`Timeouts::default`) |
| `[install]` `build-timeout` | `CARAVAN_BUILD_TIMEOUT` | `3600` | Idle seconds |
| `[install]` `test-timeout` | `CARAVAN_TEST_TIMEOUT` | `1800` | Idle seconds, for `caravan lib install -t` and each suite of `caravan test-deps` (its `--timeout` wins) |
| `[install]` `retries` | `CARAVAN_RETRIES` | `2` | Backoff: 1s, 3s, 9s, 27s, 30s |
| `[install]` `index-max-age` | `CARAVAN_INDEX_MAX_AGE` | `0` | Seconds/duration before re-checking `02packages` |
| `[install]` `pure-perl` | `CARAVAN_PURE_PERL` | `false` | Also honors shell `PUREPERL_ONLY=1` below `CARAVAN_PURE_PERL` |
| `[[index]]` / `[sources]` | `CARAVAN_INDEX` / `CARAVAN_DEFAULT_INDEX` | public CPAN | Merged across layers (`indexes::merge`) |
| `[perl]` `download` | `CARAVAN_NO_PERL_DOWNLOAD` | `true` | Inverted env var |
| `[exec]` `keep-perl5lib` | `CARAVAN_KEEP_PERL5LIB` | `false` | Append shell `PERL5LIB` instead of dropping it |
| `[[audit.ignore]]` | (none — `caravan.toml` only) | empty | `{ id, reason, until? }` |

Unknown keys fail with `path:line`. Keys that weaken security (`no-integrity`, `no-audit`, `audit.disable`, `force`) or execute commands (hooks) are explicitly refused. Per-machine and diagnostic variables (`CARAVAN_HOME`, `CARAVAN_CACHE_DIR`, `CARAVAN_LOG_DIR`, `CARAVAN_TOOL_BIN_DIR`, `CARAVAN_PERL`, `CARAVAN_NO_AUDIT`, `CARAVAN_NO_INTEGRITY`, `CARAVAN_TRACE`, `CARAVAN_EVENTS`, proxies, `SSL_CERT_FILE`, `SSL_CERT_DIR`) stay out of `caravan.toml`.

`Ctx` (`context.rs`) holds resolved project settings per install. Six settings needed below the project layer—`disable`, `perl_download`, `cooldown`, `timeouts`, `retries`, and `index_max_age`—are bundled in `Settings` (`settings.rs`) and handed down through `Options::settings` (non-project callers use `Settings::env()`). `Settings::check` validates the cooldown, retries, index age and timeouts: the environment's at startup, `caravan.toml`'s once it's read. Nothing of a project's `caravan.toml` is process-wide. Distroprefs dirs pass via `Options::prefs_dirs`.

**Limits**: Step timeouts measure idle time without output, so a step that keeps making progress on a busy machine isn't stopped; `0` turns a timeout off. Total runtime is capped at `max(3 * timeout, 3600s)` (`runner::total_for`), sending `SIGTERM` then `SIGKILL` to the process group. The aliases take no timeout flags. The configure default is long because a `Makefile.PL` may compile a library without printing anything. A fetch is retried after a transport error, a body cut short, a 429 or a 5xx (`http::Fail::Retry`). `build.log` retains the first 1 MiB and last 4 MiB of each command's output.

**Diagnostics**:
- `CARAVAN_TRACE=1`: prints per-dist scheduling events (with the estimated time of the chain waiting on a queued step), the most workers busy at once, and resolved setting sources to stderr.
- `CARAVAN_EVENTS=json` (or `json:FILE`): emits one JSON object per event to stdout (or appends to `FILE` while keeping terminal output).
- The other internal variables (test hooks) are in `reference.rs`'s `SETTINGS`, marked `Kind::Internal`.

## Events, renderers, logging, and help

The engine doesn't print. It emits typed `event::Event` values through `log::Job` (`Resolved { module, dist, pathname, uri }`, `Working`, `Started(Step)`, `Ended`, `Failed`, `UsingArtifact`, `WaitingForBuild`, `Finished`, `Message`, plus typed lookup events `Resolving`, `ResolveFailed`, `Satisfied`). Post-engine lines (`Installed`, `Summary`, `RolledOut`, `Failures`) go through `event::report(ev)`, outside any job (job 0), and don't enter `build.log`.

- **Build logs (`log.rs`)**: Always written in `cpanm` text format, whatever the renderer. Each run has a `build.log`: after the header, `Engine::run_header` logs redacted settings and relevant env vars (`log::env_for_log`, stripping URL credentials and secret-like values), then every job's events, the run's timeline. Each source the run builds gets its own log beside it (`<Dist-Ver>.log`, or the directory's name for a directory or git source), named when its fetch or build starts (`Engine::open_dist_log`) and appended to if the run builds that source again. Logs are keyed by source (`dist_log_key`), and each file is made exclusively (`new_log_file`): another source of the same name gets `Foo-2.log`, names are compared in lower case for case-insensitive file systems, and `build.log` is never a dist's. A job keeps only the file's name (`log::DistLogFile`); the scheduler opens it for each of the task's steps and closes it after (`log::DistScope`, a thread-local), so parked tasks hold no file handles. A task that passes a release over for an older one (a newer perl needed) drops the passed-over release's log first. So `Logger::log` and `Logger::stream` (a command's output, `runner.rs`) write into the dist's log, and an event's text goes into both. Under `-j N` no dist's output interleaves with another's. A step's output is kept to its first 1 MiB and last 4 MiB (`runner.rs`). Failure messages (`See … for details`, the project errors' `build log:` line, and the `--show-logs` tail's last line) name the failing dist's log (`Logger::current_path`, `Engine::failed_logs`). No link points at the last run: runs at once would race for it, and a later run would take it from the failure it pointed at. `CARAVAN_LOG_DIR` puts a run's logs in a directory of its own there, for CI to upload.
- **Renderers (`event.rs`)**:
  - `Cpanm`: `-v` (cpanm-style step lines) and `-vv` (the commands' output too), on stderr.
  - `Live`: main CLI on a terminal (`event::live_wanted`), redrawing one stderr status line every 80ms; cleared on `Sink::finish`, `event::above_line`, and signals.
  - `Plain`: main CLI when non-interactive or `-q`.
  - `Json`: `CARAVAN_EVENTS=json`. `job` ties a dist's events together and `ms` is the time since Caravan started.
  - `Silent`: a log no events go to (`caravan test-deps`' per-dist logs).
- **Main CLI output**: Progress and summaries go to stderr; stdout is for what a command was asked for. An install that built nothing and changed nothing says `Up to date`. Up to 10 snapshot changes are listed; past that, only the cpanfile's own requirements and `… and N more` (all with `-v`). A change for a feature the install didn't select is marked. After the summary, `caravan install` (`App::note_optional`) names the modules the root cpanfile's `recommends` and `suggests` lines ask for in the runtime, test and develop phases and the selected features, since it skips them. It leaves out a module the cpanfile also requires, and one that a dependency brought onto `@INC` or this perl's core has at the version asked, and says nothing of the dependencies' recommends. `-q` turns the line off, and it's on stderr with `CARAVAN_EVENTS=json` too.
- **Errors**: Main CLI fatal errors start with one `error: ` line (`main::print_error`); a message's other lines keep their text, and further `error:` lines stay. `main::error_style` lower-cases a fixed list of English openings (a module name never is), and messages are written without a trailing full stop. Custom argument parsers format usage errors via `main::UsageError` (exit 2). `engine::failure_message` omits `--force` hints on configure/build failures in the main CLI and suggests `-f` only on commands that accept it (`Options::force_flag`).
- **Help and man pages (`help.rs`)**: Clap definitions (with doc-only structs in `help.rs` for custom-parsed commands) are the single source for `-h`, `--help`, `caravan help CMD` (opens `man caravan-CMD` on a terminal when installed), `caravan help env` and `caravan help toml` (`caravan-env(7)` and `caravan-toml(5)`, as man pages when installed, else as text from `RefPage::text`), and `caravan generate man DIR` (generating `caravan(1)`, `caravan-CMD(1)`, `caravan-toml(5)`, and `caravan-env(7)` from `reference.rs`). `caravan generate json` prints the same content as JSON, which `site/build.py` renders as the website's command reference. A command's `-h` is at most 25 lines, checked by a unit test; options marked `hide_short_help` appear only in the long help and man pages. Unit tests verify `reference.rs` matches every `CARAVAN_*` var in code, every `caravan_toml.rs` key, and the variables the README names.
- **Alias help**: Each alias has one concise help page (`help::front_end_help`), listing what it translates, and no man page. Every help entry point prints it, exit 0.

## Front ends and intentional differences

`caravan cpanm`, `caravan cpm`, `caravan carton` and `caravan carmel` (or caravan run under those names, through a symlink) are aliases. `alias::translate` rewrites the command line into a main-CLI one before anything else reads it, and `main` runs that as if it had been typed. Output, errors and exit statuses are the main CLI's; there is no front-end mode past `alias.rs`. Each alias's `--help` (`help::front_end_help`) lists what it takes.

Anything an alias doesn't take is refused with exit 2 and a message naming the main-CLI form (`alias::REMOVED`), for example `caravan cpanm: -U isn't supported. Use caravan lib uninstall [-l DIR] MODULE.` An option or command with no entry gets a pointer to the alias's `--help`.

### What each alias translates to

| Alias | Becomes |
|---|---|
| `cpanm [-l DIR \| -L DIR] TARGET...` | `caravan lib install --test [-l DIR \| -L DIR] TARGET...` (`-n` drops `--test`; `-f` adds `--reinstall`, and `-f` when tests run; `-v` is `-vv`, `-q` is `-q`). With no targets and stdin not a terminal, the targets are read from stdin (`cpan-outdated -p \| cpanm`) |
| `cpanm --installdeps .` | `caravan install` (`-L local` adds `--local`; `--cpanfile FILE` and `--with-develop` pass on; `-n` and `--notest` are accepted, and no tests run either way) |
| `cpm install [-L DIR \| -g] MODULE...` | `caravan lib install -L DIR` (`local` by default; `-g`: the site library) |
| `cpm install` (no modules) | `caravan install --local` (`--cpanfile`, `--with-test`, `--with-develop` pass on; `--no-test` is accepted, `--test` refused: `caravan test-deps` runs the suites) |
| `carton install [--deployment]` | `caravan install --local [--frozen]` |
| `carton exec`/`run CMD` | `caravan exec -- CMD` |
| `carton list`, `tree` | `caravan list`, `tree` |
| `carton show MODULE` | `caravan info MODULE` |
| `carton bundle` | `caravan package` |
| `carmel install [--frozen]` | `caravan install [--frozen]` |
| `carmel rollout` | `caravan install --frozen --local --with-test --with-develop` |
| `carmel exec`/`run CMD` | `caravan exec -- CMD` |
| `carmel list`, `tree`, `diff`, `package`, `look MODULE` | the `caravan` command of the same name |
| `carmel show MODULE`, `carmel info MODULE` | `caravan info MODULE` |

Targets are respelled as the main CLI's typed targets: `Foo~1.0` is `Foo>=1.0`, `Foo~'== 1.0'` and `Foo@1.0` are `Foo@1.0`, `./dir` and `file.tar.gz` are local paths, PAUSE paths are `dist:`, and `URL.git@REF` is `git+URL#REF`. The options each alias passes on (`alias::cpanm`, `alias::cpm`, `alias::carton`, `alias::carmel`; any other is refused):

- **cpanm**: `--mirror URL` as `-i URL`; `--mirror-only` and `-M`/`--from URL` make the last mirror `--default-index` (`https://www.cpan.org/` when none is given); `-j`/`--jobs`, `--cooldown` and `--cooldown-exempt` as they are; `--pp`/`--pureperl`/`--pureperl-only` as `--pure-perl`; `--with-feature F` as `--feature F`; `--with-all-features` as `--all-features`. For module installs only: `--perl`, `--dev`, `--with-recommends`, `--with-suggests` (with `--installdeps .`, the last two are refused with how to make them requirements). For `--installdeps .` only: `--with-develop`, `--cpanfile FILE`.
- **cpm install**: `--mirror URL` as `-i URL`; `-w`/`--workers N` as `-j N`; `--cooldown`, `--cooldown-exempt` and `--feature` as they are; `--pp`/`--pureperl`/`--pureperl-only` as `--pure-perl`; `--show-build-log-on-failure` as `--show-logs`. For module installs only: `--perl`, `--test` and `--no-test`. With no modules only: `--cpanfile FILE`, `--with-test`, `--with-develop`. `--mirror-only` is refused (use `--default-index URL`), as is `Foo@dev` (use `--dev`).
- **carton**: `install --deployment` as `--frozen`, `--cpanfile FILE` as it is; `PERL_CARTON_CPANFILE` is `--cpanfile` on every command. `exec` and `run` pass the command on; `list`, `tree` and `bundle` take no arguments, `show` one module (`caravan info`, which answers from the snapshot when the build is missing, as `carton show` reads the snapshot).
- **carmel**: `install` takes `--frozen`, `-v`/`--verbose` and `-q`/`--quiet`; `rollout` takes `-v` and `-q`; `exec` and `run` pass the command on; `list`, `tree`, `diff` and `package` take no arguments, `show`, `info` (both `caravan info`) and `look` one module. `PERL_CARMEL_CPANFILE` is `--cpanfile` on every command.


Refused, with the replacement named: cpanm's `-U`, `--reinstall`, `--look`, `--info`/`--scandeps`/`--showdeps` (`caravan info`, `caravan lib info`), `--sudo`, `--interactive`, `--test-only`, `--save-dists`, build arguments and timeouts, `--mirror-index`/`--cascade-search`/`--metacpan`, `--self-upgrade`; cpm's commands other than `install`, `--mirror-only`, `--resolver`/`--snapshot`, `--target-perl`, `-v`, `--reinstall`, `--use-install-command`, `--dev` and `Foo@dev`, phase options, `-` for stdin; Carton's `update`, `check` (Caravan has no check that installs nothing; `caravan install --frozen` installs), `install --cached` (Carton falls back to CPAN for what `vendor/cache` lacks; Caravan's `--cached` is offline), `fatpack`, `--path`, `--without`, `PERL_CARTON_PATH` and `PERL_CARTON_MIRROR`; Carmel's `update`, `reinstall`, `env`/`export`, `find`, `index`, `inject` and `pin`. `carton update` and `carmel update` would rewrite `cpanfile.snapshot` by Caravan's rules (re-picking pins, core over a pin) rather than the tool's, which an old script wouldn't expect, so they name `caravan update` instead. Options that did nothing upstream (`--prompt`, `--lwp`, `--verify`, cpm's `--prebuilt`, `--retry`, ...) are refused too, with "leave it out".

### Where the old behaviour differed

The front ends used to be reimplementations of each tool with its own wording, exit statuses and files. Running one now does what its main-CLI form does:

- **Output**: the main CLI's status line and summary, not cpanm's `Successfully installed`, Carmel's `--->` lines or cpm's `DONE`; errors start with `error:`. Each dist's log is written as lines arrive, not in cpanm-reporter's per-dist blocks.
- **Exit statuses**: the main CLI's (1 for a failed install, 2 for a usage error), not Carmel's 255 or Carton's.
- **Files**: no `.carmel/MySetup.pm`; `local/` is a main-CLI rollout (`caravan install --local`), and the snapshot gets its `cpanfile.snapshot.sha256`.
- **Resolution**: the main CLI's, with `caravan.toml`, `CARAVAN_INDEX` and `CARAVAN_DEFAULT_INDEX` in effect, and releases too new for the cpanfile's `requires 'perl'` passed over (the front ends went by the running perl).
- **Removed behaviour**: `cpanm -U`'s packlist removal (now `caravan lib uninstall`), `--installdeps` into a lib other than the project's `local/`, cpm's `-g` into an active local::lib, `carton install --path`, Carmel's `run` preloading (`carmel run` is `caravan exec`), `reinstall`, `find`, `index`, `inject` and `pin`.

## Testing

- **Unit tests (`cargo test`)**: Version parsing/comparison, requirement merging, `cpanfile` editing, snapshot round-trips, `02packages` and `META`/`MYMETA` parsing, `distroprefs`, `audit`, `reference.rs` completeness, and short-help line limits.
- **Integration suites (`tests/bin/prove`)**: Five suites—ported `tests/cpanm`, `tests/carmel`, `tests/carton`, `tests/cpm`, and Caravan's own `tests/caravan`—using hermetic local `file://` mini-CPAN fixtures and `Caravan::Test::Web` stand-ins. `CARAVAN_TEST_IMPL=orig` runs the ported suites against the original Perl tools.
- **Differential tests**: `tests/diff/run` compares Caravan against `cpanm` on real CPAN targets; targeted differential scripts check `tests/version-diff`, `tests/meta-diff`, `tests/distname-diff`, `tests/static-version-diff`, `tests/static-build-diff`, `tests/provides-diff`, `tests/cpanfile-diff`, and `tests/audit-diff`.
- **Benchmarks**: `bench/run` measures Caravan's own scenarios.
- **Safety**: Tests unset caller `PERL*`/`CARAVAN*`/proxy variables, install only into temp directories or a marked scratch perl (`tests/.scratch-perl`), and use `CARAVAN_TEST_SITE_DIR` so the host perl's libraries are never modified.
