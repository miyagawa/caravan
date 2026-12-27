# bead — design

bead is a Rust port of cpanm, Carton, Carmel and cpm in one fast binary: "uv for Perl".
It installs CPAN distributions, manages a project's cpanfile and cpanfile.snapshot,
and runs code against the project's pinned dependencies.

Status: phases 1 to 4 done; the five suites pass (cpanm, carmel, carton and cpm, ported, and bead's own). Updated with the user's later decisions below.

## Decisions so far (from the user)

- **Perl at runtime:** any perl on PATH, or `--perl`. bead needs no CPAN modules and no
  cpanm/local::lib/CPAN::Meta installed. It resolves, fetches, unpacks, parses META, sets up
  the lib paths and schedules everything itself. It calls perl only to run `Makefile.PL` /
  `Build.PL`, `make` / `./Build`, and the tests.
- **Zero dependency:** one statically linked binary with no runtime dependencies (no libssl,
  libcurl or perl modules; TLS through rustls). Well-known crates are fine at build time.
- **CLI:** the main CLI (`bead <subcommand>`, uv/npm style) does not have to be
  compatible with cpanm. `bead cpanm`, `bead cpm`, `bead carmel` and `bead carton`
  (or symlinks with those names) take those tools' options.
- **Logs and output** don't have to match the originals. The ported tests check behavior.
- **Scope:** cpanm, Carmel and Carton in full, and a thin cpm shim (`cpm install` and its
  common options; no plugins or alternative resolver/builder engines). Their integration
  tests are ported into tests/ (cpanm, carmel, carton, cpm suites) and all pass;
  bead's own integration tests are the tests/bead suite.
- **Shared builds.** A built distribution is an artifact. Projects share builds in
  the artifact repository, `~/.bead/builds/` by default. `exec` and `run` put the
  project's library directories on `@INC`. `install --local` or `carmel rollout`
  copies the project's modules into `local/` on demand.
- **Perl management** (`bead perl install`, `.perl-version` pin) is done; see "Perls". Every
  perl-specific value is reached through a `Perl` handle (path, version, archname, Config
  values), never a global.
- **Compatibility, a hard requirement:** bead reads and writes **cpanfile** (full
  Module::CPANfile syntax) and **cpanfile.snapshot** (Carton/Carmel format, byte-for-byte where
  the order is defined). A project can switch between bead and carmel (and carton, which reads the same file) in either
  direction without regenerating anything.

## Commands

The main CLI's commands (`bead --help` has the full list and options):

| bead | Perl original | notes |
|---|---|---|
| `init [--perl VER]` | (new) | cpanfile, `.perl-version` pin, `local/` in .gitignore |
| `install` | carmel install | the cpanfile into the artifact repository + cpanfile.snapshot; `--frozen`: exactly the snapshot; `--cached`: from vendor/cache only |
| `install --local` | carmel rollout / carton install | ... and copy the project's runtime modules into `local/` (skipped when unchanged) |
| `install --frozen --local` | carton install --deployment | the snapshot's versions into `local/` for deployment |
| `lib install Foo` / `-l DIR Foo` / `-L DIR Foo` | cpanm Foo / cpanm -l / cpanm -L (uv pip install --system / --target) | modules outside a project: into a perl's site library or a local::lib, from the artifact repository, never the cpanfile (in a project too); `lib list`, `lib uninstall` |
| `tool install App::Ack` / `list` / `upgrade` / `uninstall` | uv tool install, pipx; cpanm App::Ack | a distribution's commands on PATH, each tool a hidden project in `~/.bead/tools/<Dist>/` on the perl it was installed with; launchers in `~/.local/bin` |
| `add Foo Foo@1.2 'Foo>=1.0,<2'` / `remove Foo` | (new, uv style) | edit the cpanfile, then install |
| `update [Foo]` | carton update | newest versions the cpanfile's ranges allow |
| `package` | carmel package / carton bundle | archives, build tools included, into vendor/cache |
| `exec -- cmd` / `run script.pl` | carmel exec / uv run | PERL5LIB/PATH set to the project's resolved artifacts |
| `perl list/install/pin/find/uninstall` | plenv / perlbrew | relocatable-perl builds |

Carmel's `list`, `tree`, `show`, `diff`, `look` and `index` are under `bead carmel`. `bead tree` differs from Carmel's: it walks the resolved graph's edges
(`ResolvedGraph::tree_lines`) from the cpanfile's requirements, each at the top level,
showing each dist once under the first that requires it (a top-level one isn't repeated),
and marks an edge with no runtime phase `[configure]`, `[build]` or `[test]`. `carmel tree`
prints the resolver's walk, where a cpanfile requirement another dist reached first is
only nested. Ranges in the main CLI go right after the module name
(`'Foo>=1.0,<2'`); cpanm's `Foo~RANGE` works in `bead cpanm` and `bead cpm`.

## Architecture

One crate, flat modules in `src/`:

```
main.rs            the main CLI (clap); picks a front end by argv[0] or the first argument
front.rs           Front: which command line a run speaks for, and its wording
options.rs         cpanm's command line, parsed into Options
engine.rs          the installer: resolve, fetch, unpack, configure, build, test, import
engine/sched.rs    its scheduler: tasks on a fixed pool of worker threads
resolve.rs         the project resolver, the requirement merge, the resolved graph and its closures
resolve/picker.rs  the Picker: the ordered sources of builds and releases, the cooldown, the perl ceiling
index.rs           02packages, MetaCPAN, cpanmetadb, snapshot and darkpan lookups
dist.rs            PAUSE paths (CPAN::DistnameInfo); every one is checked (check_pause_path)
http.rs            HTTP(S) (ureq + rustls), conditional GET, file: urls
unpack.rs          tar.gz / tar.bz2 / tar / zip, with path sanitising
runner.rs          build commands with a controlled environment, timeouts and bounded output
static_install.rs  x_static_install builds
store.rs           the artifact repository, local::lib layout, rollout, packlists
perl.rs            the target perl: %Config, @INC, version, a helper process
perls.rs           bead perl: prebuilt perls, .perl-version pins
version.rs         version.pm semantics
requirements.rs    CPAN::Meta::Requirements
meta.rs            META.json / META.yml / MYMETA.*
pmfile.rs          packages and versions in .pm files (Parse::PMFile)
cpanfile.rs        cpanfile evaluation through perl (the shim)
cpanfile_edit.rs   bead add / remove's edits
cpmfile.rs         cpm.yml
snapshot.rs        cpanfile.snapshot
project.rs         a project's operations (App): resolve, build, snapshot, rollout, list, tree, package
project/main_cli.rs  the main CLI's project commands on them: options, the lock, errors, exit codes
carmel.rs          bead carmel: Carmel's command line on them
carton.rs          bead carton: Carton's
cpanm.rs           bead cpanm: cpanm's command line on the engine
cpm.rs             bead cpm
lib_install.rs     installing modules into a lib: bead lib install and cpm's install
libs.rs            bead lib
tool.rs            bead tool
script.rs          bead run for scripts
project_state.rs   whether .bead/ matches the project
bead_toml.rs       bead.toml
settings.rs        disable, perl.download and the cooldown, per install
cooldown.rs        the release cooldown
audit.rs           security advisories
distroprefs.rs     CPAN.pm distroprefs
event.rs, log.rs   events and their renderers, build.log
sync.rs, atomic.rs, trace.rs   concurrency helpers, atomic writes, BEAD_TRACE
runtime/           Perl modules bead installs for exec and builds (Bead::Isolate, Carmel::Setup, ...)
```

### Front ends and what's below them

`front::Front` (Main, Cpanm, Cpm, Carmel, Carton) says which command line a run speaks
for. `main.rs` works it out from argv once and each command line hands it down: the
project operations, the resolver and the engine are told, and don't ask a global which one
is running. Three places below the command lines still do (listed after the table).

| layer | modules | what it knows of the front end |
|---|---|---|
| command lines | `main.rs` (the main CLI), `cpanm.rs`, `cpm.rs`, `carmel.rs`, `carton.rs`, `project/main_cli.rs` | everything that is one tool's: arguments, defaults, messages of its own, the exit-code mapping (each has its own `die` or `fail`) |
| project operations | `project.rs` and `project/*.rs` (`App`, the exec `Runner`); `lib_install.rs` for a lib (by `InstallExtra::lib_dest`: bead lib install's rules or cpm's) | an `App` holds its `Front` and asks it where the tools differ: wording (`prog()`, `Front::full_stop`), and conventions (`.bead/env.json` or `.carmel/MySetup.pm`, the perl ceiling, bead.toml's indexes) |
| resolver | `resolve.rs` | `Resolver::front`, for the wording of its errors |
| engine | `engine.rs`, `resolve/picker.rs`, `store.rs`, ... | nothing by name: `options::Options` carries policy as named fields (`ui`: the main CLI's renderers and wording or a front end's; `no_summary`, `store_install`, `strict_pins_no_dev`, `fetch_failures_explained`). It reports through events and decides no exit code |

`carmel.rs` and `carton.rs` are child modules of `project.rs` (`#[path]`), as
`project/main_cli.rs` is, so that they reach `App`'s private operations; each starts an
`App` with its `Front` and runs its commands. `project::command` is the table of Carmel's
commands, which the main CLI's commands of the same name fall through to.

What still reads process-wide state for the front end, rather than a value handed down:
`store.rs`'s file-clash warning asks `event::cpm::mode()` whether to start with cpm's
`WARN ` or `! `; and two read `front::process` (set once from argv before any work; a
read before that is a bug, and panics in a debug build): `perls.rs`'s progress lines for a perl
download, and `cpanfile.rs`'s hint for a `require` typo. The renderer for cpm
(`event::cpm::mode`) and the main CLI's output level (`event::verbosity`) are process-wide
settings of the same kind. docs/reviews/2026-12-27-engine-cli-coupling.md has the map this
came from and what was left alone.

### Crates

clap (CLI), ureq with rustls (ring) and webpki roots (HTTP, no OpenSSL; http and SOCKS
proxies, the latter through ureq's `socks-proxy` feature and the pure-Rust socks crate;
SSL_CERT_FILE and SSL_CERT_DIR from the environment), rustls-native-certs (the system's
trusted CAs, cpm #249), flate2 with its Rust
backend, bzip2-rs, tar, zip, serde_json, yaml-rust2 (META.yml, distroprefs), toml (bead.toml),
regex (distroprefs patterns), sha2, libc and anyhow. No tokio: the work
is mostly subprocesses and a bounded number of downloads, so plain threads are simpler and fast
enough. Release builds use `x86_64/aarch64-unknown-linux-musl` and macOS targets, statically linked.

A server's certificate is checked against bead's roots (webpki's, plus SSL_CERT_FILE's and
SSL_CERT_DIR's) first; only when none issued it does `http::Verifier` read the platform's
store (rustls-native-certs: the macOS keychains' trust settings, the Windows store, the
Linux bundle `update-ca-certificates` writes) and check it against that, once per run.
Reading the store eagerly cost ~85ms per run on macOS. SSL_CERT_FILE or SSL_CERT_DIR set
replaces the platform's store, as for OpenSSL and curl. rustls-native-certs, not
rustls-platform-verifier: it adds roots to rustls' own verifier rather than handing the
check to the OS, so the check is the same on every platform and the Linux build stays
static (openssl-probe only finds the bundle's path).

## Perl reimplemented in Rust

Where bead does in Rust what a Perl module does for cpanm, Carton, Carmel or cpm. Each one
can drift from the module it copies, so each needs a reason to exist (usually: it's on a hot
path) and a way to check it against the real thing. This doesn't cover the cpanm, Carton
and Carmel logic bead ports (that's the product), only the Perl libraries under it.
**Keep this list current**: add a row when bead takes over something a Perl module did,
remove it when the work goes back to perl.

| bead | reimplements | why in Rust | checked by | notes |
|---|---|---|---|---|
| `static_install.rs` | Module::Build::Tiny 0.053's build (as App::cpm::Builder::Static) for `x_static_install: 1`: pm_to_blib's copying, ExtUtils::Helpers' make_executable (`#!perl` lines) | it's the static install spec; cpm does the same | tests/cpm `25_static_install.t`, tests/diff; `tests/static-build-diff/run` matches MBT's blib (files, +x, contents, man page titles) on all 271 PER-69 static dists | as decided: plain copies in Rust, perl where Rust stops. A dist whose modules use AutoLoader has its lib copied by pm_to_blib in perl (autosplit); man pages go through perl's pod2man. MBT's lib/*.PL and XS steps are left out, as cpm leaves them (PER-110) |
| `audit.rs` | CPAN::Audit's matching (Query::advisories_for, Version::in_range): ANDed ranges, any of the list, fixed_versions excluded, versions as version->parse reads them | `bead audit` reads the advisory feeds itself, with no perl or CPAN::Audit to install | unit tests; `tests/audit-diff/run` matches CPAN::Audit on all 24,970 release versions in the advisory release file (PER-95) | the live feed's `=V` reads as `==V`, as MetaCPAN reads it (CPAN::Audit matches nothing); the snapshot's own version is checked, where CPAN::Audit checks the release versions its data lists, so a release newer than the data is caught by an open range |
| `version.rs` | version.pm (parse, compare) | every resolution step compares versions | tests/version-diff (PER-99) | lenient on purpose: version.pm rejects `1.23-TRIAL`, bead reads 1.23. A component past 2^31-1 is clamped there, as version.pm does (CMR then dies; bead goes on) (PER-108) |
| `requirements.rs` | CPAN::Meta::Requirements (ranges, `==`, `!=`, merging) | same | tests/version-diff (PER-99); `tests/version-diff/strings` matches CMR's requirement strings on 23,784 of 23,804 audit cases (PER-108) | strings as CMR prints them: a tie keeps the new version, `>= 0` dropped from a longer one, dotted versions as ->normal, exclusions in the order given; empty operands are errors. A requirement is kept as its string, so after `0, != X` the `>= 0` is gone: a later `!= 0` prints `!= 0` (CMR: `> 0`) and `< 0` doesn't conflict; the versions accepted are the same. A conflict (`== 1.00` and `>= 2`) is an error for the user's cpanfile or cpm.yml: between a feature and the rest (naming both requirements and their sources), or between phases, as CMR croaks in Module::CPANfile's `prereqs_with` and `merged_requirements`; so is a version that isn't version.pm's LAX form (`1.x`, which `Version::parse` would read as 1). A dist's own META is merged as strictly, where cpanm croaks: phases that can't share a requirement, or an enabled feature that can't merge, fail that dist (`Foo-1.0: conflicting requirements for Bar: runtime requires == 1.0, and build requires >= 2`), and what depends on it fails as a dependent. Only the relationships bead installs from are merged (requires, and recommends or suggests when asked): `conflicts` never are. A META version is cleaned as CPAN::Meta::Converter does (`1.2abc` is 1.2); one still unparsable fails the dist when merged. Of the top 2,000 CPAN river dists' latest releases (42,217 requirements), none has a conflict across phases. Requirements gathered across dists (Carmel's missing set, a snapshot's, a built artifact's) stay lenient (`Requirements::add`): two dists asking for different ranges is the resolver's to report (PER-158) |
| `meta.rs` | CPAN::Meta / CPAN::Meta::Converter (META v1 → v2 prereqs), CPAN::Meta::YAML | read for every dist | unit tests, integration suites; `bead debug yaml` matched CPAN::Meta::YAML on all 3,416 PER-69 META.yml/MYMETA.yml; `tests/meta-diff/run` matches CPAN::Meta->load_file's prereqs and features on 6,827 of the 6,830 PER-69 META/MYMETA files | YAML scalars kept as written, a repeated key keeps the last, the last document counts. The first META/MYMETA file that exists is the one, as in cpanm (PER-109). Prereqs cleaned as Converter does: bad module names dropped, bad versions through its bad_version_hook, v1 spec rules (PER-105). The 3 left are requirement strings (`>= 0, != 1.25`; PER-108). Lenient on purpose: no CPAN::Meta validation (a META with no name or version, or `dynamic_config: false` in YAML, is still used), and a few YAML forms CPAN::Meta::YAML takes (a tab after `key:`, `\x41` escapes) are errors in bead |
| `pmfile.rs` `static_version` | Module::Metadata (`$VERSION` of an installed module) | hundreds of installed-module checks per install | unit tests, tests/static-version-diff | Module::Metadata's package, VERSION-assignment and POD rules; plain literals only, anything else (`version->declare`, `eval`, odd literals) asks Module::Metadata in perl (PER-112) |
| `dist.rs` | CPAN::DistnameInfo (cpanid, filename, dist and version of a PAUSE path) | every index lookup and snapshot entry | unit tests, tests/distname-diff (all of 02packages, PER-106) | distname_info's backtracking regex ported by hand; same archive types as CPAN::DistnameInfo |
| `http.rs` `file_url_path`, `encode_path` | URI 5.34's `URI->new($url)->file` and `URI::file->new($path)` for `file:` urls | a cpanfile's url options, mirrors and downloads go through it; URI isn't core | unit tests (cases checked with URI 5.34) | `%XX` decoded, an invalid escape left as written, `?query`/`#fragment`/`;params` cut; `%2F` and `%00` are errors (URI returns undef). `file://localhost/x` is `/x`; `file://rel` is relative where URI reads a host (see cpanfile). Written urls encode all but letters, digits and `-._~!$&'()*+,=:@/`, as URI::file does |
| `cpmfile.rs` | Module::cpmfile 1.0 (`load`, `effective_requirements`) for `bead cpm`'s cpm.yml | cpm.yml is read once per `bead cpm install`, and YAML is already parsed in Rust for META.yml; Module::cpmfile would need YAML::PP installed | unit tests; tests/cpm `19_cpmfile.t`, `39_final_install.t` | read into the same model as a cpanfile. The known phases and relationships only, versions merged through requirements.rs, a module's later options replacing earlier ones, the stream's first document. Scalars kept as written (YAML::PP reads `1.10` as 1.1; the same version either way); `dev: false` is false. A relative `file:` url is taken from the cpm.yml's directory, as bead does for a cpanfile |
| `cooldown.rs` `parse_checksums` | reading PAUSE's CHECKSUMS (a Perl hash literal, which CPAN.pm evals in a Safe compartment) for each file's `mtime` | the cooldown's fallback date source (PER-238); evaluating a downloaded file in perl is what's avoided | unit tests; parsed real CHECKSUMS from www.cpan.org (all 2,020 entries of a large author directory); tests/bead `cooldown_checksums.t` | quoted strings, bare words and numbers, nested hashes only; anything else gives no dates. The PGP clear-signature around it is skipped, not checked |
| `index.rs` | 02packages and MetaDB readers | simple formats | unit tests, integration suites | |
| `snapshot.rs` | Carton::Snapshot (parser and emitter) | | unit round trip, tests/carton and tests/carmel suites; all 22 real snapshots on this machine round-trip as Carton's parser and emitter do | the emitter follows Carton::Snapshot::Emitter's layout; requirements are read through requirements.rs, as Carton reads them through CMR (`>= 0, != 6.04` becomes `!= 6.04`) |
| `unpack.rs` | Archive::Tar / `tar`, Archive::Zip | no tar binary needed; parallel unpack | unit tests, integration suites, tests/diff | path sanitizing, with a warning in the build log for each entry left out; an archive without a root directory goes in one named after it; `BEAD_DISABLE=par-unpack` |
| `perl.rs` `Layout`, `.bead/Bead/Setup.pm` | local::lib's paths and env; Carmel::Setup | | integration suites | |
| `libs.rs` (`bead lib list` / `uninstall`) | ExtUtils::Packlist (reading a .packlist: a path, then ` key=value` attributes; `relocate_as=` from a -Duserelocatableinc perl wins, resolved against the .packlist's dir; `cpanm -U` reads packlists the same way), ExtUtils::Installed's view of what's installed where, cpanm -U's packlist-based removal | the records are plain files, read once; no perl or extra module needed | unit tests; tests/bead `lib.t` | only the destination's own records (`.meta/*/install.json`, `auto/**/.packlist` under its arch dir), not everything on `@INC` as ExtUtils::Installed lists. Removal checks every path is under the destination first and keeps files another .packlist lists; empty directories left behind are removed up to the destination's own |
| `distroprefs.rs` | CPAN::Distroprefs (finding and matching prefs documents) and CPAN::Distribution's patch step (`_patch_p_parameter`'s -p0/-p1 guess, `patch -N --fuzz=3`, plus `-t` so it never prompts) | bead reads the user's CPAN.pm prefs without CPAN.pm, YAML.pm or a perl to run them in | unit tests; tests/bead `distroprefs.t`, `distroprefs_patch.t` | patterns are Rust regexes (no look-around or backreferences: such a document is reported and skipped). `module` matches the dist's main module (Dist-Name as Dist::Name), not every package in it, so a document is known to apply before the release is fetched. Patches are local files only (CPAN.pm can download a patch named by a CPAN path) |

## Artifact repository

Carmel keeps built distributions in `~/.carmel/<perl-version>-<archname>/builds/<Dist-1.0>/`
and cpm keeps prebuilt ones in `~/.perl-cpm/builds/`. bead does the same, and makes it
the default way of working:

- `~/.bead/builds/<perl-version>-<archname>[-pp]/<CPANID>[@<key>]/<Dist-Version>/` is the
  whole build tree. bead's records are in its `blib/meta/`: install.json (provides with
  versions, resolved requirements, source pathname, build flags) and MYMETA.json (converted
  from MYMETA.yml when the configure wrote only that; an older artifact without the copy is
  read from its MYMETA.yml). `-pp` is the pure-Perl repository (see "Pure-Perl builds"
  below). `@<key>` is a build with
  cpanfile build options (`configure_args`, `env`) or a distroprefs recipe that changes the
  build, the hash `distroprefs::build_key` gives.
  There's no hash of the perl or the XS deps.
- A build that's no PAUSE release (a URL outside `authors/id/`, an archive file, a
  directory, a git repository) has `_<hash>` for its `<CPANID>`: 12 hex digits of the
  SHA-256 of what it's built from (`engine::source_key`: `url:URL`, `file:` or `dir:` and
  the real path, `git:URL@COMMIT`, or `git:URL#REF` for an older bead's git build that has no
  commit), so two sources with one archive name or one dist name and
  version are two builds (PER-150). Its archive's place in the work directory has the same
  prefix. install.json records the key as `source`, which a cpanfile `url` pin matches
  (`Artifact::built_from`; an older build by its `target`). Such a dist is named by its MYMETA when
  it has no META or its archive isn't named for it (GitHub's `v1.0.tar.gz`). An older bead
  put all of these in `_`, as a release with a PAUSE path and no author still is; builds
  there are read as before, and nothing is moved (a project's `.bead/env.json` names the
  paths).
- A directory's build also records `source_fingerprint` (`store::dir_fingerprint`): a hash
  of the directory's file names, sizes and modification times, without what a build
  leaves there (blib, Makefile, MYMETA, pm_to_blib, Build, _build, `*.o`, `*.bs`, the `.c`
  next to a `.xs`), `.git`/`.hg`/`.svn`, `local` and `.bead`. A cpanfile `url` pin takes the
  build only while the directory's fingerprint is the recorded one; otherwise the engine
  builds it again, into the same path (a directory's build is always replaced). A build
  without a fingerprint (an older bead's) counts as changed.
- An archive's build records the archive's `sha256`. For an archive that's no PAUSE release
  the bytes at a URL or a path can change: a cpanfile `url` pin to a file takes the build
  only while the file has that sha256 (`Artifact::source_unchanged`, hashed on each
  install), and a build from a newly downloaded archive replaces the one at its path when
  their sha256 differ (`store::import_replaces`); the same bytes keep the first build. An
  http(s) `url` pin that's built isn't downloaded again by a project install, so a change
  there is seen only when something downloads it (a new artifact repository, the URL as an
  install target). `cpanfile.snapshot.sha256` has no entry for these (no PAUSE path), so
  `--frozen` doesn't check their bytes: it builds a changed file again, and takes the
  result when it's the snapshot's dist name and version.
- Several versions of a dist live side by side. A build is immutable once written, so it can
  be shared by every project that uses that perl.
- **Resolution against the artifacts:** a requirement that an artifact satisfies (by its
  provides) needs no fetch or build. Only missing dists are fetched and built. When the
  snapshot and the artifact repository don't already satisfy the cpanfile, the engine resolves the whole
  project in one pass (the snapshot's pins first, then the index; artifacts it reuses
  count as its choice), and the project's set is what it chose, not whatever else in the
  artifact repository also satisfies a requirement. `bead cpm install -L DIR Foo` uses the same engine, so
  both pick the same versions (PER-52 phase 1).
- **`bead exec cmd`**: run cmd with PERL5LIB = the resolved artifacts' blib/lib + blib/arch
  dirs and PATH = their blib/script dirs, from `.bead/env.json`. Nothing is copied.
  (`bead carmel exec` also offers Carmel::Preload, to load them all up front.)
- **`bead install --local`** (Carmel's rollout, Carton's local/) copies the runtime
  artifacts into the project's `local/` on demand with the perl's ExtUtils::Install (import into the artifact
  repository is what clones files, with clonefile on APFS), and
  **`bead package`** puts the archives of every snapshot entry (another platform's pins
  too; without a snapshot, the resolved artifacts) into vendor/cache for offline installs.
- **Builds against the artifacts:** a dist being built gets its deps' blib dirs in PERL5LIB, not
  an installed tree. That is also what makes the scheduler fast: a dependent can configure
  and build as soon as its deps are *built*. Their tests can still be running, and a dep
  whose tests fail fails its dependents before anything is committed to the artifact repository or rolled
  out.
- The cpanm wrapper keeps real installs (`make install` into -L/-l/site), because that is
  what cpanm users expect. It can still take its builds from the artifact repository.

### Pure-Perl builds (PER-245)

A pure-Perl build (`PUREPERL_ONLY=1` in the PERL_MM_OPT bead sets, `--pureperl-only` in
PERL_MB_OPT) of an XS dist with a fallback is another artifact than its compiled build with
the same name and version, so pure-Perl builds live in `<perl-version>-<archname>-pp/`, laid
out like the default repository. Nothing in install.json says which: the repository does,
and whatever reads builds (the resolver, reuse, `bead list`/`show`/`tree`, the rollout into
`local/`) reads the one the install's setting names (`App::builds_dir`), so the two never
stand in for each other.

- **The main CLI:** `--pure-perl` / `--no-pure-perl` on `install`, `add`, `update` and
  `remove`, BEAD_PURE_PERL, bead.toml's `install.pure-perl`; the shell's PUREPERL_ONLY=1 /
  --pureperl-only counts as `--pure-perl` below BEAD_PURE_PERL (so `BEAD_PURE_PERL=0` turns
  it off) and above bead.toml (`Ctx::pure_perl`: CLI > env.json's explicit choice >
  BEAD_PURE_PERL > shell > bead.toml > off). The summary says `pure-Perl`
  (`Event::Summary::pure_perl`). A script's own environment follows only the shell. A choice
  made on the command line is recorded in `.bead/env.json` (`pure_perl`, `pure_perl_from:
  "explicit"`) and kept by add, update, remove and run, until a plain `bead install`
  chooses again (as an explicit feature selection is). The read commands (list, tree,
  show, find, look, rollout, package, test-deps: `Ctx::as_installed`) read the builds
  env.json records however they were chosen, so `bead show` after `BEAD_PURE_PERL=1 bead
  install` names the build `bead exec` loads. An inherited one follows its source: `project_state::check` reports
  `Stale::PurePerl` when the shell, BEAD_PURE_PERL or bead.toml now says otherwise, so
  `bead run` installs again and `bead exec` warns. The snapshot doesn't record it; it keeps
  its releases, but a dist that declares other prerequisites when configured pure-Perl
  can add or drop a dependency there. `bead run --with` builds its extras as the project's
  env.json records, in an environment named by that too.
- **The check:** after the resolve, every build of the install (built now or reused) is
  checked for a compiled extension, a file in its blib/arch ending in the perl's `dlext`
  (`store::warn_compiled`, from the manifest). A dist with no pure-Perl fallback compiles
  anyway: it installs as it is, and a warning names it and its files, one line per dist
  (not with -q). Its build stays in the `-pp` repository and is said again whenever it's
  reused. The JSON events carry `"pure_perl": true` only when on, so a compiled install's
  are as before.
- **A directory of the user's** (`bead lib install ./Foo`, a cpanfile `dist => path`) is
  built in place, which leaves blib/ there; a pure-Perl build of one is made in a clean
  copy in the work dir instead (`store::clean_source_copy`, without the build's leftovers
  and version control), as a compiled build before it left its extension in blib/arch.
- `bead lib install --pure-perl` (or the shell's variables, which `bead lib` otherwise
  ignores) and `bead tool install --pure-perl` build into the `-pp` repository with the same
  warning; tool.json records `pure_perl`, and `bead tool upgrade` keeps it. Into a lib with
  a compiled install, a module found in the lib's arch directory doesn't count as
  installed (`Options::replace_compiled`; ExtUtils::Install puts a dist's modules there
  only when its blib/arch has something), and after each dist's install the files its
  earlier .packlist listed in the arch directory that this install didn't write are
  removed (`drop_left_behind`), so the compiled copy can't shadow the pure-Perl one. The
  summary says `pure-Perl` (`Event::Installed::pure_perl`).
- **Builds made before the `-pp` repository** with the shell's PUREPERL_ONLY=1 sit in the
  default repository. install.json doesn't say how a build was configured, and its
  blib/arch is as empty as any pure-Perl dist's, so they aren't told apart (only the
  build's own Makefile header or `_build/build_params` would say); `--reinstall` rebuilds
  one.
- **The compatibility front ends** keep their tools' behaviour, no warning: `bead cpanm --pp`
  (real installs, no artifact repository), `bead cpm install --pp`, and the shell's
  PUREPERL_ONLY=1 for cpm, Carmel and Carton, which build into the `-pp` repository.

## Performance plan

Where the time goes, and the order of attack (from the user):

| Lever | Status |
|---|---|
| Cache file downloads (by PAUSE path, per mirror namespace: the public CPAN mirrors share one, any other mirror is keyed by its full base URL, credentials hashed). An archive is cached only once it unpacked and matched its lock; a cached one that fails either is evicted and downloaded again. `bead package` and the lock's hash for an older artifact look only in the namespaces of the dist's own mirrors (its `dist` pin's `mirror`, else the project's), never another mirror's archive at the same path; with none there, `bead package` downloads it from those mirrors in order into that namespace, checked against the lock's hash (`--cached`: no download, an error saying so) | done |
| Parallel downloads and unpacking | done (fetch pool of 16, pure-Rust unpack) |
| Tree-based parallel dependency resolution | done (each dist resolves its deps concurrently) |
| Don't run tests while installing (user: a mis-feature). `bead install` skips them by default (`--test` opts in); the cpanm wrapper keeps cpanm's default | done |
| Skip building (`x_static_install: 1`) and testing (`--no-test`) | done |
| Skip `make install` (artifacts are copied from the artifact repository, not installed) | done |
| Build once into blib and load from there (Carmel/cpm artifacts) | done |

Static install is opt-in, as in cpm and `cpanm --static-install`: only a dist whose META.json
says `x_static_install: 1` has its blib built from `lib/`, `script/` and `share/` without
Build.PL/Makefile.PL or make. Every other dist runs its own build tool. bead used to guess
(install pure-Perl dists with a plain Makefile.PL statically, and skip `make` for Makefiles
that only copy files); a differential test against cpanm on the top 2,000 dists found those
guesses dropping scripts and files, and they gave only 1.3-1.4x on Plack, Moose and
Dist::Zilla, so they were removed (PER-69). bead's speed comes from scheduling instead:
parallel builds and `make -j`, starting a build while its runtime prereqs install, and
copying finished builds from the artifact repository.

With an empty cache and tests enabled, installing Plack took 1:23 with bead and
2:50 with cpanm. Tests accounted for most of the time. A few suites sleep for
15 to 40 seconds while other builds wait for them.

### Testing the dependency set (`bead test-deps`)

`bead test-deps` runs the dependencies' own suites against the project's versions.
It builds any missing test requirements and records their versions in
`cpanfile.snapshot` so later runs can reuse them. `bead install` keeps those
entries while the suites still need them and the versions still fit. A full
`bead update` drops the test-only entries.

The extra modules go on `@INC` only for the tests. As under `bead exec`, the
suites run with `PERL5OPT=-MBead::Isolate`, so site_perl is off `@INC` and a
suite loads only the resolved set and perl's core library; the shell's own
PERL5OPT isn't passed on. Carmel has no test-deps, and neither has `bead carmel`.
Suites run in parallel (`-j`). bead logs each suite separately, prints a summary
and exits with a failure status if any suite fails.

## Resolution

- **Index.** By default bead downloads 02packages.details.txt.gz (about 3 MB) from the
  mirror, and on every run that looks modules up asks it whether the copy is still current
  (`index::mirror_index`; about 18 ms for www.cpan.org's 304, about 130 ms when the index
  changed and is downloaded and its table rebuilt), so a module published a moment ago is
  found, on a private mirror or on CPAN. `Settings::index_max_age` (BEAD_INDEX_MAX_AGE, then
  a project's bead.toml `install.index-max-age`: `30m`, `1h`, a number of seconds; default
  0) reuses a copy checked within that time without a request, for every index; a bad value
  is an error at startup, with the other settings. A copy whose check is dated in the future
  isn't fresh. When the check fails in a way that can pass (`http::Unreachable`: no
  connection, a timeout, a 5xx or 429, after the retries) and there is a copy, the copy is
  used and one warning a run names the index; a 404 or 410 is an error, since the index is
  gone, and so is any failure with no copy. A refused proxy counts as not reached. A download
  is read before it replaces the copy (`Http::mirror_checked`): a 200 that isn't an index
  (a login page, a file cut short) leaves the copy and its validators as they were, and is
  taken as the server not reached. The validators are kept with the url that sent the copy,
  the end of the redirects, without its login, and go back to that url alone; the copy and
  its validators are replaced under a lock on their directory. A redirect with no Location
  to follow, or another 3xx, is an error, never the file. An Offline Picker (--cached) makes no request
  for an index: the copy, or an error. The request sends back the ETag and Last-Modified the server gave for the copy (kept in
  `<file>.validators` next to it; with none, it's fetched whole), not the copy's download
  time, which would miss an index republished with an older mtime, as a private mirror
  synced with `rsync -t` does (PER-167). A 304 touches the validators file, not the copy,
  so the table built from the copy (stamped with its size and mtime) stays good. It parses it once into a compact sorted binary index under
  `~/.bead/index/<mirror-hash>/`, and memory-maps it on later runs. Lookups are then local
  and instant, which removes cpanm's per-module cpanmetadb round trips. `--mirror-only` and
  darkpans work the same way. MetaCPAN is used only when an exact or ranged version needs a
  release that is not the latest (as cpanm 1.7 does), and for `Foo@1.23`. MetaCPAN counts
  developer releases for an exact `== V` (not for ranges), so `Foo@1.23` can be a TRIAL, as
  with cpanm and Carmel; bead's update, add and install say so, once per module, for each
  exact requirement that resolved to one the run brought into the snapshot (new, or another
  release than it pinned), so a no-op install stays quiet ("Foo 1.23 is a developer
  release: using Foo-1.23-TRIAL"; not with -q, and not in the front ends).
- **Requirements** merge per CPAN::Meta::Requirements (>=, <=, ==, !=, <, > and ranges).
  Core modules come from the target perl itself (`Module::CoreList` is not assumed; bead
  asks the perl what is installed in its core/site libs and at what version, then caches it).
- **One core rule (PER-35).** Whether core satisfies a requirement is decided in one place,
  `perl::core_count`, which the engine's "is it there already" check (`Engine::have`,
  behind `check_module` and cpanm's `unsatisfied_deps`) and the project resolver
  (`App::core`) both go by. A module perl's own lib has counts at the version of one core
  list, which the Picker holds (`Picker::core`): `--target-perl`'s perl, the
  `requires 'perl'` floor below, or for any other self-contained lib (every project
  install) this perl's Module::CoreList. With no list (cpanm into this perl) it counts at
  the version installed there. The list gives the version and the file isn't read, but the
  file has to be in perl's lib: a perl packaged without some of its core modules gets them
  from CPAN. A module Module::CoreList marks deprecated never counts: it leaves core in
  a later perl, so it is installed from CPAN and a project's snapshot pins it. A runtime
  requirement core meets, where another dist in the project needed a newer release of that
  module, loads the newer build: the project's runtime closure follows the graph's build, so
  one process sees one version.
- **Snapshot first.** With a cpanfile.snapshot, a requirement that the pinned dist satisfies
  resolves to that dist with no network lookup, as in Carmel.
- **Snapshots across perls (PER-47).** The snapshot stays Carton's format: a union of pins,
  with no markers. Install resolves the cpanfile and takes versions from it, so an entry a
  machine doesn't reach is ignored there. When the cpanfile has `requires 'perl', R`, the
  project's own resolver leaves a module out as core only if every stable perl from R up
  (by the running perl's Module::CoreList) has it in core. It uses the lowest of their
  versions, and the running perl is always among them. So the snapshot also pins what
  older or newer perls lack, and since install uses the same rule, every perl gets the pin.
  The engine is handed the same core list, so it builds those pins in the round that
  needs them; counting the running perl's core, it skipped them and the lock went round again.
  Writing the snapshot keeps the old entries another OS or perl needs: those reached from
  the requirements the old snapshot recorded for the dists still pinned at the same release.
  Such a dist keeps both machines' recorded requirements, so the edges last. When there are
  old entries this run didn't reach (only then), the cpanfile is also evaluated with `$^O`
  set to each of darwin, linux and MSWin32 other than this OS, in one perl, and those
  evaluations' requires (runtime, test, develop, every feature) reach old entries too, so a
  cpanfile that branches on `$^O` keeps another OS's pins. An OS whose evaluation dies is
  skipped. A requirement this machine has as well (the same one, from the same dist or from
  the cpanfile as this OS reads it) keeps nothing: this run resolved it, so an old entry it
  left out is now core's. `bead update Time::Local@1.30` on a perl with Time::Local 1.30
  drops the old 1.31 pin (PER-190).
  A release that needs a newer perl than `requires 'perl'` allows is passed over for an older
  one (PER-35), before it's built. The engine reads the perl a release needs from what it
  already has: the artifact's MYMETA when the release is built, MetaCPAN's answer when it's
  cached, else the archive's META once fetched (before configure). It then takes the newest
  older release that fits the requirement and, by MetaCPAN's release API, the perl (and the
  cooldown, if set), from MetaDB's history as the cooldown does. `bead update` (and an install
  without a snapshot, which raises each module to the latest) asks the same of the latest it
  would raise a module to, with one batched MetaCPAN query for the whole tree. MetaCPAN's
  answers are cached in the download cache (`release-perl-metacpan`, beside the dates), as they
  never change. Not with `--frozen` or `--cached`; offline, or when nothing older is known to
  fit, the release is built and the check after the build decides: the lock puts `< V` on the
  modules it was picked for, and resolves again, until a release fits (that also covers a META
  that doesn't say what MYMETA does). The lock's resolver doesn't take a too-new artifact for a
  module nothing pins either: where its "latest" floor is one, it takes the artifact of the
  newest release that fits, by MetaCPAN, so a too-new build in the artifact repository costs
  no engine round. A range no release of which runs on the perl (by MetaCPAN, every release
  in it) fails before anything is built: "no release of Foo satisfies >= 2.0 and runs on perl
  5.008001, the cpanfile's requires 'perl'; the oldest needs perl 5.010". Where the cpanfile
  pins a too-new release (a pin, `== V`) the snapshot isn't written, and the error says which
  release needs which perl.
  `bead carmel` and `bead carton` apply the same check, with the perl in use as the ceiling
  in place of `requires 'perl'` (PER-134): a deliberate difference from Carmel and Carton,
  which build the newest release and fail. It only turns a failing build into a working one,
  so no working setup changes. The notice reads "Skipping HTML-Tagset-3.24 for
  HTML::Tagset: it needs perl 5.010001, and the perl in use is 5.8.9; using
  HTML-Tagset-3.20", and a range no release of which runs fails before building ("... runs
  on perl 5.8.9, the perl in use: ..."). The snapshot check after the build stays bead's
  own: their builds are per perl, so a too-new artifact can't be among them.
- **One resolver (PER-35).** Which build or release serves a requirement is answered by one
  ordered list of sources, the `Picker` (`resolve/picker.rs`): the run's own picks, a
  module's dev releases, the snapshot's pin, the cpanfile's `dist`/`url`/`git`, the artifact
  repository, a target that names where it is (a URL, a path, a repository), then the
  indexes (the pins' index, a preferred mirror, cpanmetadb, MetaCPAN, each mirror's
  02packages; cpm's `--resolver`s come before these, as cpm's Cascade has them, and `--no-default-resolvers` leaves these out; a project's cpanfile.snapshot is one of cpm's defaults, so it follows `--resolver`'s and isn't read with `--mirror-only` or `--no-default-resolvers`). A source answers with a build when it has one,
  else with a release. The project's walk asks for a build (`Picker::build`); what isn't
  built is missing, and the engine's task for it asks the same Picker for a release
  (`Picker::release`) from its own thread, so lookups run in parallel as builds do. A
  project install makes one Picker and gives it to both. The cooldown and the perl ceiling
  are the Picker's too, and cpanm's `--cascade-search` is a mode of it (`Picker::cascade`:
  an index's answer that doesn't satisfy the requirement is passed over for the next
  source's, and the pins' index isn't the last word). The front end's own questions go to
  the same index sources: which index is the "latest" floor (`Picker::latest_index`), a
  module's latest release (`Picker::latest`, for why one is missing), and the newest
  release that fits (`Picker::newest`: the floor `bead update` raises a module to, under
  the same cooldown decision and the perl ceiling). The App's Pickers share the indexes
  they load, so a mirror's 02packages is parsed once a run. How it got here, step by step, is in
  [RESOLVER.md](RESOLVER.md).
- **Dynamic configuration.** Static prereqs come from META. When `dynamic_config` is true (or
  META is missing), the configure step runs and MYMETA is the truth, the same as cpanm. The
  scheduler cannot know those edges until the dist is configured, so the DAG grows while it runs.

## Parallel scheduling

Each distribution is a job that moves through these states:

```
resolve → fetch → unpack → [configure_requires ready] → configure → (read MYMETA, add edges)
        → [build + runtime requires ready] → build → [test requires ready] → test → stage → done
```

- A dist's install is a task, a chain of steps, and a fixed pool of worker threads runs
  the steps that are ready (`engine/sched.rs`). Configure and build steps share the `-j`
  build slots (default: the number of CPUs) by priority. Fetches have their own limit (16
  at once) and unpacks theirs (2), so they never wait behind builds. A task that waits
  for its dependencies holds no thread; see "Scheduler: measurements and plan" below.
- Fetching starts as soon as a dist is known. Lookahead (`BEAD_DISABLE=lookahead`) also
  resolves the `requires` a dist's META declares as soon as it's unpacked, and downloads
  and unpacks them, and theirs, on 8 I/O threads of their own. Nothing is configured or
  built until a dependency step asks for it, so a dist's fetch is usually done by then.
- A step becomes ready when its dependencies have reached `stage`. Independent dists
  configure, build and test at the same time. The critical path, not the dist count, decides
  the wall time.
- Failure: a failing dist marks its dependents as failed (cpanm's "Bailing out" behavior), and
  unrelated branches carry on. Each job reports typed events (see "Events and renderers"),
  shown cpanm-style, one line per step (or, for the main CLI on a terminal, as one
  status line), with the full log in build.log.
- Cycles (rare, e.g. test-requires loops) are broken as cpanm does: an edge that would close a
  cycle, of any phase, is skipped and counts as satisfied ("Already tried"); the dependency
  check afterwards decides.

### Events and renderers

The engine doesn't print. A job reports what happens as `event::Event`s through its
`log::Job` (which knows the step it's in and its own id), and the job's `log::Logger`
writes each event's text into build.log and hands it to a `Sink`, the renderer:

| event | cpanm's text |
|---|---|
| `Resolved { module, dist, pathname }` | (none) |
| `Working { module }` | `--> Working on Foo` |
| `Started(Step)` / `Ended { step, result }` | `Configuring Foo-1.0 ... OK` (one line at the end; with -v, `... ` at the start) |
| `Failed { step, msg, always, log }` | `Building Foo-1.0 ... FAIL`, `! msg`; `log` is the failed command and its output's tail |
| `UsingArtifact { dir }` | `Using the prebuilt artifact DIR` (-v) |
| `Finished { dist, how }` | `Built Foo-1.0`, `Successfully installed Foo-1.0`, `Using prebuilt Foo-1.0`, ... |
| `Message { level, text }` | everything else, in cpanm's words (diag; chat for -v; detail, such as `==> Found dependencies`, for -v and the main CLI's -v) |

`Step` is fetch, clone, checkout, configure or build (with or without tests). build.log
always gets cpanm's text, whatever the renderer, so a log reads the same in every mode.
`bead cpanm`'s build.log (`Options::cpanm_log`) is also laid out as cpanm-reporter reads
cpanm's: one block of lines per dist, `Entering Foo-1.0`, and `latest-build/Foo-1.0/`. The
logger holds each task's lines (`Logger::in_blocks`; the task is the thread's, set by
engine.rs's `TaskScope` through `log::set_block`, and a step's `LogStream` keeps it for its
reader threads) and writes them together when the task is done (`sched.rs`'s `task_done`,
before its waiters wake), so a dist's dependencies' blocks come before its own and parallel
builds don't interleave. Lines outside any task (the header, the run's end) go in at once,
and so does a line of a task whose block is written already (a process its step left
running). What's held when the run ends early goes in at `Logger::finish` or drop, and on
SIGINT/SIGTERM/SIGHUP the signal handler writes it with write(2), if it can take the locks
without waiting. The `Entering` line names the dist's directory, as cpanm's does, and the
work directory links that name to it in its `.unpack-*` directory, so
`latest-build/Foo-1.0/MYMETA.json` is there (a local directory keeps its path, as in
cpanm). The first line stays bead's own (`bead (bead) 0.1.0 on perl 5.040000 built for
...`): cpanm-reporter 0.22 accepts only cpanm's, and a report shouldn't claim cpanm.
tests/bead/t/cpanm_reporter.t runs the reporter, with its header check patched, when the
test deps have it.
After cpanm's first lines it records the run's settings (`Engine::run_header`, cpanminus
#495): the command line, perl, mirrors, tests, the lib, jobs, `disable`, and the
environment variables that change a run (`log::env_for_log`). It never holds a
credential: URLs lose their userinfo whole (not masked, as the event text is), and a
variable named like a secret (`TOKEN`, `KEY`, `PASSWORD`, ...) or whose value is one long
letters-and-digits word is listed by name only.
A mirror login from `.netrc` (`netrc.rs`, cpanminus #302) is only ever an
Authorization header on the request (`Http::netrc_auth`), never part of a url, so no log or
event line can carry it. bead follows redirects itself (`Http::call`), and sends a login
(this header, or the url's own user and password) on only when the redirect stays on the
same scheme, host and port, or goes from the host's http to its https.
The renderers (`event.rs`):

- `Cpanm`: cpanm's lines, honoring each front end's -q/-v. The cpanm, Carmel and
  Carton front ends always show the engine this way, so their output stays their tool's.
  The main CLI uses it with -v (the step lines without the commands' output, plus
  the `Level::Detail` messages, `==> Found dependencies`, and `Using prebuilt Foo-1.0`) and
  -vv (cpanm's -v: the commands' output as well), everything on stderr.
- `Live`: the main CLI (`bead install`, `add`, `remove`, `update`, `test-deps`,
  `bead lib install`, and `bead run`'s script environments) on a terminal, uv-style: one
  status line on stderr, `Building 12/131 · Moose, DBI +3`, redrawn in place (`\r` and
  `\x1b[2K`, no colour). The width is read at each redraw (else `$COLUMNS`, else 80) and
  the line is cut to it, names first, then the `+N`. The count is the jobs done (finished
  or failed) over the jobs seen so far, so the total grows as requirements are found; the
  names are the jobs with a step running (fetch, configure, build), building first, and
  the verb is the most advanced step running, or `Resolving` when no job is. A ticker
  thread redraws every 80ms when something changed, so a burst of events costs no
  terminal writes, and a run shorter than that never shows the line. Warnings and errors
  (failures' `! msg`, always-diags such as cooldown skips) print above the line, as
  `Plain` prints them. `Sink::finish`, called at the end of `Engine::execute`, clears the
  line before anything else prints (the failure summary, project.rs's summary);
  `event::above_line` clears it for the few direct prints, and the signal handler
  (`runner::forward_signal`) clears it with a plain write(2) before the process dies.
- `Cpm` (`event/cpm.rs`): the cpm front end, as App::cpm 1.1.7 prints, all on stderr.
  `cpm.rs` turns it on (`event::cpm::set_mode`) before the run. It reads a job as cpm's
  tasks: `DONE build Foo-1.0` (`DONE test` with --test) at `Finished`, `DONE fetch Foo-1.0
  (using prebuilt)` for a reused build, `FAIL <phase> Foo-1.0` at a job's failure (the
  phase of the step that failed or ended N/A; a combined build-and-test step failed in
  `test` when the failed command was the tests), `FAIL resolve Foo::Bar` for a module that
  wasn't found (`ResolveFailed`), `DONE install Foo is up to date. (1.0)` and `DONE
  install Foo, you already have 1.0` (`Satisfied`); a dist that wasn't built because a
  dependency failed gets no line until the end. A target given as a path, URL or git
  repository is named by its URI, as cpm names it. -v prints every step instead, with the
  process id, the step's time and the resolver (`51234 DONE configure (0.301sec)
  Foo-1.0`, `... (from MetaDB)`, from the job's last `Resolving`), and doesn't stream the commands' output (cpm's -v
  doesn't). `--progress tty` (auto: stderr a terminal over 60 columns, no CI, no -v)
  draws cpm's worker lines (`| building    Foo-1.0`, `--- 3/12 ---`) every 250ms in place
  of the lines, cleared at `finish`. After the engine, `RolledOut` is `Installing
  distributions...` (or `DONE install Foo-1.0` per dist with -v or tty), `Installed` the
  failures again (`FAIL install`, `FAIL resolve`) and `N distributions installed.` (cpm's
  `0 distribution`); then `main.rs` prints where build.log is, or the log itself with
  --show-build-log-on-failure, and no log tails. Colour as cpm: --color, else stdout a
  terminal.
- `Plain`: the main CLI when `event::live_wanted` doesn't hold (stderr not a
  terminal, `TERM=dumb`, -q): what `Live` prints above its line, and nothing per dist;
  with -q, errors only.

The main CLI sets `event::Verbosity` once (Quiet, Normal, Steps, Raw from -q, none,
-v, -vv); the front ends leave it unset, which is how `print_failures` tells them apart.
`event::sink` and `report` take an `event::Ui` (MainCli or Compat) for whose renderers to
use; the engine picks the main CLI's when `Options::ui` is `MainCli` (project.rs and `bead
lib install` set it); `Options::verbose` (-vv, or a front end's -v) makes the
runner stream each command's output, stdout to stdout and stderr to stderr, while it
still goes into build.log, as cpanm tees it there. build.log keeps the first 1 MiB and
the last 4 MiB of a command's output, with a line counting what's left out between them.
The configure, build and test timeouts (cpanm's `--configure-timeout` and the others)
count time without output, so a step that keeps making progress on a busy machine isn't
stopped (PER-69); one that keeps printing is still stopped after three times its timeout
in all, and not before an hour (`runner::total_for`), so a configure step that builds a
library and says so isn't cut off at three minutes. They're `Settings::timeouts`:
BEAD_CONFIGURE_TIMEOUT / BEAD_BUILD_TIMEOUT / BEAD_TEST_TIMEOUT, then a project's bead.toml,
then cpanm's 60/3600/1800, except that the main CLI configures for 300s without output when
neither sets it (`settings::MAIN_CLI_CONFIGURE_TIMEOUT`: a Makefile.PL that compiles a library
without a word, as JavaScript::QuickJS's does, ran past 60s while other dists built beside it);
a front end's flag (`Options::configure_timeout` and the others,
None when not given) wins over them (`Options::timeouts`). A fetch that failed in a way that can
pass (a 5xx or 429, a transport error, a body cut short; `http::Fail::Retry`) is tried
`Settings::retries` more times, 1s, 3s, 9s, 27s, then 30s apart: BEAD_RETRIES, then a project's
bead.toml `install.retries`, then 2 (cpanminus #380). The engine, the Picker and the Carmel
App build their `Http` from their install's settings; other callers' `Http::new` reads the
environment's. A timeout's message is always
shown by the main CLI, which otherwise prints only the step's failure. A timeout sends SIGTERM to the command's process group, then SIGKILL. project.rs sets `Options::store_install`
for the main CLI, so a build into the artifact repository is `Done::Built` and a
reused one `Done::Prebuilt { into_lib: false }`; the Carmel and Carton front ends keep
cpanm's `Successfully installed` for them, as the tools printed. The main CLI's progress and
summaries go to stderr (`event::say`); stdout is for what a command was asked for.
- `Json`: one object per line, `{"event": "finished", "dist": "Foo-1.0", "how": "built",
  "job": 7, "ms": 1234.5}` (`job` ties a dist's events together, `ms` is since bead
  started). The lookups are typed too, next to cpanm's text for them, so no renderer
  parses messages: `resolving` (`module`, `via`: metadb, metacpan, pins, mirror or file,
  and the `source` of the last three), `resolve_failed` (`module`) and `satisfied`
  (`module`, `version` installed, `latest`: cpanm's "is up to date" rather than "You
  have"). `BEAD_EVENTS=json` prints them on stdout in place of the terminal renderer;
  `BEAD_EVENTS=json:FILE` appends them to FILE and keeps the terminal as it is. The tests/cpm
  harness reads what a run built from this file instead of matching build.log.

The renderer is picked once per logger, so an event costs one virtual call and a JSON
object is built only when JSON is on.

A front end's lines after the engine are events too, reported outside any job (job 0)
through `event::report(verbose, main_cli, ev)`, which renders them as `Plain` for the main CLI's
commands and as `Cpanm` for the front ends (`Cpm` for cpm), and doesn't write build.log:

| event | text |
|---|---|
| `Installed { n, into, kept, perl }` | cpm's `3 distributions installed.` (`Cpm`); `bead lib install`'s `Installed 3 dists into ~/perl5 (perl 5.40.0)` |
| `Summary { dists, runtime, built, secs, changes }` | a project install's summary, then the snapshot's changes (` + Plack 1.0057`, ` - Foo 1.0`, ` ~ URI 5.30 -> 5.40`) |
| `RolledOut { into, dists, lines }` | a rollout: Carmel's `Installing Foo-1.0 to local` (and each file with -v), the main CLI's `Copied N dists into DIR`, or nothing (Carton) |
| `Failures { failures, tails, hint }` | the end-of-run failure summary (`log::print_failures`): each failed step's log tail, then how to narrow it down (the main CLI: with -v only) |

The summary says `Installed 36 dists in 1.66s (built 7, reused 29)`, piped or not, where
reused is every resolved dist not built in this run (already in the artifact repository,
for this project or another). The main CLI says `Up to date (36 dists)` instead when nothing
was built and nothing changed (the front ends keep the count and time), and holds the
rollout's `Copied N dists into DIR` back until after the summary (`App::report_copied`).
A change for a dist pinned only for a feature the install didn't select (in that feature's
runtime closure, not in `runtime_set`) is marked `(feature json, not selected)`
(`App::mark_unselected_features`). `bead tool upgrade` builds a tool afresh, so every dist would be a `+` line: it hides the
summary (`event::hide_summary`) and says only what came of it (`Foo 1.0 is up to date`,
`Upgraded Foo 1.0 -> 1.1`). A script environment with no modules (`bead run -e` outside a
project) installs with -q. Up to 10 changes are listed; past that, the ones for the
cpanfile's own requirements (`Change::direct`) and `… and N more`, and all of them with -v.
The failure summary shows the log tails by default when stderr isn't a terminal or the
status line was used; the failure itself says which build.log, the run's own. In JSON
these are `installed` (`count`, `lib`, `kept`), `summary` (`dists`, `runtime`, `built`,
`secs`, `added`, `removed`: a new version is in both), `rolled_out` (`lib`, `dists`:
`[{dist, files}]`) and `failures` (`failures`: `[{step, log}]`), so `BEAD_EVENTS=json`
carries the whole run.

The main CLI ends a fatal error with one `error: ` line (`main::print_error`, which
replaces a `! ` or `error: ` the message already has, so none prints twice; a message's
other lines carry no prefix). An `error: ` line is in one style, as clap's and cargo's are:
lower case after `error: ` and no full stop at the end. Many messages are shared with the
front ends, which keep their tools' wording (Carmel's "Can't find a module named ..."), so
`main::error_style` does it as they're printed: a plain English first word is lower-cased
(a module or dist name never is), and a trailing full stop dropped. A usage error of bead's
own argument parsers (`bead add --tset`, `bead diff`, `bead test-deps`, `bead perl`) is said
as clap says its own (`main::UsageError`): `error: unexpected argument '--tset' found`, a
`tip:` with the nearest option, the command's usage line, and exit status 2. clap's own
errors get each command's full usage line (`main::cli_command` sets it), not one built
from the mistyped argument's neighbours. The main CLI's progress lines are plain (`Downloading
perl 5.44.0.1 ...`, `Installing App::Ack as a tool ...`, a failed step's `Building Foo-1.0
failed. The end of its build log:`); cpanm's `---> ` starts them in the front ends only
(`Front::progress_prefix`, by the command or the name bead runs as). Warnings and a step's failure inside a run (`! Configure
failed for Foo-1.0`) keep `! `; a usage line (`Usage: bead remove MODULE...`) and help
text have none. `bead lib install` ends a failed run with `error: couldn't install Foo`
after the steps' lines. The front ends (`bead cpanm`, `carton`, `carmel`, `cpm` and their
shims) keep their tools' wording: each command line has its own `die` (`project::main_cli`'s
prefixes, `carmel`'s and `carton`'s don't), and
`lib_install::install_with`'s errors say `! ` for cpm's -g and -L. A dist that doesn't build is cpanm's
"Installing Foo failed. See build.log for details. Retry with --force to force install it."
in the front ends; the main CLI (`engine::failure_message`) drops the --force for a configure
or build failure, which it can't help, and for failed tests says "Foo's tests failed", with
"Retry with -f" only on commands that take it (`Options::force_flag`: `bead install`, `bead
lib install`); the final `error:` says "didn't install: its tests failed" then, not "failed
to build".

### Scheduler: measurements and plan (PER-36)

**How the engine schedules.** Each requirement is a task (`engine/sched.rs`): it resolves,
fetches, unpacks, installs its configure requirements, configures, installs the
requirements MYMETA names, builds and saves its artifact. A task is a chain of steps, each
a function that runs to the next point where the task has to wait and says how it goes on
(`Next`): when the tasks it depends on are done (`Wait`), on a build slot (`Cpu`), at once
(`Go`), or after a while (`Later`, while another process holds the dist's build lock).
What a task carries from one step to the next is in its `Work`. A fixed pool of worker
threads (two per build slot, and 16 more) runs the steps that are ready, so a task that
waits holds no thread, and the thread count doesn't grow with the tree: cold Dist::Zilla
ran on up to 224 threads, and now has 52 workers, of which at most 27 are busy at once.
The run's main thread starts the targets and waits for them. A wait that would close a
cycle isn't registered (`reaches()`): the requirement counts as cpanm's "Already tried".

A task's first step (look the module up, download and unpack it) runs at most 16 at a
time. A configure step, and a build step with its tests and install, hold one of `-j`
build slots; `make` adds the slots free at that moment as `-jN`. A static install without
tests runs no command and takes no slot. The slots go by level: first what a dist
needs before it can configure (PER-84), then configure steps (`discover-first`), then builds
of dists with C to compile (`xs-first`), then everything else. Within a level, the slot
goes to the step with the longest estimated chain of unfinished tasks waiting on it
(`chain-first`, below), then to the one that asked first. A dist with a static META
(`dynamic_config: 0`) starts its build and runtime requirements as soon as it is unpacked,
while it configures (`static-early`), since MYMETA can't change them.

With `-j1` a dist's dependencies install one after another, in the order cpanm installs
them. `BEAD_TRACE` ends with the most workers that were busy at once.

**Measuring.** `BEAD_TRACE=1` prints, per dist: `fetched`, `unpacked`, `configurable`
(configure requirements done), `buildable` (MYMETA's requirements done), `wait` (queued for
a build slot), `start`/`step` with each command's duration, and `done`. A trace plus the
artifact repository it built (install.json's provides and configure requirements, and the
saved MYMETA's build/runtime requirements) gives the dependency graph with measured step
times. From that: the **critical path** (earliest finish with unlimited CPUs and the whole
graph known up front: configure after the configure requirements, build after configure and
the build requirements, done after the runtime requirements), and the **throughput bound**
(the run's CPU time, user + sys from `/usr/bin/time -l`, over the 18 CPUs). The best wall
time any schedule can reach is the larger of the two.

Cold installs (empty BEAD_HOME, warm download cache), `bead install` of a one-line cpanfile,
18-CPU M5, medians of 3. The machine was shared with other builds (load average 10-30), which
inflates every number and the throughput bound most:

| target | dists | wall | CPU (user+sys) | avg CPUs busy | critical path | CPU / 18 | best possible | headroom |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Dist::Zilla | 131 | 4.34s | 45.2s | 10.5 (59%) | 2.49s | 2.51s | ~2.5s | ~40% |
| Moose | 23 | 1.41s | 9.7s | 6.9 (38%) | 0.92s | 0.54s | ~0.94s | ~33% |
| Plack | 36 | 1.10s | 7.5s | 6.8 (38%) | 0.66s | 0.42s | ~0.68s | ~38% |
| Dancer2 | 74 | 2.19s | 19.3s | 8.8 (49%) | 0.94s | 1.07s | ~1.07s | ~50% |

What the traces show:

- **Dist::Zilla** is bound by both. Its critical path is Net-SSLeay (configure 0.2s, `make`
  2.1s at -j4 under load; 1.25s on its own) then IO-Socket-SSL. Net-SSLeay is found late,
  at ~1.0s: Dist-Zilla configures → CPAN-Uploader configures → LWP-Protocol-https configures
  → IO-Socket-SSL's configure requirement. LWP-Protocol-https waited ~300ms for a configure
  slot among ~100 other dists found in the same burst. From 1s to 3.5s all 18 slots are busy,
  so starting Net-SSLeay earlier only moves the tail into the saturated middle: with the
  first step below it starts at ~0.65s, but the run ends at the same time on a loaded
  machine.
- **Moose, Plack, Dancer2** use well under half the CPUs: they're chain-bound. Moose's own
  configure (0.27s) and make (0.52s at -j8) after Dist-CheckConflicts, then its runtime
  chain (Scalar-List-Utils, Package-Stash-XS), found only after Moose configures. Plack and
  Dancer2 end on Cpanel-JSON-XS (make 0.5-0.8s), found at 0.3-0.5s, whose configure then
  waited ~150ms for a slot.
- Slot waits are long only in Dist::Zilla (~110-120s of waiting summed over ~230 steps,
  against 2-4s in Moose and Plack): the gap there is the order of the queue, not idle CPUs.

So a perfect scheduler gains at most a third to a half of the wall time, and most of that
is order: start the long chains (an XS build deep in the tree) first, and find them sooner.

**Step 1 (done): priority levels and the static-META head start.** Interleaved cold runs,
medians of 5 on the same loaded machine, all three off (`BEAD_DISABLE=discover-first,xs-first,static-early`)
against all on: Moose 1.46s → 1.27s (-13%), Dancer2 2.43s → 2.21s (-9%), Plack 1.16s →
1.13s (-3%), Dist::Zilla 5.04s → 5.26s (noise: its spread was 4.7-7.9s; Net-SSLeay starts
~0.35s sooner but the saturated middle decides). `static-early` is the earlier speculative
expansion (removed in PER-67) limited to static METAs, where nothing is a guess; it carries
most of Moose's gain, and the levels most of Dancer2's.

**Target structure**, if the remaining gap is worth it: one scheduler thread owning a graph of
dist nodes, each going Resolve → Fetch → Unpack → Configure → Build → Publish, with explicit
per-phase readiness (configure: configure requirements published; build: build requirements
published; publish: runtime requirements published), a CPU pool of `-j` and an I/O pool
for fetch/unpack, workers sending phase results back on a channel, and a ready queue ordered by
level and then by the longest known chain below the node (bottom level, weighted by an
estimated cost: ~1s for an XS build, ~0.15s for a pure-Perl one, refined by the artifact
repository's earlier build times). Cycles are handled per phase: an edge that would close a
cycle is dropped for that phase only (cpanm's "Already tried"), never for the whole node.

**Incremental steps**, each keeping the four suites green:

1. (done) Priority levels for build slots; static META requirements start at unpack.
2. (done, PER-130) A chain rank within a level (`chain-first`): a waiter's rank is its own
   step's estimated time plus the longest chain, through the engine's wait graph, of
   unfinished tasks waiting on it, each adding what it has left (configure unless done, then
   build). Step estimates are this run's means per kind (configure, pure-Perl build, C
   build), with a prior of 250/300/1000ms counted as one sample. The rank is computed once,
   when the step asks for a slot (the chain above a dist exists by then: its waiters are
   what found it); ties go in arrival order, so with the switch off the order within a
   level is first come, first served instead of whichever thread woke first. It ranks the
   chain *above* a step; what lies below an unconfigured dist (Dist::Zilla's
   LWP-Protocol-https → Net-SSLeay) is still unknown until step 3 unpacks it.

   Interleaved cold runs (empty BEAD_HOME, warm download cache), `BEAD_DISABLE=chain-first`
   against on, medians of 7, each pair under one lock, the same loaded 18-CPU machine (load
   average 6-16): Moose 1.21s → 1.19s (on faster in 4 of 7 pairs), Plack 1.08s → 1.04s (6
   of 7), Dancer2 2.05s → 2.00s (5 of 7), Dist::Zilla 4.87s → 4.25s (3 of 7; its spread was
   4.0-6.6s, so noise). A small gain for the chain-bound trees, a few percent, near the
   noise.
3. (done, PER-131) Lookahead without building: when a dist unpacks, its META's `requires`
   (dynamic ones too) are resolved from an index already loaded and fetched and unpacked on
   8 I/O threads (`lookahead`), and theirs in turn; nothing is configured or built until a
   dependency step asks, so nothing is built that the tree doesn't need (the problem with
   PER-67's speculative builds). Downloads were never much of the critical path: with an
   empty download cache an archive takes 15-20ms from CPAN's CDN, and a dist on the
   critical chain spends 20-50ms (up to ~300ms in Dist::Zilla's burst, waiting to unpack)
   between being asked for and being unpacked. Interleaved cold runs with an empty
   BEAD_HOME, medians of 7, load average 8-20, off → on: Dist::Zilla 4.73s → 4.40s (-7%;
   spread 4.3-8.1s off, 4.2-5.8s on; faster in 6 of 7 pairs), Moose 1.46s → 1.42s, Plack
   1.37s → 1.36s, Dancer2 2.22s → 2.23s (the last three within noise). Of Dist::Zilla's 131
   dists 124 came from the lookahead, and none it fetched went unused. The graph it sees
   isn't yet used for priority (step 2).

   Together (cold runs with an empty BEAD_HOME and download cache, the four combinations
   of `BEAD_DISABLE=chain-first,lookahead` interleaved, medians of 7): Dist::Zilla 5.14s
   with neither, 4.54s chain-first only, 4.52s lookahead only, 4.36s with both (-15%);
   Dancer2 2.34s, 2.22s, 2.29s, 2.08s (-11%); Moose and Plack unchanged within noise
   (their critical path is serial step time).
4. (done, PER-133) Tasks on a fixed worker pool instead of a thread per dist (above). This
   removed the thread budget (`BEAD_MAX_THREADS`, `threads.rs`) and the waits on a Condvar
   between dists' threads. Cold Dist::Zilla, 5 interleaved runs against the thread-per-dist
   engine, medians: `bead install` 4.06s before, 4.03s after; `bead cpm install` 4.44s
   before, 4.34s after.
5. Record step times in the artifact repository's install.json, so the estimate is real on
   the second machine or project (no new local files: the artifact already exists).

**Risks**, and the tests that guard them: cycles (cpm `31_circular_dep.t`, bead
`global_merge_inflight.t`), a failing dist failing exactly its dependents (cpm `36_fail.t`,
cpanm `bailout.t`, bead `build_failure.t`), timeouts (cpm `28_timeout.t`, bead
`configure_timeout.t`), the thread count (bead `thread_budget.t`), parallel make
(bead `parallel_make.t`), configure-requirement ordering (cpanm `config_deps.t`, cpm
`22_toolchain.t`), MYMETA dropping a META requirement (cpanm `mymeta.t`, `features.t`), and a
build that needs a runtime requirement it didn't declare (bead `build_needs_runtime.t`).
Steps 3 and 4 change the order of log lines, which the suites don't check but users read.

**Recommendation:** not the full rewrite yet. The headroom is real only for chain-bound trees
(Moose, Plack, Dancer2), and step 1 takes part of it with ~80 lines; Dist::Zilla, the
largest, is near its throughput bound on a busy machine. Steps 2-3 are the next candidates, to
be kept only if a quiet-machine benchmark shows Dist::Zilla gaining; step 4 is a refactor for
maintainability, not speed.

### Build cache and staged installs (what makes parallel safe and fast)

Parallel `make install` into one local::lib is not safe (perllocal.pod, packlists, shared dirs),
and rebuilding the same dist for every project is slow. bead takes Carmel's approach:

- Every dist builds in its own work dir, and its result (blib/lib, blib/arch, blib/script, man,
  plus a .packlist and the MYMETA) is stored in the artifact repository (layout above),
  keyed by the perl's version and archname.
- Dependents are configured, built and tested against their deps' blib dirs (PERL5LIB built
  from the artifact repository). Nothing is written into the target until the end.
- **Install** copies the needed builds' blib dirs into the target (`local/`, `-L dir`, or
  site_perl) with the target perl's ExtUtils::Install, as cpm and Carmel's rollout do
  (`store::rollout_all`), writing packlists in one place. Install never races. Two
  processes sharing BEAD_HOME build a CPAN dist once: the engine holds the dist's build lock
  (`store::BuildLock`, an flock on `<cpanid>/.<Dist-Version>.lock` in the artifact
  repository, removed as it's let go) while it fetches, configures, builds and imports it,
  and lets go of it while it waits for dependencies, so two processes never wait on each
  other. With split dependencies (`BEAD_DISABLE=split-deps` turns it off) it also lets go
  after the build, before the import, while the runtime dependencies finish: the first
  import wins. The other process waits (its status line says "waiting") and uses the artifact
  (`tests/bead/t/build_lock.t`). An import that finds a complete artifact there (its
  manifest and install.json) keeps it unless the build was forced (`--reinstall`, a broken
  artifact, or a build from a url, path or git); else the new copy is swapped in and the
  old one deleted. The copy is staged as `<cpanid>/.<Dist-Version>.tmp.*`; the artifact
  repository's listing skips every dot-name, so a staging copy an interrupted import left
  is never an artifact (`tests/bead/t/import_staging_dir.t`). Loading the repository removes
  a staging copy whose pid (in its name) no process has and that hasn't changed for an hour
  (a repository shared between machines holds other machines' pids); no other dot-name is
  touched. A rollout reading the deleted one (ExtUtils::Install then installs
  nothing, without an error) sees that the artifact's path names another directory and
  installs again from it (`tests/bead/t/rollout_replaced_artifact.t`). After each artifact
  the rollout checks that its manifest's files are in the target, and fails (a project's
  `local/` isn't marked rolled out) when they aren't (`tests/bead/t/rollout_installs_nothing.t`).
  A dist's own `make install` target doesn't run; `bead cpanm` runs it, as cpanm does.
- **Two dists, one file** (Carton #293: Alt-Crypt-RSA-BigInt ships `Crypt/RSA.pm`, as
  Crypt-RSA does, and indexes only `Alt::Crypt::RSA::BigInt`, so a project can get both).
  Resolution doesn't change; the install warns once per file, naming the dists and whose
  copy is used: `! Crypt/RSA.pm is installed by both A-1 and B-2; using A-1's` (cpm's front
  end: `WARN ...`; not with the main CLI's `-q`). Real cpanm and Carton say nothing; the
  later install overwrites. Counted: what goes into lib/perl5, the arch dir (blib/lib's
  files go there when blib/arch has any, so they're a different file) and bin/, by each
  artifact's manifest; not man pages (they follow the modules), install records,
  `.packlist`s, nor a dist with an INSTALL.SKIP. The check is one hash map over the
  manifests the rollout reads anyway (`store::file_clashes`). Who wins:
  - a rollout (`store::rollout_all`: `local/`, `bead lib install`, cpm): the first of them
    in its order, as the first on @INC is the one perl loads; the artifacts that share a
    file are installed in reverse order (`rollout_chunks`). The main CLI and the Carton and
    Carmel front ends give the resolver's walk order, which is also `bead exec`'s @INC order,
    so `local/` and `bead exec` load the same copy. `bead install` checks @INC too, when it
    changes (env.json's `inc`). `bead lib install` and cpm give the engine's graph walked
    from the targets in order (`GraphRec::walk_order`), not the order the builds finished;
  - `--use-install-command`: one `make install` after another, dependencies first, so the
    last one's;
  - `bead cpanm`: each dist installs as its build finishes, as cpanm's do, so the last one
    installed (`store::note_installed`). With parallel builds that order can vary.
- `bead lib install --use-install-command` (cpm's name) runs the dist's own `make install` /
  `./Build install` in its build in the artifact repository instead, through the engine's
  install step (`Engine::install_command`: the install lock, the build log), one at a time
  in dependency order (`store::dependency_order`). The build was configured for bead's
  staging lib, so the destination goes on the command line: `INSTALL_BASE=DIR` /
  `--install_base=DIR` for -l/-L (plus `SITEARCHEXP` pointing into DIR, so the
  `.packlist` ExtUtils::Install merges is DIR's own, not the site library's), and for the
  site library every `INSTALL*` directory from the perl's Config (`--install_base=` for
  Module::Build). Afterwards bead installs the `.meta/<dist>` record and relinks XS modules
  as rollout does; the dist's own `.packlist` is what `lib list` / `lib uninstall` read. A
  static-install build has no Makefile or Build and is copied.
- A second project, or `bead install` after `rm -rf local`, gets instant installs from the
  cache with no fetch, configure or build. That is the "uv sync" experience.
- `cpanm` mode without -L/-l installs into the perl's site lib. It doesn't use the artifact
  repository: as cpanm does, it runs each dist's real `make install` / `./Build install` in
  its work dir right after its build and tests, one at a time (the install lock), for exact
  cpanm behavior (sudo, INSTALL_BASE, custom install hooks).

## cpanfile

cpanfile is Perl code, and perl evaluates it (PER-101): a small embedded pure-Perl shim
implements Module::CPANfile's DSL (`requires`, `recommends`, `suggests`, `conflicts`,
`on 'phase' => sub {}`, `configure_requires`, `build_requires`, `test_requires`,
`author_requires`, `feature 'x', 'desc' => sub {}`, `osname`, `mirror`, and the
`dist`/`mirror`/`url`/`git`/`ref`/`configure_args`/`env` options) and prints JSON. No CPAN
modules are needed. As in Module::CPANfile, a module declared twice keeps the last line.
The code is evaluated as Module::CPANfile's `parse` does it: `# line 1 "FILE"` on a line of
its own (errors name the cpanfile and its line) and a newline after the code (a last comment
without one, or `__END__`, ends it), and it failed when `$@` is set, whatever it returned.
The JSON goes to the shim's own stdout, saved before the evaluation, which runs with STDOUT
pointed at stderr: what the cpanfile prints or warns is shown on stderr and never mixes
with the result. An error comes back as `{"error": ...}`.
Given OS names after the file, the shim evaluates it once per OS with `local $^O` set to
each (so `osname` follows too) and prints them keyed by OS (`CpanFile::load_for_os`). With
`--lines` first (`cpanfile::declaration_lines`, for `add`/`remove` only), it reports where
each declaration is instead: `caller` gives each requires/recommends/suggests/conflicts call's
file and line, with its phase, relationship, feature and whether it's in an `on` block, and
each top-level `on`'s line; for this perl's OS, then for linux, darwin, MSWin32 and freebsd
where they evaluate. The writer edits those lines of the text and keeps everything else.
A command evaluates each cpanfile once per perl (`CpanFile::load` keeps it, keyed by the
cpanfile's real path, mtime and size and the perl's device and inode, so `bin/perl` and
`bin/perl5.34.1` are one perl): perl selection and the install read the same evaluation, and
`add`/`remove` drop it when they rewrite the file. exec and run don't evaluate it at all while
env.json is current (see `bead run` below).
A cpanfile that isn't a regular file (`--cpanfile <(curl ...)` in `bead cpm install` and
`bead cpanm --installdeps`, as cpm and cpanm take it) is read once, evaluated from a copy in
the temp directory and kept for the run, since a pipe can't be read twice; its relative
`file:` urls and mirrors are from the working directory. The project commands (the main
CLI's, carton's, carmel's) refuse one, saying why: the snapshot goes next to the cpanfile.

A local `url` (`file:rel`, `file:/abs`, `file:///abs`, a plain path) is made absolute when
the cpanfile is read, against the directory of the cpanfile's real path, so a symlinked
cpanfile finds `file:patches/x` next to the file it links to (as cpanm does, cpanminus#705).
`file:` urls are %-decoded as URI::file decodes them (`file:My%20Dist-1.0.tar.gz`); `bead add`
writes them encoded. `file://rel` is also read relative to the cpanfile: cpm reads it from the
working directory, and URI as the host `rel`.

A dist that isn't a PAUSE path (a `url`, a file, a directory) and has no META file is named
by what its configure writes to MYMETA, as cpanm names its build (`Building Foo-0`): the
artifact's install.json (`dist`, and `version` when the module has none), so the snapshot,
the summary and `bead list` agree with the build's lines. Before configure only the
archive's name is known, so `Configuring Foo-1` keeps it, as in cpanm; the two differ only
when MYMETA disagrees with the name (a `VERSION_FROM` EUMM can't read is version 0) (PER-180).
With a META file the archive's name stays in the snapshot (`Try-Tiny-0.32-patched`).

A relative `file:` mirror written in the cpanfile (`mirror 'file:darkpan'`, or a module's
`dist => ..., mirror => 'file:...'`) is made absolute the same way, for bead's project
commands, `bead carmel` and `bead cpm install` (Carmel #91 read it from the cpanfile's
directory; PER-189 from its real path): `CpanFile::absolute_mirrors`, called by
`App::cpanfile` and cpm.rs's `dependency_file`. Real cpm reads a cpanfile's mirror from the
working directory; bead's cpm follows the cpanfile, as its `url`s already did. `--mirror` on
the command line stays relative to the working directory, as in cpanm and cpm.

## Distroprefs

CPAN.pm's build recipes (`distroprefs.rs`). bead reads every `*.yml` under the project's
committed `vendor/prefs`, then under the directories BEAD_DISTROPREFS lists (per-user
recipes such as `~/.cpan/prefs` only when named there, so a project builds the same on
every machine), sorted by path, each YAML document a recipe. Only the project's own
engine reads its `vendor/prefs` (`Options::prefs_project`, set by project.rs to the
directory of the cpanfile it found, walking up from a subdirectory as Carton and Carmel do;
a script's or tool's environment has none): `bead lib`, cpanm and cpm in a
project's directory don't, and `distroprefs::for_project` keeps one loaded set per project; the first whose `match` fits a CPAN release
(`AUTHOR/Dist-1.0.tar.gz`, its main module, this perl's path and %Config, %ENV, and the
`not_` forms) applies, as in CPAN.pm. It's looked up from the release's PAUSE path, so
the engine knows before fetching whether a release is `disabled` or which artifact it
needs, and the Carmel resolver finds the same answer from an artifact's pathname.
A `.yml` file that doesn't parse is skipped with a warning, as CPAN.pm does, except by
the commands that write the snapshot under the main CLI and the carmel front end (install,
add, remove, update, reinstall, test-deps, `audit --fix`; carton's front end warns):
`Prefs::check` stops those before anything is resolved, naming the file, so a hot install that builds nothing doesn't hide it.

What a recipe does: `pl.args` is the configure arguments unless the cpanfile has
`configure_args` for the dist (the project's options win); `pl`/`make`/`test`/`install`
`env` go to that step under the cpanfile's `env`; `make`/`test`/`install` `args` go before
the run's own; a `test.commandline` that only echoes skips the tests; `patches` are
applied after unpacking with `patch -N -t --fuzz=3 -pN -i FILE` (`-pN` as CPAN.pm guesses it,
from the `+++`/`***` file names but not a context diff's `*** 1,3 ****` hunk headers), which
never asks: `-t` answers GNU's and BSD's questions with "skip", stdin is /dev/null, and a
patch still running after 60 seconds is killed and fails the build; `depends` is added to
the configure requirements, and to MYMETA.json after configure, so the
artifact, its dependents and the snapshot see it. Static install is off for a dist
with a recipe. Anything else (`expect`, other `commandline`s, `cpanconfig`, `goto`,
`features`) is reported once per document and ignored.

A build made with a recipe is another artifact: `distroprefs::build_key` hashes the
cpanfile's build options together with the recipe's fingerprint, a sha256 of what bead
does with it (args, env, skipped tests, `disabled`, `depends`) and of each patch's
contents. A recipe with only what bead ignores (andk's `expect` recipes) leaves the
build as plain, static install included. The key is
in the repository owner key (`LOCAL@<key>`) and install.json's `build_key`, with the
document's name under `distroprefs`. The resolver's `build_ok` computes the same key
for each candidate artifact, so a plain build isn't used where a recipe applies, a
recipe's build isn't used where none does, and an edited recipe or patch builds again.
The snapshot doesn't record recipes: they're the user's, and a teammate without
them builds the plain release.

## cpanfile.snapshot

Reads and writes the Carton/Carmel format (`# carton snapshot format: version 1.0`,
`DISTRIBUTIONS`, then per dist `pathname`, `provides`, `requirements`), with Carton's
ordering: dists sorted by name, provides and requirements sorted. bead writes no fields the
others would not understand: Carton's parser throws on an unknown per-dist key.

A dist built from a cpanfile `git` source records its commit in its `pathname` line, the
one place Carton takes any text (PER-237): `git+URL?ref=REF#COMMIT`, or `git+URL#COMMIT`
for the default branch, as Cargo.lock writes a git source. The URL has its credentials
masked. Carton and Carmel read such a snapshot and write it back unchanged; neither can
install a git dist from it anyway. A bead from before PER-237 rejects the snapshot (its
pathname isn't a PAUSE path).

- The commit comes from the snapshot when it was recorded for the cpanfile's URL and ref;
  else from `git ls-remote` (a tag, peeled, before a branch, as `git checkout` takes them;
  HEAD with no ref), which clones nothing, so a commit that's built already is used as it
  is (`App::resolve_git_pins`). A ref that's a full commit ID is taken as it is; one
  ls-remote can't name (an abbreviated commit ID) or a repository it can't reach is left to
  the clone, which reports the commit it checked out back to the Picker.
- The engine fetches only that commit (`git fetch --depth 1 origin COMMIT`, which GitHub
  and protocol v2 serve) and falls back to a full clone; the build is keyed by the commit
  (`source_key`) and install.json records it as `git_rev`. A `git` pin takes only the
  build of its commit, from whichever ref.
- `bead update` asks again for every git source's commit, `bead update Module` for that
  module's (or its dist's), and says whether it moved. A dist whose commit changed is a
  change in the install summary and in `bead diff` even at the same version
  (` ~ Foo 0.32: 3f2a9c1 -> 8b0e7d2`, `M Foo (0.32: 3f2a9c1 -> 8b0e7d2)`); `bead carmel
  diff` compares versions only, as Carmel does.
- `--frozen` takes the snapshot's commit. One recorded for another URL or ref than the
  cpanfile's is an error; a snapshot with no commit (an older bead's) builds what the ref
  names now, with a warning, and the next `bead install` records it.
- `cpanfile.snapshot.sha256` has no entry for a git dist: the commit ID is its hash.
- Direct git targets in `bead cpanm` and `bead cpm` (and a cpanfile's `git` under them)
  have no snapshot: they clone and check out the ref as before. Their builds are keyed by
  the commit too.

Archive hashes go in `cpanfile.snapshot.sha256` beside it, as `<sha256>  <pathname>` lines
sorted by pathname. The file is on by default; `BEAD_NO_INTEGRITY=1` turns it off.

* Each build records its archive's sha256 in the artifact's install.json.
* A download whose hash differs from the lock fails before unpacking.
* An artifact built from other bytes than the lock fails the install before
  MySetup, the snapshot or local/ are written.
* Artifacts from before hashes were recorded get theirs from the archive in the
  download cache.
* A snapshot's dist is reused only from a build of its own pathname: another
  author's release of the same name and version is another archive. With
  `--frozen`, a build from another pathname than the snapshot's is refused when
  the lock has a hash for the snapshot's archive.

cpanm's `--verify` is accepted and ignored with a warning. It compared archives with a
CHECKSUMS file from the same mirror, which can't catch a tampered mirror, and its
CHECKSUMS signature check was CVE-2020-16154.

## Parity

"Parity" means: for the same inputs, bead installs the same set of dists at the same
versions, into the same paths, with the same exit status, as cpanm 1.7907 (and Carmel 0.9.2 / cpm 1.0 for their commands), and the features behave
the same. Output and logs are not part of parity. Intentional differences are listed in the README ("Front ends for cpanm, cpm, Carton, and Carmel") and the front ends' help pages.

A front end has its tool's commands and options, and an unknown one fails as the tool
says, with its exit status (`bead carmel test-deps`: "Can't find command 'test-deps'", exit
255; `bead carmel install --deployment`: "Usage: carmel install", exit 1; `bead cpanm
--no-verbose`: "Unknown option: no-verbose", a warning, and the install goes on). The main CLI's own commands (`bead add`, `bead remove`,
`bead test-deps`, `bead tree Module`) aren't in them. What a front end has that its tool
lacks:

| Front end | Addition | Why |
| --- | --- | --- |
| all four | `--cooldown TIME`, `--cooldown-exempt Foo,Bar` | the same release-age limit as the main CLI, wherever bead picks versions (README "Release cooldown"); listed in each front end's help page |
| carmel | `install --frozen` | install exactly what cpanfile.snapshot pins, failing rather than change it (Carmel #57) |
| carton | `--cpanfile FILE` on `update`, `list`, `tree`, `show` and `bundle` | Carton takes it for install and check only; a project with another cpanfile needs the rest to read the same one |
| cpm | `--perl PERL` (a path or a version) | install for another perl than the one bead runs with, as the main CLI's `--perl` |
| cpanm | `-j N`, `--jobs N` | parallel builds, bead's scheduler |
| cpanm | `--perl VERSION` | a version, looked up or downloaded as the main CLI does, besides cpanm's path |

Known differences, left as they are:

- `bead cpanm --interactive` doesn't ask Menlo's "Install the N optional module(s)?"
  for a dist's optional features: they're skipped, as without `--interactive`.
- A file path that isn't valid UTF-8, given to `bead cpanm` as a target
  (`bead cpanm ./caf\xe9.tar.gz`), is reported as not found. Arguments passed through
  `bead run` and `bead exec` keep their bytes.

## Phases

1. **MVP:** `bead install Foo` and `cpanm Foo -L dir` from CPAN with recursive deps,
   configure_requires first, MakeMaker and Module::Build, test, install. Parallel scheduler and
   build cache from the start, because retrofitting them is harder than starting with them.
2. **Project workflow:** cpanfile, snapshot, `install`, `update`, `add`/`remove`,
   `list`/`tree`/`show`, `exec`/`run`, `package`, `install --local`.
3. **cpanm parity:** the full flag set, URL/git/tarball/path targets, uninstall, `--look`,
   `--installdeps .`, mirrors and darkpans, `--self-contained`, `--scandeps` where reasonable.
4. **Perl management:** `bead perl install 5.40`, `.perl-version`, projects pinned to a perl.

## Test strategy

- **Unit tests:** version parsing and comparison (against cases taken from version.pm's
  test suite), requirement merging, cpanfile parsing (corpus of real cpanfiles), snapshot
  round-trips, 02packages parsing, META/MYMETA parsing.
- **Hermetic integration:** a fixture mini-CPAN (a handful of tiny dists with configure/build/test
  deps, an XS dist, a Module::Build dist, a dynamic_config dist, a dep cycle, a failing test),
  served from a local directory through `--mirror file://`. These run in CI without network.
- **Comparison against the real tools** (planned, not built; needs network): for a list of popular
  dists (Moose, Mojolicious, Plack, DBIx::Class, Dancer2, Catalyst::Runtime, DateTime, JSON::XS,
  LWP, Test2::Suite), install with real cpanm and with bead into separate temp local::libs
  and diff the installed module set, versions and file trees.
- **Snapshot compatibility:** for sample projects, generate cpanfile.snapshot with carmel,
  check bead reads it and produces the same install; generate with bead, check
  `carmel install` accepts it; check that a lock with no changes
  leaves the file byte-identical.
- **Benchmarks** (hyperfine): cold and warm cache, `cpanm -L` vs `bead install -L` for the
  dist list above, and `carmel install` vs `bead install` for sample projects, at -j1 and -jN.
  `bench/run` measures bead's own scenarios.
- **Safety:** every test installs into a temp dir. No test may write to the system perl or the
  user's perl library paths. The test harness sets `PERL5LIB`, `PERL_MM_OPT` and `PERL_MB_OPT` and
  refuses to run if the target dir is outside its temp root.

## Open questions

- cpanfile evaluation: decided (PER-101). Perl always evaluates the cpanfile, through a
  core-only shim implementing the DSL; the Rust parser is gone. The cpanfile is read
  once per command, so one perl start (~14 ms) buys exact semantics. `tests/cpanfile-diff`
  checks the shim against Module::CPANfile (878 of 895 cpanfiles in ~/dev compared; all match).

## Carmel issue tracker (github.com/miyagawa/Carmel, open as of 2026-12-23)

Tracked in Linear (team PER) from now on; this is the snapshot at the time of the port.

- Solved by design: #81 (prebuilt artifacts satisfy deps), #6/#67 (atomic artifact import
  and atomic rollout, signal forwarding), #75 (download cache namespaced per mirror), #84
  (artifact dirs named from the PAUSE path's distvname), #80 (static builds write blib in place).
- Not done: #63/#62 (`bundle`/`vendor` as aliases of `package`) and `install
  --deployment` as an alias of `--frozen`: the front end has Carmel's commands and options
  only (Parity). `bead package` and `bead install --frozen` are the main CLI's.
- Done: #93 (install/update re-roll out local/), #91 (relative file:// mirror is relative to
  the cpanfile), #57 (`install --frozen`), #12 (exec warns when cpanfile is newer than MySetup), #72/#96 (cpanfile
  dist/url options, local paths relative to the cpanfile).
- Decided (user, 2026-12-23):
  - #55: a cpanfile `mirror` is searched first, CPAN is the fallback, so pins work. The
    main CLI now reads it as a package index (PER-239, below).
- Package indexes (PER-239, `indexes.rs`), the main CLI's model in place of "the mirror"
  (and of `BEAD_MIRROR`, `BEAD_MIRROR_ONLY`, bead.toml's `install.mirror-only` and
  `bead lib install --mirror`, which are now errors naming their replacement). An `Index`
  (`IndexId` its name; the parsed 02packages stays `PackagesIndex`) comes from one of three
  layers: the command line (`-i`/`--index`, `--default-index`, taken out of the arguments
  before parsing as `--cooldown` is, `main::take_indexes`), the environment (`BEAD_INDEX`,
  a comma list, and `BEAD_DEFAULT_INDEX`) and the project (each top-level cpanfile `mirror`
  line in order, then bead.toml's `[[index]]` entries). `IndexSet::merge` joins the layers'
  lists in that order, deduped by URL, and takes the nearest layer's default. A public CPAN
  mirror in the list keeps its place (`-i https://www.cpan.org -i https://pan.corp` has CPAN
  own what both list; a public owner whose latest doesn't fit falls to CPAN's history, not
  to a later index). A pin (`requires 'X', mirror => URL` without `dist`/`url`/`git`, or
  bead.toml's `[sources]`) sends a module to one index alone; an `explicit = true` index is
  asked only for its pins. bead.toml is checked when read, with `path:line`: duplicate
  names, two defaults, a `[sources]` entry naming no `[[index]]`, a url with a login, query
  or fragment (logins go in .netrc; a login from a flag or the environment is used, never
  written). `bead add -i URL` saves the index as an `[[index]]` named by its host, before
  bead.toml's others, and restores both files together on failure.

  Resolution (the Picker's `plan`, `Lookup::Owner`): the indexes in order, the default
  last, and the first whose 02packages lists a module owns it at every version
  (cpanminus #703, the `Lookup::Preferred` shape made strict): a version it can't satisfy
  fails naming it, with no fall-through. An index that can't be read fails the lookup
  (`Tally.broken`, `Unfit::Unreachable`); only a healthy index without the module passes it
  on. A public default keeps cpanmetadb and MetaCPAN after the indexes (history, dev
  releases); a default that isn't public CPAN (`IndexSet::replaces_cpan`) is the only
  service (`Sources::for_indexes`: mirror-only with `default_index`), so no history, no dev
  lookups, no CHECKSUMS dates: its releases are a DarkPAN's to the cooldown. Advisories,
  `bead perl install` and git/url requirements are outside the model. With a private index
  ahead of public CPAN, a name it doesn't list still reaches cpanmetadb and MetaCPAN, which
  is accepted and documented. Downloads (`IndexSet::archive_urls`): a private index's
  release from it alone; public CPAN's from www.cpan.org, cpan.metacpan.org, BackPAN; a
  snapshot's (index unknown) from the indexes in order, the default last. Only the default
  (built in, or named and public) gets the archive chain; a listed or pinned index, public
  or not, serves its own, and such a release (`Dist::exclusive`: a listed index's, a pin's,
  a `dist =>` under a `[sources]` pin, a walk's pick of a pinned module) gets no lookup
  service's host and no www.cpan.org fallback either. A walk's pick of a `dist =>` with its
  own `mirror =>` (no pin: an archive's mirror isn't an index) is fetched again from that
  mirror if its build is turned down (`Picker::dist_mirror`). With any index but the default
  (`IndexSet::has_others`: a listed index or a pin whose URL isn't the default's), `--frozen`
  requires cpanfile.snapshot.sha256 and an entry for every archive, checked by the engine
  when the archive is fetched (`Engine::require_hashes`), before any of its code runs. In
  that case alone (`Engine::check_cached_builds`), a build in the artifact repository is
  checked against the lock before a build that needs it gets it on PERL5LIB (`Engine::passes_lock`: its recorded hash, or
  for a build from before bead recorded one, the cached archive's; without a hash, refused
  only where hashes are required); one that doesn't pass is built again from a checked
  download, and that build replaces it in the store; a build turned down stays turned down
  for the run (`Engine::rejected`, by directory and stamp), so the archive its rebuild
  fetches can't vouch for it. With no index configured (and with --cached, whose
  vendor/cache is a mirror) `App::index_set` is None and the main CLI takes the mirrors'
  path exactly as before: cpanmetadb, MetaCPAN, then cpan.metacpan.org's 02packages
  (`bead lib install`: www.cpan.org's) best effort, archives from cpan.metacpan.org then
  www.cpan.org, no owners, no early build checks, no strict index reading (an index of only
  bad paths still counts, as for the front ends; `PackagesIndex::has_release` is the
  configured indexes' test; the 02packages shortcut for cpanmetadb is CPAN's own three hosts,
  `is_cpan_mirror`, not the broader `public_cpan`, and its index is checked with the mirror
  on every run by default, as every index is: `Settings::index_max_age`); the project's check after the install is
  the one it always was. Under --cached the Picker is Offline (`Options::offline`): no
  cpanfile `mirror =>` or index pin is asked, vendor/cache alone. A lookup service's answer (`cpan_module_from_service`) keeps the default's chain even
  when an index in the list has the default's URL. A refusal is reported as one
  (`engine::REFUSED`), not as a failed download;
  `BEAD_NO_INTEGRITY=1` turns that off with the rest. A broken 02packages line for a module
  (`PackagesIndex::lookup_checked`: no path, or not a PAUSE path) is an error on the index
  that lists it, not absence, in the lookahead too; an index with no usable line at all
  (`PackagesIndex::has_release`) is a failed download. A pinned module, or one an index other
  than public CPAN owns, takes no build from the artifact repository but one of the
  archive its index lists (by PAUSE path, in any walk; a release the snapshot locks is the
  Snapshot source's), no developer release from MetaCPAN and no older release from elsewhere for the cooldown or the perl ceiling, the
  pin to a public host included. A developer release is looked for only after the snapshot,
  the cpanfile's own source and an index pin, only when one was asked for, and never with
  a strict snapshot (--frozen); explaining a failed --frozen install asks no index. Outside
  the latest, ownership is asked only of an index that could own a module ahead of the
  public default (`Picker::private_owner`), so a project with only explicit indexes reads
  no public 02packages for it. `bead update`, named or of everything, takes a pinned
  module's newer release by its pinned index's word even when the pinned package has no
  version: a versioned package of that release on that index is required instead, and
  pinned to the same index for the run (`App::update_pins`), so public CPAN's dist of the
  same name doesn't answer for it. The public
  default's 02packages that can't be read is an error for the main CLI's "latest" (`bead
  list --outdated`, `bead update`), not "nothing newer"; a front end's mirror stays best
  effort. `-i`/`--default-index` don't take an option as their value (`-i=DIR` for a
  directory named like one); `bead lib install`/`bead tool install` `--mirror` and
  `--mirror-only` are errors naming them; `bead tool upgrade --all` hands them to each
  tool's upgrade. `bead audit --fix --force` changes only the version of the declaration
  it widens (`Spec::keep_source`), keeping the rest as written, and saves no index to
  bead.toml. Index
  URLs in traces and diagnostics have their passwords and query values masked
  (`log::redact_uri`). The download cache stays keyed by mirror namespace and PAUSE path
  (`cache_namespace`; a host root is named by its host only over https without a login, so
  http and https never share). An archive in it is never fetched again, `--reinstall`
  included: a PAUSE path names one archive for good. There is no command to clear it: a
  mirror that published another archive under a path it had used is asked again once the
  file, or all of `$BEAD_CACHE_DIR/dists/` (`~/.bead/cache/dists/`), is removed, which the
  README says. One classifier, `indexes::public_cpan`, replaces the
  engine's, the cooldown's and the Picker's. The front ends keep their flags: cpanm
  `--mirror`/`--mirror-only`/`-M`/`--cascade-search`, cpm `--mirror`/`--mirror-only`/
  `--resolver`, Carton's `PERL_CARTON_MIRROR` (that mirror, then CPAN's 02packages and
  BackPAN, no database lookups, and cpanm's `--cascade-search` outside `--deployment`, as
  Carton passes it: a mirror's release that doesn't fit lets CPAN's be asked), Carmel's first cpanfile `mirror` as `-M`; they don't read
  `BEAD_INDEX`, `BEAD_DEFAULT_INDEX` or bead.toml.
- Sources (`sources.rs`, PER-155): one policy says which services each mode may contact,
  and every lookup goes through it. The modes are normal, mirror-only (a default index that
  replaces public CPAN, the front ends' `--mirror-only`, Carton's `--cached`) and offline
  (`bead install --cached`, whose index is vendor/cache, and `bead package --cached`, which
  copies from the download cache).

  | service | normal | mirror-only | offline |
  |---|---|---|---|
  | project mirror (02packages, archives) | yes | yes | vendor/cache only |
  | CPAN's 02packages and archives | yes | no | no |
  | cpanmetadb / MetaCPAN lookups | yes | no | no |
  | release data (dates, perl needs, history) | yes | only when the mirror is public CPAN | no |
  | CPANSA feeds | yes | yes | cached copy only |
  | GitHub API (relocatable perls) | yes | yes | no |

  A front end's mirror-only with no mirror stays mirror-only (it used to turn normal,
  which let a DarkPAN's names reach the metadata services). The engine's lookups (`Picker::sources`, and
  the dev-release MetaCPAN lookup) ask `Service::MetaDB`/`MetaCPAN`, so `--mirror-only`
  means what it means in cpanm. The App's lookups are the Picker's, so the same policy:
  `Picker::newest`'s CPAN-index fallback and its cpanmetadb/MetaCPAN history (sources a
  mirror-only Picker doesn't list), `explain_missing`, the perl ceiling's and the cooldown's prefetches, `list --outdated` and `bead diff`'s
  archive fetch, which tries the project mirror and then CPAN as installs do. The
  cooldown's and the perl ceiling's MetaCPAN, cpanmetadb and CHECKSUMS requests (`cooldown.rs`) are
  deep in both, so the mode is process-wide (`sources::restrict`, which only ever makes it
  stricter): the App sets it from its settings, and `Engine::new` from its options. Release
  data under mirror-only stays allowed for a public CPAN mirror, whose names are public
  anyway, so `cpanm --mirror-only --cooldown` still dates releases. A DarkPAN's releases go
  undated, which the cooldown takes as "not public CPAN's, use it" (PER-202). The CPANSA
  fetch is allowed under mirror-only because it downloads the whole feed and names no
  package. Offline reads the cached copy. A refused lookup says why: "on the index M, which
  replaces public CPAN", not "not on CPAN".
  - #60: the artifact repository is `builds/<perl>-<arch>/<PAUSEID>/<Dist-Version>` (see
    "Artifact repository" for the `-pp` and `@<key>` variants).
  - #65: in `install`, a requirement that's not in the snapshot resolves to CPAN's latest,
    not whatever satisfying artifact happens to be in the local artifact repository. `update` and pins
    are unaffected. A requirement this perl's core satisfies stays with core on the first
    install too (bead and carton; Carmel raises it to the latest), as it does once there's a
    snapshot, so the snapshot doesn't depend on whether core lags CPAN. A no-argument
    `bead update` (PER-182) keeps on core what was on core before it, a requirement the
    snapshot doesn't pin; one pinned from CPAN keeps updating, and `bead update Time::Local`
    takes CPAN's release. `bead carmel update` raises it to the latest, as Carmel does.
- Later: #86/#83/PR #103/PR #85 (code diff, changes), #104 (rollout --install), #78 (help),
  #61 (Alien relocation: skip artifacts for Alien-based dists), #109 (Net::SNMP::Util
  provides). PR #97 (JSON::MaybeXS) doesn't apply.

## Only the runtime closure is installed

Like cpm's `--final-install=runtime` and `carmel rollout`: configure/build dependencies are
built (into the artifact repository) and on @INC while their dependents build, but they're not
installed. Only the runtime closure of the targets goes into the lib:

- `bead install -L dir`: builds into the artifact repository through a staging lib, then installs the
  targets' runtime closure into `dir` (the files only: no .packlist or .meta). What's already in `dir`
  satisfies dependencies: `dir` is read for it, since other tools install there too, and the
  staging lib isn't (nothing is installed into it). Prebuilt artifacts are reused, so a second project gets Plack in 0.3s.
- `bead carmel`: the snapshot keeps everything (build deps stay pinned for reproducible
  builds); MySetup's @INC (`exec`) and `rollout` get the runtime closure of the cpanfile's
  requirements.
- For the project front ends (`bead install`, `bead carmel`, `bead carton`) that closure is
  read off the resolver's graph: each edge carries the phases that ask for it, and the
  closure follows the runtime ones (`ResolvedGraph::runtime_closure`). cpm and `-L` read
  theirs off the engine's run, which is the same kind of graph (`Engine::graph`;
  [RESOLVER.md](RESOLVER.md), step 5).

This also drops test modules that dists misdeclare as build requires (HTTP-MultiPartParser
lists Test::Deep there). cpm has no heuristic for that; it falls out of the same rule.

## Carton

`bead carton ...` (or `bead` installed as `carton`) runs Carton's commands on Carmel's
machinery: the artifact repository, the resolver and cpanfile.snapshot. Carton's behaviour
was largely an accident of its cpanm-based implementation, so this keeps its command
surface and files and fixes the rest.

- `install` builds into the artifact repository and always materializes `local/`, next to the cpanfile
  (or `--path` / PERL_CARTON_PATH). Only the runtime closure of the selected cpanfile
  requirements goes in, as with `carmel rollout`. It writes no `.carmel/`.
- `--without develop,feature` decides what goes into local/. The snapshot always pins the
  whole cpanfile, including every feature, so a `--without` install never leaves it
  incomplete.
- `--deployment` installs exactly what the snapshot says and never writes it.
  `--cached` installs from vendor/cache only (`carton bundle` writes it). Where vendor/cache is goes by the command line (`App::vendor_cache`): next to the cpanfile for the main CLI, from any subdirectory; next to the install path for Carton (Carton::Environment's vendor_cache, so it follows PERL_CARTON_PATH), whose bundle ends with Carton's "Complete! Modules were bundled into DIR"; the working directory's for Carmel, as its package writes it. An error names the option as the command line has it (`Front::frozen_flag`: Carton's is --deployment).
- PERL_CARTON_CPANFILE / `--cpanfile` select the cpanfile, and its snapshot is
  `<cpanfile>.snapshot`. Carton tests these and PERL_CARTON_PATH / `--path` for Perl
  truth, so an empty or `0` value means the default. PERL_CARTON_MIRROR takes a URL or a
  plain directory, and CPAN is the fallback.
- `update [Module...]` moves to the latest version within the cpanfile's range. Carmel
  takes CPAN's latest and reports a conflict.
- `install` and `update` print what changed in the snapshot (Added, Upgraded A -> B,
  Downgraded, Removed) instead of cpanm's install log.
- `list`, `tree`, `show` and `check` read the snapshot, so they work on a fresh checkout
  with no builds.
- `exec` puts local/lib/perl5 on PERL5LIB and local/bin on PATH, and exits 255 on errors
  as Carton did.
- Dropped: `fatpack`, `exec -Ilib cmd` (use `exec perl -Ilib`), and `perldoc`-based help.
- One `local/` belongs to one command line. The main CLI owns the `local/` it installs
  into: a plain `bead install` resolves and builds the develop requirements, but rolls
  out only the runtime ones and their closure (`App::deploy_set`; `--with-develop` and
  `--with-test` add those phases), and removes what it didn't roll out. So after
  `bead carton install`, which puts the develop requirements into `local/` too, a plain
  `bead install` takes them out again. Mixing the main CLI and the Carton front end on
  one `local/` isn't supported.

Fixed in the shared resolver along the way (Carmel benefits too):
- A cpanfile `dist => 'AUTHOR/Dist-1.0.tar.gz'` pins the module to that distribution,
  even when the artifact repository has a newer one that satisfies the version, and to
  that author's release of it.
- Requirements new to the snapshot (all of them, without a snapshot) resolve to the
  index's version exactly. The index is the project mirror's if there is one, else
  CPAN's. Before, it was CPAN's only, and as a minimum.

## Perls

`bead perl` manages perls the uv way: no shims, and front ends pick the perl directly.

Minimum perl (PER-146). These rules cover the target perl, not bead, and apply to every
command and front end alike. 5.24 and newer is supported; CI runs the five suites on 5.42 and the carmel, cpm and bead suites
on 5.24 and the newest perl (the `perls` job, with the `test` job's build). Following the
toolchain's Lyon amendment, bead may require a perl that's been out ten years (5.26 from
mid-2027); the minimum is raised deliberately, at most once a year. 5.12 to 5.22 is expected to
work: no CI, checked by hand on 5.12.5 (install, exec with isolation holding, and run). Below 5.12
is refused (`perl::MIN_PERL`, checked by `Perl::check_minimum` wherever the target perl is
chosen: `Perl::find` for project commands and the cpanm/carton/carmel front ends,
`find_unpinned` for lib, tool and cpm, a tool's recorded perl, `bead perl pin`, and
`bead perl install` before downloading). Why 5.12: before it, @INC put core ahead of site, so
upgraded dual-life modules were installed into the core directory (`INSTALLDIRS => 'perl'`).
bead hides site but can't hide core, so "satisfied by core" there depends on the machine. For
example, a 5.8.9 whose core holds Test::More 1.302195 meets `requires 'Test::More', '0.70'`
with nothing built, and exec loads a different Test::More than on a clean 5.8.9. From 5.12,
upgrades go to site, which Bead::Isolate hides.

- `bead perl install [VERSION]` downloads a prebuilt
  [relocatable-perl](https://github.com/skaji/relocatable-perl) `.tar.gz` for the host
  (darwin/linux, amd64/arm64) into `$BEAD_HOME/perls/<release>`.
  - The download is checked against the sha256 digest GitHub publishes for each asset.
  - Releases before 5.42.0 have no published digest, so they are trusted on first use: the hash of
    the first download is recorded in `perls/known-sha256.json`, and a later download that differs
    is refused unless you pass `--no-verify`. A mismatch with a published digest always fails.
  - The release list is cached for an hour, because unauthenticated GitHub API calls are
    rate limited. When fetching it fails, the cached list is used whatever its age.
- `bead perl list` shows bead's perls and the ones plenv (`~/.plenv/versions`) and
  perlbrew (`~/perl5/perlbrew/perls`) have, plus the perl in PATH (with its version, from
  `Perl::detect_cached`) and the active pin. A perl older than `MIN_PERL` is marked too old,
  and a release candidate as one (`perls::list_note`).
- relocatable-perl tags have four parts, `5.44.0.1`: the perl's version and the build. A
  request is a prefix at component boundaries, so `5.44` takes the newest build of the newest
  5.44; a pin is written as the perl's three-part version (`pin_name`).
- Pins:
  - `$BEAD_PERL`, or the nearest `.perl-version` (first word, as plenv reads it).
  - A version like `5.44` matches the highest installed release with that prefix; managed
    perls win ties. A release candidate (`5.36.0-RC2`) is picked only by its full name.
  - Anything else is refused, naming the value (PER-156): a pin is `system`, a version, an
    installed perl's name (plenv's too, which can be any name), or a path to a file that runs
    as perl (`Perl::detect_cached`, so the probe is cached). A name without a slash that is
    none of those is looked up on PATH (`--perl perl5.36.0`).
  - `exec`, `run` and `carton exec` check the pin (`perls::check_pin`). A version that isn't
    installed fails them, saying to run `bead install` or `bead perl install VERSION`: they
    never download, and never fall back to the PATH perl or plenv's shim. `run` checks before
    it installs the project.
  - `bead install`, carmel and carton use the pin and download it if it's missing. The cpanm
    interface ignores pins, and its plenv shim resolution is unchanged.
  - With no pinned perl, the main CLI's `exec` and `run` (`Runner::plenv_bin`) resolve a
    plenv shim that is `perl` on PATH (`perl::plenv_choice`, which follows plenv's
    plenv-version-name, plenv-version-file and plenv-which) and put that perl's bin dir in
    the command's PATH right before the shims' entry in the shell's PATH, so the project's
    bin dirs and the shell's entries ahead of the shims keep their place (when the entry
    isn't found as `which` spelled it, where a pinned perl's goes: after the project's). They also export PLENV_VERSION, as plenv exec does.
    `perl` then runs without the shim's bash and `plenv exec` (~37ms a run), and so do the
    command's own `perl`, `prove` and `perldoc`. plenv exec also prepends the version's bin
    dir, so a perl under it was already frozen to the version picked where it started; a
    non-perl command (`sh -c 'cd sub && perl'`) now is too.
  - `plenv_choice` returns None, and the shim runs, whenever bead can't be sure of plenv's
    choice: a shim without the `export PLENV_ROOT="..."` line `plenv rehash` writes, or
    naming another root (the shim's root wins over the environment's); `exec` or `which`
    hook scripts; a version that is "system", has a `/`, or isn't a directory under
    `versions` (plenv's fallback to the name without `perl-` warns, so the shim runs for
    it and prints that); a PLENV_DIR that isn't a
    directory, isn't where `cd` would go (a symlink before `..`), or is relative with
    CDPATH set; a version file that isn't UTF-8. Version files are looked up from PLENV_DIR
    and then from $PWD (when it names the current directory, as the shell keeps it),
    ancestors up to but not including `/`, as plenv-version-file's loop does. Only the
    command's environment changes, not `env`/`export` output. The other-perl warning
    predicts the perl with the same function. `BEAD_DISABLE=plenv-shim` (or bead.toml's
    install.disable) turns the PATH change off; carmel exec and carton exec still run the
    shim, as the tools they mimic do. The shim's own PLENV_DIR rule (`perl dir/x.pl`) never
    applied to bead exec: `-MBead::Isolate`, bead's first switch, ends the shim's scan.
  - `--perl` takes a version as well as a path.
  - A pinned perl (`.perl-version`, `BEAD_PERL`) or a `--perl` one must satisfy the cpanfile's
    `requires 'perl'`: `Perl::find` fails otherwise, for every front end but cpanm's, naming R
    (with the decimal-version hint), what chose the perl, and its version. The check evaluates
    the cpanfile with the chosen perl, so the install reads the same evaluation. A full version
    (5.40.2) that isn't installed is checked by its number before it's downloaded. exec and run
    check against env.json's `perl.requires` (`perls::check_pin_requirement`). `bead perl pin`
    refuses such a perl, before downloading it too. `bead init --perl` writes a new cpanfile
    with no `requires 'perl'`, so it has nothing to check.
- `bead perl find` never downloads, as `uv python find` doesn't: a version that isn't installed
  is an error pointing to `bead perl install VERSION`; `find latest` is the newest installed.
- `bead perl install VERSION` returns a matching perl bead already has without fetching the
  release list, as `uv python install` does (5.44 is satisfied by any installed 5.44.x;
  `--reinstall` and `latest` still fetch it). When the list can't be fetched, the cached one is
  used however old, with a one-line note.
- Without a pin, a cpanfile `requires 'perl', R` (the cpanfile the command acts on: `--cpanfile
  FILE`'s, else the root's) that the PATH perl doesn't satisfy selects the
  highest installed perl that does, or installs the newest prebuilt release that does.
  Release candidates and development perls (odd minor, 5.37.x) aren't candidates. If none can,
  the command fails in `Perl::find`, before resolving or writing anything, naming R and the
  perls considered: the current one and the three newest installed, with a count of the
  older ones left out (PER-156). `BEAD_NO_PERL_DOWNLOAD` stops this before the release list is
  fetched. R compares as CPAN::Meta does, as decimal numbers: `5.36` is 5.360, so
  `>= 5.36, < 5.38` matches no 5.36.x; `>= 5.036, < 5.038` or `v5.36.0` does. env.json's
  `perl.requires` records R (null for none), so exec and run select the same perl from it
  without evaluating the cpanfile while env.json's `inputs` match the cpanfile.
- `bead perl COMMAND --help` (or `-h`, or `bead help perl COMMAND`) prints that command's help
  (`perls::command_help`) and does nothing else; an unknown option is refused rather than
  ignored. `bead perl find` with nothing pinned points to `bead perl pin VERSION`, and a version
  with no release to `bead perl list --available`.
- `carmel exec` and `carton exec` put the selected perl's bin (pinned or cpanfile-selected) first
  in PATH.
- The artifact repository is keyed by `<perl version>-<archname>`, so several perls share one
  `$BEAD_HOME`.

## The main CLI: Carmel-style projects

`bead` works the way Carmel does: modules are built into the artifact repository, a project is a
cpanfile plus `cpanfile.snapshot`, and nothing is copied into the project unless you ask for it.

The main CLI's commands (install, add, remove, update, package, exec, run) work only in a
project (PER-71): the nearest directory with a cpanfile, from the current one up, stopping
at a git root (a `.git` dir or file); a `$HOME/cpanfile` counts only when run in `$HOME`.
install/add/remove/update/package run from the project's root, so the snapshot, `.bead/`,
`local/` and `vendor/cache` are the root's from any subdirectory; exec and run stay in the
invocation directory but read the root's `.bead/env.json` and `.perl-version`. Outside a
project they say so and point to `bead init` and `bead cpanm`. `bead init` and `bead perl`
work anywhere, though `bead init` below a project's root (a cpanfile above, as
`find_project` looks, up to the Git root) refuses without `--force`: the nested cpanfile
would shadow the root's; `bead perl pin` writes the root's `.perl-version`.

Several cpanfiles (PER-143): `--cpanfile FILE` on every project command of the main CLI (add,
remove, update, install, exec, run, list, show, tree, diff, audit, package,
test-deps), or `PERL_CARMEL_CPANFILE`, names the cpanfile; a relative path is from the
invocation directory, and the file's directory is the project root, as before. Each
cpanfile has its own `FILE.snapshot` (+ `.sha256`), as Carton and Carmel name it, and its own
installed state: `.bead/` (env.json, Bead/Setup.pm) for the root's `cpanfile`,
`.bead/projects/<id>/` for another, `<id>` its path from the root with `%` and `/` escaped
(not its basename or a content hash). So the feature selection, Setup.pm and `bead run`'s
up-to-date check are per file, switching reinstalls nothing (the artifact repository is
shared), and exec reads only its own file's env.json: with none it fails, never falling back
to another's. `.bead/lock` stays one per root, so the project's installs (of any cpanfile)
run one at a time. A project has one `local/`: the main CLI's rollout writes `.bead-cpanfile`
(the cpanfile's path from the root) next to `.bead-rollout`; `--local` for another cpanfile
refuses it until it's removed (a lib from an older bead, with no `.bead-cpanfile`, counts
as the root `cpanfile`'s), install keeps only its own file's `local/` in sync, and exec
adds `local/` only when it's its own file's. All of these paths come from
`project_state::project()`. `bead carton --cpanfile`/`PERL_CARTON_CPANFILE` and `bead
carmel` keep their behaviour; a script's or a tool's environment ignores the named file,
`bead run --cpanfile FILE --with X` adds X to FILE's project, and `bead run --cpanfile`
with `--script` is an error. vendor/cache stays one per
root.

`bead add` looks up each module it's given without a source before it edits the cpanfile
(`App::check_add_names`, by an App of its own: the add's App reads the cpanfile after the
edit), and before it starts a project, with that project's bead.toml. It asks what a
task's lookup would (`Picker::has_release`): the indexes, then cpanmetadb and MetaCPAN
unless an index replaces CPAN, for the version asked, so a release a stale 02packages
lacks, or an older one only the history has, passes as the install would find it. A name
no index has fails the add with nothing
written. An index that can't be read isn't a miss: the install says so.

`bead add` outside a project starts one (PER-137) when the current directory is a Git root
(`.git` here) or empty (no entries but `.git`; dotfiles count), and isn't `$HOME`; not with
`PERL_CARMEL_CPANFILE` set. It writes the cpanfile `bead init` would and the same
`.gitignore` lines (at a Git root, only the missing ones), printing each file. If the add
fails or is interrupted (Ctrl-C, SIGTERM, SIGHUP) it removes what that run created: the
cpanfile, a new `.gitignore` or the lines it added, and a `.bead/` or snapshot that wasn't
there before (PER-189). On a signal the handler does it with plain system calls, prepared
beforehand (`runner::undo_on_signal`; `.bead/` by fork and exec of `rm -rf`). The handler
first sets `runner::interrupted`, after which the event output (`event::print_to`, the
status line's redraws and clears) stays off the terminal: the steps it killed fail, and what
the other threads would say about them ("No MYMETA file ... toolchain is too old?") isn't
news. Those writes count themselves in (`event::unless_interrupted`) before they check the
flag, and the handler waits up to 50ms for one in progress to end (it may be on the
handler's own thread), so a redraw that passed the check doesn't land after the handler's
lines. Direct `eprintln!`s outside the event output aren't held back. It clears the status
line before it says what it removed, so that goes on a line of its own.

- `bead install` with no arguments installs the project the way `carmel install` does: it
  resolves the cpanfile, builds what's missing into the artifact repository and writes the snapshot. There is
  no `local/`. `--frozen` (alias `--deployment`) installs only what the snapshot has.
- `bead install --local` does the same, then rolls the project out into its `local/`, next
  to the cpanfile. A project's copy only ever goes there (PER-207): `bead install -L DIR`
  is an error that points to `--local` and, for another directory, to `bead lib install -L
  DIR`, and `bead carmel rollout` takes no `--path` (Carmel's has none; `bead carton
  install --path` is Carton's own and stays). That leaves one lib per project to keep in
  sync, to mark and to pick for exec, and a second cpanfile no lib of its own.
  The rollout writes cpanm's install records (`<arch>/.meta/<dist>/install.json` and
  MYMETA.json, from the artifact's blib/meta) for `bead carton install` and `bead install
  --local`: Carton builds cpanfile.snapshot from them and drops every dist without one, so
  a later `carton install` over this `local/` would otherwise lose the dists it didn't
  install itself. `bead carmel rollout` writes none, as Carmel's rollout. The rollout
  mark says whether the lib has them, so a lib rolled out without them is rolled out again.
  The rollout's part of `local/` (`lib/perl5/`, `bin/`, `man/` and its marks) is replaced
  as a whole; nothing else in it is the rollout's, and it's never touched (Carton #248: a
  `notes.txt`, a `lib/App.pm`, the `vendor/cache` beside `bead carton install --path
  vendor`). A file in `bin/` or `man/` that no artifact the old `.bead-rollout` lists
  installed (their manifests say which) is moved into the new lib, unless the new one has
  that path; an artifact that's gone since leaves its files unknown, so they're kept.
  `local/` must be new, empty, or made by an earlier rollout
  (it has a `.bead-rollout` file listing its artifacts, or Carmel's `.carmel`; an install
  that would write the same list leaves it alone). The list has each artifact's path and
  when it was imported (its file list's modification time), so a build made again at the
  same path is rolled out again (PER-150). `bead exec` puts `local/` first whenever it's
  this cpanfile's rollout: every install of the cpanfile keeps it in sync. A `local/` an
  installer made is taken over too (what Carton and cpanm -L leave: in `lib/`, `bin/`,
  `man/` and `share/`, only files under `lib/perl5/` or listed in one of its `.packlist`s;
  other entries beside those don't count),
  the same rule as `bead carton install` and `bead carmel rollout`: the directory is the
  project's own `local/`, not a lib somewhere else (PER-201 refused these while `-L DIR`
  could name `~/perl5`). Only a `local/` with other files there (a `lib/Project.pm`, a
  `bin/mine`) is refused, before anything is built or written, the snapshot, its
  checksums and `.bead/env.json` included; `bead lib install -L DIR Foo` adds to a lib
  and never replaces one. The new lib is built next to `local/` and its entries renamed
  into place (`swap_rollout`), with the old ones moved aside and put back if a rename
  fails, so a failed rollout leaves `local/` as it was and nothing beside it. The user's
  own files in `bin/` and `man/` are hard-linked into the new lib, and stay in `local/`
  until the swap. A rollout holds an flock on the directory that holds the lib (no lock
  file is made; the front ends take it too), so two at once run one after the other, and
  the second finds the first's mark. Under that lock, what a killed rollout left is
  cleared first (`recover_rollouts`): its `.local.tmp-<pid>` is removed, and a
  `.local.old-<pid>`, which means a swap that didn't finish, is put back. Only a
  directory a rollout made counts (`is_scratch`): that name with a process id, a real
  directory, holding the `.bead-rollout-scratch` file a rollout writes first; a
  `.local.old-backup` of the user's or a link is never read or removed (an empty directory
  with a rollout's name is, and one holding nothing but that file, empty: a rollout killed
  before it wrote the file, or between making it and writing it). The old entries
  are removed only once each is back in place: one that can't be put back is an error
  that names the directory, and the next run tries again. Without the lock (a file
  system that can't lock a directory) nothing is swept.
- `bead install --frozen --local` is the deploy step (`--deployment` is an alias, as in
  Carton). It never resolves or writes the snapshot, fails when there's none or
  the cpanfile needs something it doesn't pin, and builds whatever is missing from the
  artifact repository. `local/` gets the runtime requirements of the selected features and
  their runtime closure (`deploy_set`);
  `--with-test` and `--with-develop` add those phases' requirements. The install still
  builds and pins every phase, and `.bead/env.json`'s @INC keeps them, so `bead exec`
  (which puts a rolled-out `local/` first, then the artifacts) still finds test and develop
  tools. They aren't remembered: a later plain `bead install` re-syncs `local/` to the
  runtime requirements. A marked DIR (PER-148) is bead's: its modules are replaced
  wholesale, and a file added there by hand is kept (see above). Phases
  and features are kept apart (`requirements_without(phases, features)`, PER-189), so a
  cpanfile `feature 'test'` is neither the test phase for `--with-test` nor left out with
  it; `bead carton install --without` names both in one list, as Carton does. The names are cpanm's and cpm's `--with-develop` and cpm's `--with-test`; bead
  install's own `--test` runs tests. `bead carton install` keeps Carton's rule (everything
  but `--without` phases, and, as `cpanm --installdeps` does, the `on build` requirements
  too, which the snapshot then pins; Carmel and the main CLI leave build out) and `bead carmel rollout` Carmel's (the runtime, test and develop
  requirements and their runtime closure, as Carmel's rollout copies). There's no `bead rollout`: it was
  this command under a name that suggests Carmel's `rollout`, which builds nothing and dies
  when an artifact is missing. `bead rollout` now fails (exit 2) with a pointer to the
  install form; `bead carmel rollout` keeps Carmel's behaviour.
- `bead add Foo Foo@1.2 'Foo>=1.0,<2'` adds requirements to the cpanfile, the way `uv add`
  does, and updates a `requires` line that already exists.
  - `--test`, `--develop`, `--build`, `--configure` or `--phase P` writes into
    `on 'P' => sub { ... }`.
  - The project is installed afterwards. If that fails, or a signal (Ctrl-C) ends bead, the
    cpanfile is restored: the signal handler that forwards the signal to the builds writes
    the old bytes back with plain system calls before bead dies of it.
  - The arguments (options, versions, sources) are all checked before the cpanfile or a new
    project is written: `bead add --test --help` prints the help, and a range
    CPAN::Meta::Requirements can't read (`Foo@`, `Foo>=2,<1`) fails up front.
  - perl finds the statements, not a Rust reading of Perl: the shim's `--lines` mode says
    which line declares what (above). bead changes only such a line, and only when it is one
    plain literal statement: a keyword, a quoted module, an optional quoted (or numeric)
    version, `key => 'value'` options, `;`, and an optional comment. Anything else on that
    line (a variable, a loop, a statement modifier, two statements, a statement over several
    lines, a bareword module) is refused with `cpanfile:LINE: bead can't edit Foo there ...;
    change it by hand`. perl gives the first statement of an `if` block the `if`'s line, so
    after a line that opens a block the next code line is the one read.
  - add rewrites the phase's declaration in effect (the last one perl made, outside any
    feature), keeping its keyword (`test_requires`) and comment. A new runtime one goes after
    the last plain top-level, unindented runtime line (so never into an `if` or a feature),
    else after the comments the file starts with. Another phase's goes into the top-level
    `on 'P' => sub {` block: the shim gives the line the `on` statement ends on, a `}` line,
    and the opener is the line above it with no deeper indentation, if it's `on 'P' => sub {`
    alone; after the block's last plain declaration, or first in it. Otherwise a new block
    is appended. remove deletes every line declaring the module's requires, recommends and
    suggests, in every phase, feature and OS branch.
  - The edit is checked before it's written (`cpanfile_edit::verify`): the old and the new
    text are both evaluated, and
    the requirements must have changed exactly as asked (the phase's requirement for each
    added module, every requires/recommends/suggests of a removed one gone) with nothing else
    changed (other modules, their options, features, mirrors). Otherwise add and remove fail
    naming the modules, and leave the cpanfile as it is to be edited by hand.
  - A module given twice is an error; a version version.pm can't read (`Foo@1.0@2`) is
    refused up front; a bare module name is a module even when a directory of that name is
    there (`./Foo` names the directory). Local SOURCE paths are read from the directory bead
    was started in, then written relative to the cpanfile. `--build` and `--configure` say
    that the project install doesn't install what they add.
  - `bead audit --fix --force` widens the requirement in the phase that caps the fix.
- `bead remove Foo` drops `Foo`'s requires statements, and its recommends and suggests
  (PER-189), in any block, and installs.
- `bead exec CMD` runs against the artifact repository, with the project's perl. `bead run X` is uv's
  `run`: a script (`.pl`, `.t`, or a perl `#!`, whatever perl it names) or a perl switch
  (`-e`, `-MFoo`) goes to the project's perl, anything else runs as with exec. (Carmel's
  `run`, exec without replacing the process, isn't in the main CLI; `bead carmel run` keeps it,
  and reads carmel's options only up to the command or `--`: what follows is the command's, as
  with exec. Carmel took `--help`, `--version` and `-v` from anywhere on the line.)
- Security advisories (`audit.rs`): the CPAN Security Group's release file and live feed,
  both cached in `$BEAD_CACHE_DIR/audit`. The live feed's entry wins over the release file's
  for the same advisory, and takes the release file's `fixed_versions` (the feed has none)
  when the two give the same affected versions; otherwise its fixed versions stay empty
  (unknown), in the text report and in `--json`. `bead audit`, `audit --fix`, `update` and
  `list --outdated` ask for both again on every run, at once, sending back the ETag and
  Last-Modified the server gave (kept in `<file>.validators`; the live feed's nginx compares
  If-Modified-Since exactly, so the copy's mtime never got a 304), and asking for gzip,
  which bead decodes itself (ureq's gzip feature would also decode a `.tar.gz` a mirror
  sends as `Content-Encoding: x-gzip`). `bead diff` and `audit --offline` read the cache
  only; diff says nothing when there's none. `BEAD_NO_AUDIT=1` turns off the checks update,
  list --outdated and diff make; an explicit `bead audit` still runs. Installs (project,
  `lib install`, tools, front ends) don't check. After update, `audit --fix` and in
  list --outdated, a dist gets its own advisory line only when a newer release fixes some
  of them (or is affected too while the advisory names a fix): the dists with no newer
  release, or whose advisories no release fixes (affected range open above, no fixed
  range), get one line between them, `! N dists have advisories with no fixed release yet`,
  as they'd show on every run; `bead audit` lists each.
- Acknowledged advisories (PER-241): bead.toml's `[[audit.ignore]]` entries (`id`, `reason`
  required, `until` optional), one advisory id each, whichever dist it's on. Every command
  that reports advisories reads them through one place, `App::advisory_data`
  (`audit::load_data` with the project's bead.toml), and `Data::affecting` leaves the
  acknowledged ones out, so `bead audit`, `--fix` (no update for them, no exit 1), update's
  report, list --outdated and diff agree. `bead audit` says how many it left out
  (`N advisories acknowledged in bead.toml: ID (Dist Ver), ...`); `--json` lists them in
  `acknowledged` (id, dist, version, pathname, reason, until) and marks an advisory whose
  acknowledgement expired with `acknowledgement_expired`. `until` is a UTC date, and the
  acknowledgement ends as that day starts (`today >= until` reports it again, with `its
  acknowledgement in bead.toml expired on DATE`): a day early rather than a day late. An
  entry whose id affects no snapshot dist warns (`path:line`), unless a feed couldn't be read
  (the id may be in it). bead.toml only, committed and reviewed: no variable or flag, as with
  the other audit and integrity switches. The other checks stay quiet about what they left
  out; `bead audit` lists it.
- `bead list --outdated --dev` (PER-223, Carton #296): the snapshot's CPAN dists' newest
  developer releases (MetaCPAN maturity "developer": TRIAL and underscore versions), which
  02packages never lists, from MetaCPAN's release search (`cooldown::dev_releases`): one
  request per 50 dists, those at once, collapsed on the distribution and sorted by
  `version_numified`, so each dist's highest developer version comes back. One shows only
  when it's newer than both the pinned version and the newest stable release: under the
  dist's line when there's a newer stable release, or as a line of its own when the stable
  one is current. It's informational: it doesn't make the command exit 1 (CI shouldn't
  fail because a TRIAL exists), and the cooldown doesn't hide it, but one within the
  cooldown says so and gives the `--cooldown-exempt` hint, as stable releases do. The hint
  is `bead update Foo@VERSION`, which takes a developer release by its exact version. It's
  release data (`Service::ReleaseData`): with that refused (mirror-only with a DarkPAN),
  or no answer from MetaCPAN, `--dev` says it can't check and the rest of the output stays.
  Main CLI only (Carton has no outdated command).
- Scripts (PER-72), as `uv run` does with inline metadata: a script with a
  `=begin cpanfile` ... `=end cpanfile` POD block, or a run with `--script`, gets its own
  environment, in a project or not (the project's modules aren't in it), and `--with Foo>=1`
  adds to it; outside a project, `--with` alone makes one. In a project, `--with` alone adds
  to the project instead (below). It is a hidden project
  in `$BEAD_HOME/scripts/<hash>`, the hash of its cpanfile and the perl that would run it
  (`BEAD_PERL` as set, else the PATH perl through a plenv shim: its path, version and archname, so
  another perl gets another environment), installed with `bead install` (its output on
  stderr), then run as exec runs. The install runs in the environment's directory, where a
  plenv shim would read no `.plenv-version` and pick plenv's global perl, so it gets the
  caller's perl as `BEAD_PERL` (an absolute path, resolved in the caller's directory), unless
  `BEAD_PERL` or a `.perl-version` already names one; an install that still ends up built for
  another perl than the one that runs the script stops with an error naming both. A second run starts at once when the environment passes the
  project check `bead run` makes (env.json's inputs, the perl, every build it lists still in
  the artifact repository); otherwise it's installed again from its snapshot, saying why.
  `--refresh` resolves again. `--with` specs are read by `bead add`'s parser (`Foo`,
  `Foo@1.0`, `Foo>=1.0,<2`; `Foo~1.0` and bad names are refused). Outside a project, a script
  without a block gets core modules only. A block's relative `url`s and `file:` mirrors are
  made absolute against the script's directory before the environment is named, so they find
  the files next to the script, and the same block in two directories is two environments.
  `--script` is for `#!/usr/bin/env -S bead run --script`:
  perl hands a `#!` line without "perl" in it back to that interpreter, but only when its own
  argv[0] has "perl" in it (toke.c), so such a script runs under `perl -e 'exec { $^X }
  "bead-run", @ARGV' FILE`: it's perl's main program, with `$0`, `caller`, `__END__`'s DATA,
  FindBin and the exit status as `perl FILE` gives them. bead run's own `-q`, `-v` and `-vv`
  come before the script, and the install a run makes first follows them. The same goes
  for `bead run ./tool` when the file has a block or a `bead run` `#!` line, so bead doesn't
  run again from the `#!`; a file with a block and no `#!` runs with perl, not the shell, and a
  `bead run --script` `#!` gives it its own environment in a project too.
- `bead run --with` in a project (PER-139), with no block or `--script`: one environment of
  the project's modules and the extras, not two stacked module paths. The project is
  installed first as a plain `bead run` installs it; then a hidden project in
  `$BEAD_HOME/scripts/<hash>` gets the project's cpanfile (its relative `url`s and `file:`
  mirrors made absolute) followed by the `--with` lines, and starts from a copy of the
  project's snapshot. Every package the project's snapshot pins at a version is a resolver
  constraint `== version` (`Ctx::locked`), so the extras and their dependencies are added
  and nothing of the project's moves: a requirement it rules out is the resolver's conflict
  error, which names the snapshot's version ("the project's cpanfile.snapshot (Dist-1.0)")
  and the other requirement and who asked (`--with`, or the dist that requires it), and the
  run stops. There's no override; `bead add` puts the module in the project. The install
  uses the project's perl (env.json's, as BEAD_PERL, and the project root as the
  `.perl-version` base), its distroprefs (`Ctx::prefs_root`), its bead.toml and the feature
  selection its env.json records. Nothing is written into the project. The hash covers the
  environment's cpanfile (so the project's cpanfile and the extras), the project's snapshot,
  the features and the perl's path, version and archname: changing any of them is another
  environment, and the old one stays, as script environments do. Within one, the project
  check (inputs, perl, builds still there) reinstalls it, and `--refresh` resolves the
  extras again from the project's snapshot. Before the run, `check_layer` checks that every
  dist the project's snapshot pins is there at the same release, that no package of a
  project dist is also in a dist the extras added (one would hide the other on @INC), that
  the environment was built for the project's perl version and archname, and that every
  build on the project's @INC is on its @INC too (another build of an XS dist would load
  another .so); a failure stops the run. `--frozen` applies to the project's install.
  `--with` with a block or `--script` stays the script's own environment, the same in a
  project or not.
  `install` writes `.bead/env.json` (the artifacts' lib and script dirs, and the perl's
  dirs to hide: `Perl::hidden_inc`, the site dirs and the vendor dirs, Apple's Extras
  included, but not a vendor dir that's the core library or has a core module, its `.pm`
  or its `auto/` XS library (a split vendorlib/vendorarch install), that no other kept
  @INC dir has, as Fedora's packaged dual-life modules). exec sets PERL5LIB and PATH from
  it, plus `PERL5OPT=-MBead::Isolate`, an eight-line module that takes them off @INC so
  nothing outside the snapshot loads.
  Bead::Isolate's directory (bead's runtime, under BEAD_HOME) comes as a `-I<runtime>` ahead
  of `-MBead::Isolate` in PERL5OPT, so a program that clears PERL5LIB but keeps PERL5OPT
  still gets an isolated perl. perl splits PERL5OPT on whitespace, so when BEAD_HOME (or
  HOME) has a space in it PERL5OPT holds only the `-M` switch and the runtime is PERL5LIB's
  first entry instead; either way it's on @INC once. Configure steps' `-MBead::HasCompiler` follows the same rule,
  its directory first on their PERL5LIB. A `:` in the runtime's path can't be on PERL5LIB:
  exec and run refuse it and ask for another BEAD_HOME; configure steps go without
  Bead::HasCompiler. For the same reason the engine refuses, before it builds
  anything (`engine::lib_paths_fit`), a library with a `:` in its path (cpanm's and cpm's
  -l / -L, `bead lib install -l`/`-L`) and an artifact repository under such a BEAD_HOME:
  the build steps would see two wrong directories and miss installed dependencies
  (cpanminus #498).
  For the same reason the shell's PERL5LIB (a ~/perl5 local::lib) is dropped, not appended
  (BEAD_TRACE notes it; `BEAD_KEEP_PERL5LIB=1` appends it). The shell's PERL5OPT stays in
  front of Bead::Isolate's: it holds per-run switches such as `-d` or `-MDevel::Cover`.
  perl applies PERL5OPT's `-M` after the command line's, so when the command is a perl
  (`perl`, `perl5.x.y`, by name or path: `bead exec perl ...`, and everything `bead run` hands
  to perl, scripts and script environments included) exec also puts
  `-MBead::Isolate` first on its command line (perl reads PERL5OPT's `-I` and PERL5LIB
  before it runs any `-M`), and `perl -MFoo` can't load Foo from site_perl (PER-145). Under taint (`-T`/`-t` on the command line or the script's `#!`
  line) perl ignores PERL5OPT and PERL5LIB, so the runtime and the project's lib dirs come as
  `-I` too, and a
  `#!` `-T` the command line lacks is added, as the kernel would. Limits: a perl the program
  starts (`$^X -MFoo`, `system "perl -MFoo ..."`) gets only PERL5OPT, so its own `-M` still
  runs before Bead::Isolate (its `require`s are isolated); a hook that runs earlier would be
  `sitecustomize.pl`, which needs a perl built with `-Dusesitecustomize` and a file in the
  perl's own site lib, so bead doesn't use it. `-d:Foo` loads Devel::Foo through PERL5DB,
  before any `-M`; and a `#! -T` script exec'd directly (`bead exec ./script`) is started by
  the kernel with no PERL5LIB, as before (`bead run script` handles it).
  `bead carmel exec` appends the shell's PERL5LIB as Carmel does; `bead carton exec` sets
  PERL5LIB to local/lib/perl5 alone, as Carton does.
  `bead carmel` keeps Carmel's `.carmel/MySetup.pm`, Carmel::Setup (with its
  module map) and Carmel::Preload.
- `bead run` prepares the project; `bead exec` stays literal (PER-136). In a project, run
  first checks `.bead/env.json` against the project: its `inputs` (the sha256 of the cpanfile
  and of cpanfile.snapshot, null for none), its `perl` (version and archname, as exec's
  warning compares them), its `inc`/`path` builds (still in the artifact repository) and
  its `version` (`project_state::ENV_VERSION`, raised when what exec reads from it changes
  meaning: 2 when `hide_inc` took the vendor dirs off too; exec warns about an older one).
  When any differs, or there's no env.json, it runs `bead install` (output on stderr, the
  snapshot's versions, the last feature selection: env.json's `features`, and the pure-Perl
  choice: see "Pure-Perl builds"), after one stderr
  line saying why, that it installs with the snapshot's versions or writes the snapshot, and
  the features, before anything builds. `bead run --frozen` is `install --frozen`: no
  snapshot, or a cpanfile the snapshot doesn't cover, fails; pinned versions still fetch and
  build (it isn't offline). The check costs two file hashes and a stat per build, plus
  exec's perl check; the cpanfile isn't evaluated (env.json records its `requires 'perl'`). Installs (install, add, remove, update, reinstall, and run's) and the
  other commands that rewrite the snapshot (test-deps, audit --fix) take `.bead/lock`
  (flock; a second run waits, then finds the project installed). An install publishes its
  state once nothing else can fail, after the builds and the rollout (PER-154,
  `project::Publication`): cpanfile.snapshot.sha256, cpanfile.snapshot, Bead/Setup.pm and
  env.json are each written to a temp file beside it first, then renamed into place in that
  order (`atomic::publish`). A failed install, or one that can't write one of them, leaves
  all of them as they were; env.json, which records the snapshot's hash, is last, so a run
  or exec never sees a half-done install, and a crash between renames shows as a stale
  env.json (or a .sha256 hashing an archive the snapshot doesn't list, which `--frozen`
  refuses, saying to install without `--frozen` or restore both files). Every other cache
  and state file is written with `atomic::write_atomic` (a temp name unique per process,
  thread and call, then a rename). exec never installs and never goes online: with no env.json it says
  to run `bead install`; when the cpanfile, snapshot or a build changed, it warns. `bead
  carmel run`/`exec` and `bead carton exec`/`run` keep Carmel's and Carton's behaviour
  (neither installs).
- bead.toml (PER-144, `src/bead_toml.rs`): committed defaults for the main CLI's settings, read
  from the project root (the directory of the cpanfile `find_project` found, or of
  `--cpanfile FILE`) by `enter_project`, so only the main CLI's project commands see it; the front
  ends, script environments, `bead lib` and `bead tool` never do, a bead.toml alone doesn't
  make a project, and no parent directory's is merged. TOML (the `toml` crate, parser only),
  not YAML: YAML's implicit typing turns `5.40` into a number and `no` into false. A strict
  allowlist (`bead_toml::ENV`): `[install]` `cooldown`, `cooldown-exempt`, `features`,
  `test`, `distroprefs`, `disable`, `show-logs`, `configure-timeout`,
  `build-timeout`, `test-timeout`, `retries`, `index-max-age`, `pure-perl`;
  `[[index]]` and `[sources]` (package
  indexes, PER-239); `[perl]` `download`;
  `[exec]` `keep-perl5lib`; `[[audit.ignore]]` (no variable; see Acknowledged advisories).
  Any other key is an error with `path:line` naming what its table takes, and the ones that
  would weaken integrity or the audit (`no-integrity`, `no-audit`, `[audit]` `disable`,
  `force`) or run commands (hooks, `exec = "..."`) say they're refused. An `[[audit.ignore]]`
  entry without an id or a reason, with an unknown key, a `until` that isn't a calendar
  date (`2027-06-30`, a TOML date or a string), or an id given twice is an error too.
  `distroprefs` paths resolve from the file's directory, made absolute when parsed.
  Precedence: command line > environment > bead.toml > default (`bead_toml::pick`, which
  traces the winner), a higher layer's list replacing a lower one's (`--no-features`,
  `--no-test` clear the file's), the order npm uses (flags > `npm_config_*` > a project's
  `.npmrc`). Every key has a BEAD_ variable: the existing ones (`BEAD_COOLDOWN`,
  `BEAD_COOLDOWN_EXEMPT`, `BEAD_DISTROPREFS`, `BEAD_DISABLE`,
  `BEAD_SHOW_LOGS`, `BEAD_NO_PERL_DOWNLOAD`, `BEAD_KEEP_PERL5LIB`), the timeouts'
  (`BEAD_CONFIGURE_TIMEOUT`, `BEAD_BUILD_TIMEOUT`, `BEAD_TEST_TIMEOUT`), `BEAD_RETRIES`, and `BEAD_FEATURES`
  (comma list, set but empty clears), `BEAD_TEST` (1/0) and `BEAD_PURE_PERL` (1/0), which only the main CLI's project commands read,
  as bead.toml. A switch reads as `bead_toml::env_bool`: unset or
  empty says nothing, `0` is off (so `BEAD_SHOW_LOGS=0` overrides `show-logs = true`),
  anything else on. Indexes are the exception to "a higher layer replaces": the layers'
  lists join (see Package indexes). The settings live on the `Ctx` (`tests_on`,
  `inherited_features`, `distroprefs`, `show_logs`, `keep_perl5lib`, `pure_perl`, each
  worked out once), so the front ends' and scripts' environments, whose `Ctx::toml` is
  None, see only the variables, as before; `Ctx::project_at` gives every main CLI project
  a Config, empty when there's no file. Four are read below the install, where no `Ctx`
  reaches: `disable` (the engine, the rollout, unpacking, distroprefs), `perl.download`
  (perl selection), the cooldown (the Picker) and the step timeouts (the engine). They're a `Settings` (src/settings.rs):
  `Ctx::settings`, the project's bead.toml under the command line and the variables, handed
  to the engine and the Picker as `Options::settings` and passed to the rollout, unpacking,
  the artifact repository and `perls::resolve` from there; everything else gets
  `Settings::env()` (the command line and the variables alone). So nothing of a project's
  bead.toml is process-wide: a script's environment run from inside a project, the front
  ends and `bead lib` see only the variables, as with the other settings, while the
  environment `bead run --with` adds to a project takes the project's (`Ctx::toml` and
  `Ctx::settings`), as it builds as the project does. The distroprefs
  directories reach the engine as `Opts::prefs_dirs` (None: BEAD_DISTROPREFS), part of
  `distroprefs::for_project`'s cache key. Kept out of bead.toml: `BEAD_NO_AUDIT`,
  `BEAD_NO_INTEGRITY` (a committed file must not switch checks off), the per-machine
  `BEAD_HOME`, `BEAD_CACHE_DIR`, `BEAD_TOOL_BIN_DIR`, `BEAD_PERL` (`.perl-version` is the
  project's), `BEAD_TRACE`, `BEAD_EVENTS`, proxies, `SSL_CERT_FILE`, `SSL_CERT_DIR` and tokens.
  `--test`/`--no-test` are taken on
  every main CLI command that installs: install (clap), update and remove (`take_test`, out
  of the arguments before they're read as modules), run (its own options, for the install
  it makes first), and add, which takes only `--no-test` since its `--test` is the test
  phase. Each key resolves on its own
  (`cooldown::resolve`): the cooldown and its exemptions can come from different layers
  (bead.toml's cooldown with `--cooldown-exempt Foo`; `BEAD_COOLDOWN` with bead.toml's
  exemptions). A layer that sets a list replaces the lower ones' and never merges, so
  `--cooldown-exempt` replaces `BEAD_COOLDOWN_EXEMPT` (they used to be unioned); a list set
  empty clears them (`BEAD_COOLDOWN_EXEMPT=`, set but empty, is distinct from unset, and
  `--cooldown-exempt ''`), which is how a CI drops the project's exemptions. The cooldown
  in effect is checked at startup (`Settings::check_cooldown`: after `take_cooldown` for
  BEAD_COOLDOWN, in `enter_project` once bead.toml is read; not for exec), so a bad value
  fails the command before it does anything rather than at the first lookup; a bad value
  in a layer a higher one overrides is never looked at, and bead.toml keeps `cooldown` as
  written for that. `BEAD_COOLDOWN=` (set but empty) is unset; `BEAD_COOLDOWN=0` is the
  way to turn bead.toml's off. Under a cooldown, a release found on public CPAN (MetaDB,
  MetaCPAN, a public mirror's index; `indexes::public_cpan`) whose date MetaCPAN doesn't
  give counts as too new (PER-202): a fresh upload is in 02packages and on the mirrors
  before MetaCPAN's API has it. Before that, a release MetaCPAN gives no date (never indexed:
  a broken or very old upload, a name CPAN::DistnameInfo reads differently; or MetaCPAN
  can't be reached) is looked up in its author directory's CHECKSUMS on www.cpan.org
  (PER-238, `cooldown::checksums_date`), which lists every file still on CPAN, a minute-old
  upload too. Its `mtime` is a UTC day, read as that day's last second so a release never
  looks older than it is; the date goes in the same cache as MetaCPAN's. Each directory's
  file is fetched once a run, when first needed, and held in memory (one cell a directory, so
  the Picker's workers wait for one request); it's parsed as a literal, never run in perl,
  and its PGP signature isn't checked (it comes over https). It follows the release-data
  source policy as MetaCPAN does (nothing under --cached or mirror-only with a DarkPAN).
  A release the file doesn't list isn't new (PAUSE lists an upload as it's made; mirrors
  can't be ahead of it): deleted from CPAN, it's on BackPAN only, which serves no CHECKSUMS
  (404 for every author directory tried). It isn't held back (`cooldown::NOT_NEW`) and
  nothing is cached for it. The risk taken is an upload that reaches 02packages before
  its CHECKSUMS entry, which would pass as old; PAUSE writes CHECKSUMS at upload, before
  it indexes, so that isn't expected. Only when the file can't be read (www.cpan.org unreachable, a
  404, not a CHECKSUMS file) does the release count as too new. A release from a DarkPAN mirror, which MetaCPAN never dates, is
  used as before, and its author's CHECKSUMS aren't asked for. Public CPAN is a
  fixed host list (`indexes::public_cpan_host`): a regional or any other mirror is treated
  like a DarkPAN for unknown dates, so an upload whose date isn't known yet passes the
  cooldown there (a dated one is still held back); telling regional mirrors from DarkPANs
  isn't attempted. An exemption entry matches the package name, or the dist name of the
  release that provides it (`cooldown::Policy::applies(module, dist)`: `Plack` covers
  Plack::Request), exactly, with no prefix or wildcard; where the dist isn't known yet
  (the lookahead) only the package name counts. bead.toml rejects an entry with a comma or
  whitespace (`path:line`, the key and the entry), and the command line and
  `BEAD_COOLDOWN_EXEMPT` reject a comma-separated name with a space in it; empty names in
  those comma lists are dropped (`''` is the empty list). env.json records
  `features_from`: `explicit` (`--feature`, `--all-features`, `--no-features`),
  `BEAD_FEATURES`, `bead.toml` or `default`; add, update and run keep an explicit selection
  and recompute an inherited one, and run's up-to-date check reinstalls when BEAD_FEATURES
  or bead.toml now selects other features than
  an inherited selection (an env.json from before counts a non-empty selection as
  explicit). `BEAD_TRACE` prints `setting TABLE.KEY = V (source)` for each. Not in it:
  requirements, the perl, mirrors, `frozen`/`cached`/rollout, jobs, paths, credentials; `audit.fail-on` is deferred (the audit fails on any open advisory).
- `bead install` takes no modules: it installs the project (uv's `uv sync`). Modules
  outside a project go through `bead lib install Foo` (the perl's site library), `-l DIR`
  (a local::lib, as cpanm -l) or `-L DIR` (self-contained, as cpanm -L): uv's
  `uv pip install`, RubyGems' `gem install` next to Bundler. A separate noun keeps
  `install`'s options meaning one thing, and `lib` covers both a perl and a local::lib
  (`global -l ~/perl5` would read as a contradiction). `bead install Foo`,
  `bead install -L DIR Foo` and `bead install -g Foo` point to `bead add` and
  `bead lib install`. (It was npm's shape first, `install Foo` = `add Foo` in a project,
  then `install -L DIR Foo` / `-g Foo` anywhere; either way `install` meant two things.)
  `bead cpanm` and `bead cpm install -L/-g` stay, with those tools' options and defaults.
- `bead lib` reuses `lib_install::install_with` (behind `bead cpm install -g`/`-L`) with its own policy
  (PER-138): the perl is `--perl`, `$BEAD_PERL` or PATH's (`Perl::find_unpinned`: no
  `.perl-version`, no cpanfile `requires 'perl'`; `bead cpm install -g` uses it too);
  `-l` and the site library aren't self-contained, `-L` is; an unwritable site library
  (lib, arch, bin or script dir) is refused before building, with no `~/perl5` fallback
  (cpm -g refuses one too, as cpm has no fallback, and installs into an active local::lib's
  install base, `cpm::implicit_install_base`, as cpm does); a directory with `.bead-rollout` or `.carmel` is refused (the next
  project install replaces it); under sudo with a `~/.bead` of another user's it refuses
  (root-owned files in their artifact repository). The shell's `PERL5LIB`, `PERL_MM_OPT`,
  `PERL_MB_OPT` and `PERL_LOCAL_LIB_ROOT` are removed from bead's environment first, so
  neither the installed-module checks (the perl's `@INC` as bead reads it) nor the builds see
  another library. Install records an upgrade replaced (`.meta/<old dist>`) are removed.
  `lib list` and `lib uninstall` read `<arch>/.meta/*/install.json` and `<arch>/auto/**/.packlist`.
  Uninstall refuses a .packlist with a path outside the destination's directories, keeps a
  file another .packlist lists, and never touches dependencies. Tests set
  `BEAD_TEST_SITE_DIR`, an install base that stands in for the site library (the real
  site directories are dropped from `@INC` then), so no real perl is installed into.
- `bead tool` (PER-140) is `uv tool`: `tool install App::Ack` puts the commands of
  App::Ack's distribution (only the root distribution's `Artifact::executables`, not its
  dependencies') on PATH, each tool in its own environment, so tools never share a
  resolution. On-demand use stays `bead run --with Perl::Tidy perltidy` (no `tool run`).
  A tool is a hidden project in `$BEAD_HOME/tools/<Dist>/`: cpanfile (the root spec and
  `--with` extras), cpanfile.snapshot, `.bead/env.json` and `Bead/Setup.pm`, a
  `.perl-version` holding the perl's path, and `tool.json` (spec, `--with`, the release,
  the perl's path, version and archname, the executables and the bin directory it owns).
  It is built with script.rs's environment code (`write_cpanfile`, `enter_env`,
  `install_quietly`), not the hashed `scripts/` cache. The perl is `Perl::find_unpinned`'s
  (`--perl`, `$BEAD_PERL`, PATH's; never a project's pin), recorded and kept: upgrades
  stay on it unless `--perl` rebinds them, `tool list` flags one that's gone, and `bead perl
  uninstall` names the tools that used it. A launcher is a POSIX sh script with a
  `# bead-tool: <Dist>` marker; it unsets PERL5LIB and BEAD_HIDE_INC, strips an inherited
  `-I<runtime> -MBead::Isolate` (or just `-MBead::Isolate`) from PERL5OPT (so tools run inside `bead exec`), and execs
  the recorded perl with `-I<tool>/.bead -MBead::Setup` and the script in the artifact
  repository (`-T` added when the script's `#!` has it; a non-perl script is exec'd
  directly). bead never replaces or removes a file without its marker for that dist unless
  `--force`. Install and upgrade build in `tools/.new-<pid>` and swap directories before
  writing launchers, so a failed build leaves the old tool working; a dist without
  executables is refused with `bead add`, `bead run --with` and `bead lib install`. The
  bin directory is `$BEAD_TOOL_BIN_DIR`, `$BEAD_HOME/bin` when BEAD_HOME is set, then
  `$XDG_BIN_HOME`, then `~/.local/bin`. list/upgrade/uninstall take a module, a dist or a
  command name; a bare lowercase name CPAN Meta DB doesn't know (`ack`) suggests
  `App::Ack`. The process-wide project root and pin (OnceLocks) mean one environment per
  bead process, so `tool upgrade` with several tools runs a child bead for each; `tools/.lock`
  serialises changes.

## Help and man pages

The main CLI's help has one source: the clap definitions (main.rs, libs.rs, tool.rs, and
help.rs for the commands that parse their own arguments: add, remove, update, diff,
test-deps, exec, run, perl). `-h` prints the short help (`about`, one line an option;
options marked `hide_short_help` are left out so it fits a terminal, at most 25 lines a
command, checked by a unit test), `--help` and `bead help CMD` the long one (`long_about`,
`long_help`, and `after_long_help`, which holds the examples). `bead help CMD` opens
`man bead-CMD` instead when stdout is a terminal and `man -w` finds the page, as `git help`
does. The commands that parse their own arguments have a clap command that takes them as
they are, and a doc-only `Args` struct in help.rs that `help::command()` adds for the help,
the man pages, their usage line in errors and the tip for a mistyped option.
`bead generate man DIR` (hidden) writes bead(1), bead-CMD(1) for every command and
subcommand of the main CLI, bead-toml(5) and bead-env(7), through clap_mangen and
roff. The last two render reference.rs's table of settings (environment variable,
bead.toml key, flags, default, description), which a unit test checks against the
BEAD_ variables the code reads, bead_toml's keys, and the variables the README names.

The front ends have no man pages: each has one short help page (help.rs
`front_end_help`), with typical commands, what's unsupported, the differences, and a
pointer to the tool's own documentation. It is what every help entry point of the front
end prints, with the exit status the tool uses (Carmel's help exits 1, as its
pod2usage(1); `carton help UNKNOWN` says "No documentation found").

## Details moved out of the README

### Build shortcuts (BEAD_DISABLE)

`BEAD_DISABLE` (bead.toml `install.disable`) takes `all` or a comma-separated list of
names, to narrow down a build that fails with bead but not with cpanm:
`BEAD_DISABLE=static,make-j` disables direct file copies and parallel make. bead-env(7)
documents `all`, `distroprefs` and `plenv-shim`; the others:

| Name | What bead normally does |
|---|---|
| `split-deps` | Start a build while modules needed only at run time are still installing. |
| `config-first` | Give priority to modules needed to run `Makefile.PL` or `Build.PL`. |
| `discover-first` | After those, give priority to running `Makefile.PL` or `Build.PL`, which finds more requirements. |
| `xs-first` | After those, give priority to builds that compile C code, which take longest. |
| `chain-first` | Among steps of the same kind, give priority to the one with the longest chain of unfinished distributions waiting on it. |
| `static-early` | Start installing a distribution's requirements while it configures, when its META says they can't change (`dynamic_config: 0`). |
| `lookahead` | Download and unpack the modules a distribution's META requires, and the ones they require, while other builds run. Nothing is built before it's needed. |
| `cc-probe` | Reuse the C compiler check across XS builds for the same perl and compiler. |
| `mm-shell` | Have MakeMaker create directories with `mkdir -p` instead of Perl. |
| `quiet-cc` | Suppress a repeated clang warning triggered by Perl headers. |
| `par-unpack` | Write several files at once while unpacking a tar archive. |
| `par-rollout` | Copy several builds into the install directory at once. |
| `distroprefs` | Apply your CPAN.pm distroprefs (README "Git, URL, and local sources"). cpanm doesn't read them. |
| `plenv-shim` | Have `bead run` and `bead exec` run the perl a plenv shim on `PATH` would pick, without the shim. |

### Tracing and events

| Variable | Effect |
|---|---|
| `BEAD_TRACE` | Set to `1` to print a timeline of each build on stderr: when it was downloaded, unpacked, ready to configure and build, waiting for a free build slot (with the estimated time of the chain waiting on it), and done; It also prints each bead.toml setting in effect and where it came from (the command line, the environment, bead.toml's line, or the default). |
| `BEAD_EVENTS` | Set to `json` to print bead's progress as one JSON object per line instead of the usual output, or `json:FILE` to also append it to FILE. For scripts and tests. |


The other internal variables (test hooks) are in reference.rs's `SETTINGS`, marked
`Kind::Internal`.

### Limits

- The build log keeps the first 1 MiB and the last 4 MiB of a command that prints more.
- `BEAD_RETRIES`: bead waits 1s, 3s, 9s, 27s and then 30s between tries.
- Cooldown: only a fixed list of hosts counts as public CPAN for release dates:
  www.cpan.org, cpan.org, cpan.perl.org, backpan.perl.org, cpan.cpantesters.org and the
  metacpan.org hosts. Any other mirror is treated like a DarkPAN for unknown upload dates.
- An unknown option fails `bead carton` (exit 255); cpanm's maintainers agreed that
  failing is better (cpanm #361, #604), but `bead cpanm` warns and goes on, as cpanm does.

### plenv shim

Without a pin, when `perl` on `PATH` is plenv's shim, `bead run` and
`bead exec` skip the shim, which costs about 40ms a run. bead picks the
version as plenv does (`PLENV_VERSION`, then `.perl-version` or
`.plenv-version` in `PLENV_DIR` or the current directory and up, then
plenv's global version) and puts that version's `bin` directory in the
command's `PATH` right before the shims, so the project's own `bin`
directories and whatever comes before the shims in your `PATH` still come
first. It also sets `PLENV_VERSION`, as `plenv exec` does. That's all bead
does in place of `plenv exec`: it runs no plenv hooks. A script that runs
`perl` or `prove` gets the same perl, and so does one that changes to another
directory first: the version is the one picked where bead started.

The shim runs as before when plenv would pick `system` or a version it
doesn't have (or one named with an extra `perl-` prefix, which plenv warns
about), when plenv has `exec` or `which` hooks, or when bead can't be sure of
plenv's choice. To turn this off, use `BEAD_DISABLE=plenv-shim`.

### What `bead exec` keeps off @INC

perl's core modules remain available. bead removes `site_perl`, where
globally installed modules live, from `@INC`, and the vendor directories where
an OS packages CPAN modules for its perl, such as macOS's
`/System/Library/Perl/Extras`. A vendor directory stays when it holds a core
module (its `.pm` or its compiled part) that no directory left on `@INC` has, as
Fedora's does for the core modules it packages apart from perl; the rest of that
directory then stays visible too. That holds for `-M` switches
and taint-mode (`-T`) scripts when bead starts the perl. A perl your program
starts itself, such as `$^X -MFoo`, can still load Foo from `site_perl` with
its own `-M`, though a `require` in its code can't.
