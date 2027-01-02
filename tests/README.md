# Integration tests

`tests/cpanm`, `tests/carmel`, `tests/carton` and `tests/cpm` are the integration tests of
the tools Caravan replaces, ported to run against either Caravan or the original Perl tool.
`tests/caravan` is Caravan's own integration suite: Caravan's commands and behavior that the
original tools don't have, run against Caravan only.

| suite | from | test files |
|---|---|---|
| `tests/cpanm/t` | cpanminus `App-cpanminus/xt` @ c034dd1 (1.7907) | 75 (255 tests with the scratch perl, 130 without) |
| `tests/carmel/t` | Carmel `xt/cli` @ a56da38c | 46 |
| `tests/carton/t` | Carton `xt/cli`, plus 3 caravan-only (`carton_issues.t`, `bundle_cpanfile.t`, `perl_ceiling.t`) | 24 |
| `tests/cpm/t` | cpm (App::cpm) `xt` @ b6bb35f | 31 |
| `tests/caravan/t` | Caravan | 64 |

Each ported suite's directory is laid out like the original repo (`testdist/`, `xt/mirror*`), and
the tests run from it, so the `.t` files are unchanged apart from the harness line and the
small edits marked `# ported:`.

```
tests/bin/prove                          # all five suites against caravan (target/{release,debug}/caravan or $CARAVAN_BIN)
tests/bin/prove carton -- t/exec.t       # one suite, given files
CARAVAN_TEST_IMPL=orig tests/bin/prove      # against the real cpanm / carton / carmel / cpm (skips tests/caravan)
CARAVAN_TEST_RAMDISK=1 tests/bin/prove caravan -- -j18 -r t   # macOS: temp dirs on a RAM disk
```

The suites are bound by creating and removing files and processes more than by CPU. On
macOS, files made and removed in parallel cost far more on the system volume than on a RAM
disk, so `CARAVAN_TEST_RAMDISK=1` (or a size in MB; 4096 by default) makes an APFS RAM disk for
the run, puts `TMPDIR` and `CARAVAN_TEST_TMPDIR` on it, and ejects it at the end (it shows in
Finder while the run lasts; with `NO_CLEANUP` it's left out, as the kept dirs would go with it). The Caravan suite then takes about 15% less time at `-j12`, and
keeps getting faster up to `-j18` on an 18-core Mac, where on the system volume it doesn't.
`tests/.tmp`, the state shared between runs, stays where it is.

A whole suite (`t` among prove's arguments, and no single `.t` file) runs its slowest files
first, by the times prove saved in `tests/.tmp/<suite>.prove` the last time (`--state=slow,save`),
so a long file doesn't start last and run on alone. Remove the file to go back to name order.

If you set `CARAVAN_TEST_SHARD=2/3`, `tests/bin/prove` runs the second of three parts of each
whole suite: every third test file in name order, starting from the second. CI runs the
parts on separate machines (`.github/workflows/ci.yml`).

The real tools come from `CARAVAN_TEST_CPANM`, `CARAVAN_TEST_CARMEL` and `CARAVAN_TEST_CPM` (optionally with
`*_LIB`, a `:`-separated list of lib dirs for a checkout's lib/ and its deps), or from PATH. cpanm defaults to the fatpacked
`~/dev/cpanminus/App-cpanminus/cpanm`, the version the tests were written for.

## A clean environment, a clean tree

The caller's shell doesn't change results. `tests/bin/prove`, and `Caravan::Test` for a test
file run with plain `prove`, unset every `PERL*` variable (`PERL_CPANM_OPT`, `PERL5LIB`,
`PERL5OPT`, `PERL_MM_OPT`, `PERL_MB_OPT`, `PERL_LOCAL_LIB_ROOT`, `PERL_CARTON_*`,
`PERL_CARMEL_*`, `PERLBREW_*`, ...), every `CARAVAN_*` variable, the proxy variables
(`http_proxy`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, either case) and `PLENV_VERSION`
before any test runs. A test that needs one sets it itself. Kept, as the harness's inputs:
`CARAVAN_TEST_*`, `CARAVAN_BIN`, and where perls are installed (`PLENV_ROOT`, `PERLBREW_ROOT`).
`PERL5LIB` is set to the harness's own `tests/lib` and `tests/.deps`.

The tests don't change the source tree. Builds write into a dist's dir (`Makefile`,
`MYMETA.*`, `inc/`), so each cpanm test file runs from its own temp copy of the suite root
(`testdist/` copied, `t/` and `xt/` linked), removed at exit (kept with `NO_CLEANUP=1`).
Shared state goes to `tests/.tmp/`, which is ignored. A Carmel test file that deletes an
artifact from the shared repo (`use Caravan::Test::CLI 'carmel', removes_artifacts => 1`)
holds it alone; the others share it (a lock on `tests/.tmp/<tool>.lock`). After a full run,
`git status --porcelain --ignored tests/` lists only `tests/.deps/`, `tests/.tmp/` and
`tests/.scratch-perl/`.

## Logs are not part of the contract

Caravan's output and logs don't have to match the originals'. Where a test matched a log
line only to find out what happened (installed, skipped, failed), the assertion is
rewritten to check the effect, marked `# ported:`. The cpm harness has
`$r->installed` / `$r->installed_like(qr/.../)` for this. Assertions on log text that
remain are to be rewritten the same way as each feature lands.

## What Caravan has to provide for these tests

- `caravan cpanm|carmel|cpm <args>`: the compatibility front ends.
- Build logs in `$CARAVAN_HOME/work/<run>/`: `build.log` and each dist's `<Dist-Ver>.log`, holding
  the cpanm log lines the tests assert on (`Checking if you have ...`, `Found X ... doesn't satisfy`,
  `installed Foo-1.0`, `Unlink: ...`, ...). `Caravan::Test::last_run_log` reads the last run's
  (the real cpanm's `latest-build/build.log` with `CARAVAN_TEST_IMPL=orig`).
- `caravan debug find-build <Module> <requirement>`: prints the build-cache directory of the
  newest build that matches (the Carmel tests use it to delete an artifact).
- `caravan carmel exec` provides a compatible `Carmel::Preload`.

## Harness

- `lib/Caravan/Test/Cpanm.pm` replaces cpanminus's `xt/Run.pm` (`run`, `run_L`, `last_build_log`).
- `lib/Caravan/Test/CLI.pm` replaces Carton's and Carmel's `xt/CLI.pm`. tests/caravan uses it too: as `caravan` for the main CLI
  (`use Caravan::Test::CLI 'caravan'`, then `$app->run_ok("install")` runs `caravan install`), and as `carmel` or `carton` where
  a test is about that front end. The originals ran the
  tool in-process; this one runs a subprocess (exit status 255 for a die, as before).
- `lib/Caravan/Test/Snapshot.pm` is a strict, independent cpanfile.snapshot reader, used
  in place of `Carton::Snapshot`.
- The test suite's own deps go in `tests/.deps` (`tests/bin/setup-deps`). They are stripped from
  PERL5LIB for the tool under test.

## Safety

No test installs into the perl running the tests or into your perl library paths:

- cpanm tests use `-L $PERL_CPANM_HOME/perl5` (a temp dir), as before.
- The 39 cpanm test files that install into site_perl call `site_perl_required()`. They re-exec
  under a throwaway perl, `tests/.scratch-perl` (`tests/bin/build-scratch-perl`) or
  `CARAVAN_TEST_SCRATCH_PERL`, which must carry a `.caravan-scratch` marker and have its site lib
  inside its own root. `run` refuses a site install outside one.
  - No scratch perl at all: the tests are skipped, and `tests/bin/prove` ends with
    `*** N cpanm site-lib tests skipped: no scratch perl ***`. With
    `CARAVAN_TEST_REQUIRE_SCRATCH_PERL=1` (as in CI) they fail instead.
  - A scratch perl that is there but broken (doesn't run, site lib outside its root, no
    marker): the tests fail, with the reason. Remove it and build it again.
- `tests/caravan/t/old_perl.t` checks that every command refuses a perl older than 5.12. It uses
  `CARAVAN_TEST_OLD_PERL` or a 5.8 or 5.10 under plenv, and is skipped without one. Nothing is
  built with that perl.
- Tests that need particular releases on CPAN (`perl_ceiling.t`: a newest release that needs
  perl 5.999) build a stand-in with `Caravan::Test::Web`. With `CARAVAN_TEST_WEB=DIR`, Caravan reads
  MetaCPAN, cpanmetadb and cpan.metacpan.org from `DIR/<host>/<path>` (`src/cooldown.rs`;
  cpanmetadb's package and history lookups in `src/index.rs` too). If `DIR/public/<host>/modules`
  has a 02packages (`$web->public_index`), Caravan reads it as that CPAN host's index, for a
  project with no mirror or index (`src/http.rs`).
  `Caravan::Test::Web->new(signed => 1)` signs its `CHECKSUMS` with a key of its own, which
  `CARAVAN_TEST_PAUSE_KEY` (`$web->pause_key`) puts in place of PAUSE's. `checksums.t` does, and is
  skipped without `openssl`.
- Carmel tests work in temp dirs. The Carmel repo, Caravan's cache and cpanm's home go in
  `tests/.tmp/` (or a per-test dir with `TEST_CLEAN=1`), never in `~/.carmel` or `~/.cpanm`.

`tests/bin/build-scratch-perl [RELEASE]` (default 5.36.0.1) downloads a prebuilt perl from
[skaji/relocatable-perl](https://github.com/skaji/relocatable-perl) for this OS and CPU (macOS
or Linux, amd64 or arm64), and installs Module::Install into it (the testdists
`use inc::Module::Install` without bundling it). Nothing is compiled, and the perl is
relocatable, so moving the checkout doesn't break it. CI caches it by runner image, release
and the script's hash.

## Differential test against cpanm (`tests/diff/`)

Installs the most-depended-on CPAN dists with cpanm and with Caravan and compares the results
(PER-69). Not part of `prove`: it downloads hundreds of dists and takes minutes.

```
tests/diff/targets 400 > top.txt              # main modules of the top 400 dists by MetaCPAN river
tests/diff/run OUT cpanm top.txt              # cpanm -n into OUT/cpanm/l; also: caravan, caravan-off, caravan-cpanm
tests/diff/compare OUT/cpanm/l OUT/caravan/l     # dists, files and file contents that differ
tests/diff/loadtest OUT/caravan/l                # require every .pm with only that lib (site_perl off)
```

`caravan-off` is Caravan with `CARAVAN_DISABLE=all`: a difference that it shares with `caravan` comes
from Caravan's design, not from a feature that `CARAVAN_DISABLE` turns off. `caravan`/`caravan-off` run `caravan cpm` (store and
copy, as cpm: no install hooks); `caravan-cpanm` runs `caravan cpanm` (a real `make install`). Every mode resolves from www.cpan.org's 02packages
and has its own home and download cache under OUT. `run` installs in batches (200 targets
by default) under `ulimit -u` and `tests/bin/thread-guard`, because a single 1,970-target run
once reached ~7,800 threads and panicked macOS's kernel.

Expected differences: compiled objects (`.bundle`, `.so`) differ byte-wise between builds,
so `compare` only checks they exist. Caravan leaves dists needed only to configure, build or
test out of the lib; cpanm installs them.

### One dist at a time, against cpanm, cpm and Carton

`tests/diff/corpus` installs each target twice, with the real tool and with Caravan's front end
for it, and compares the two: the exit statuses, the installed dists (`.meta/*/install.json`:
version, pathname, provides), the `MYMETA.json` beside them, every file under the lib (which
there are, contents, permission bits), and for Carton the `cpanfile.snapshot` pins.

```
tests/diff/mirror OUT/mirror &                    # a pinned CPAN mirror on 127.0.0.1:8377
tests/diff/fixtures OUT/mirror                    # the failure-mode dists, into that mirror
tests/diff/targets 260 > top.txt
tests/diff/corpus OUT/run cpanm top.txt           # cpanm -L a/l X  against  caravan cpanm -L b/l X
tests/diff/corpus OUT/run cpm tests/diff/awkward.txt
tests/diff/corpus OUT/run carton top.txt          # carton install  against  caravan carton install
TEST=1 tests/diff/corpus OUT/test cpanm top.txt   # tests on
FRESH=1 tests/diff/corpus OUT/fail cpanm tests/diff/failures.txt
tests/diff/corpus OUT/opt cpanm tests/diff/options-cpanm.txt
tests/diff/summary OUT/run                        # match counts, and each difference
```

- `mirror` serves each path from www.cpan.org once and keeps it, so both tools see the same
  `02packages` and tarballs for the whole run. Both sides get `--mirror` and `--mirror-only`
  (cpm: `--resolver 02packages,URL`; Carton: `PERL_CARTON_MIRROR`).
- `pair` (what `corpus` runs for each target) starts both sides from an empty environment
  with `HOME` under OUT, the same perl (`PERL=`, default the one on PATH), and tests off
  unless `TEST=1`. A pair that matches has its libs removed; one that differs keeps them and
  its logs in `OUT/run/TOOL/TARGET/{a,b}` (a is the real tool).
- `awkward.txt`: Module::Build and Module::Install dists, XS, optional features, static
  install, configure and build chains, dists that need a newer perl. `failures.txt` and
  `fixtures`: a failing test, build or configure, a missing module, a range nothing meets.
  `options-cpanm.txt`, `options-cpm.txt`: option and target spellings.
- cpm comes from PATH or `CPM=` (the fatpacked script runs under any perl), Carton from PATH
  or `CARTON=`, cpanm as for the suites.

Differences that are known and accepted are in docs/DESIGN.md ("Known differences, left as
they are"). `compare` already leaves out what caravan carton doesn't write (`.packlist`,
`local/cache`).

## Differential test of version parsing and requirements (`tests/version-diff/`)

Caravan's `version.rs` and `requirements.rs` port version.pm and CPAN::Meta::Requirements
(PER-99). `run` parses every distinct version in an 02packages index, plus a list of edge
cases, with both, and checks requirement strings from stored builds' MYMETA.json files
against nearby versions:

```
tests/version-diff/run ~/.cache/caravan/.../02packages.details.txt.gz $CARAVAN_HOME/builds
```

It goes through `caravan debug version` (`--accepts` for requirements). Caravan parses leniently on
purpose ("1.23-TRIAL" is 1.23), so `perl-invalid` lines, strings version.pm rejects, are
expected; `different` and `caravan-invalid` ones are bugs.

`strings` compares the requirement strings Caravan prints with CPAN::Meta::Requirements' (PER-108),
on a built-in list or a file of `str REQ`, `tryadd REQ...` and `merge REQ...` lines. Strings CMR
dies on but Caravan reads (`1.2.3-TRIAL`, a component past 2^31-1) are expected differences.

```
tests/version-diff/strings [CASES]
```

## Differential test of CPAN::DistnameInfo (`tests/distname-diff/`)

`src/dist.rs` splits a PAUSE path into cpanid, filename, dist and version the way
CPAN::DistnameInfo does (PER-106). `run` reads 02packages lines (or bare paths) and
compares every distinct path with CPAN::DistnameInfo:

```
gzip -dc ~/.caravan/cache/sources/*/02packages.details.txt.gz | tests/distname-diff/run
```

All 45,289 paths match.

## Differential test of the static $VERSION reader (`tests/static-version-diff/`)

To check whether an installed module is new enough, Caravan reads its `$VERSION` without
perl when the line is a plain literal, and asks Module::Metadata otherwise (PER-112).
`run` checks every package in the given .pm files against Module::Metadata. A DYNAMIC
answer is never wrong (Caravan asks perl), only slower:

```
find ~/.caravan/builds -path '*/blib/lib/*.pm' | tests/static-version-diff/run
```

## Differential test of provides (`tests/provides-diff/`)

For a dist whose META has no `provides`, Caravan runs Parse::PMFile (shipped in Caravan, as cpanm
fatpacks it) on the dist's .pm files, in the dist's perl (PER-112). `run` compares that with
Menlo's own extract_packages, on dist directories, such as the store's builds:

```
ls -d ~/.caravan/builds/*/*/* | tests/provides-diff/run
```

Menlo isn't core: run it with a perl that has it. On the 1,121 PER-69 builds without
provides, all match.

## Differential test of META loading (`tests/meta-diff/`)

Caravan reads META.json, META.yml and MYMETA.* itself, upgrading v1 to v2 prereqs and cleaning
them as CPAN::Meta::Converter does. `run` compares `caravan debug meta` with
`CPAN::Meta->load_file` (name, version, effective prereqs, optional features' prereqs):

```
find ~/.caravan/builds -maxdepth 4 \( -name 'META.*' -o -name 'MYMETA.*' \) | tests/meta-diff/run
```

A file CPAN::Meta rejects but Caravan reads is a difference too: Caravan is lenient on purpose.
On the 6,830 PER-69 META/MYMETA files, 3 differ, all in requirement strings (PER-108).

## Differential test of the static build (`tests/static-build-diff/`)

For an `x_static_install: 1` dist Caravan builds blib itself, as App::cpm::Builder::Static does
after Module::Build::Tiny (PER-110). `run` copies each dist dir twice, builds one with
`caravan debug static-build` and one with MBT's own `Build_PL` and `Build`, man pages on, and
compares the trees (paths, executable bits, contents, man page titles):

```
grep -l '"x_static_install" *: *"\?1' ~/.caravan/builds/*/*/*/META.json | xargs -n1 dirname | tests/static-build-diff/run
```

On the 271 PER-69 static dists, all match.

## Differential test of advisory matching (`tests/audit-diff/`)

`caravan audit` decides which advisories affect a version as CPAN::Audit does (PER-95). `run`
takes a CPANSA release file and, for every release version of every dist in it, compares
the advisories Caravan finds (`caravan debug audit-match`) with CPAN::Audit's (its installed
Version::in_range, with the current release's Query rules: any range of the list, fixed
versions excluded). It needs CPAN::Audit installed:

```
curl -sLO https://github.com/briandfoy/cpan-security-advisory/releases/latest/download/cpan-security-advisory.json
tests/audit-diff/run cpan-security-advisory.json
```

On the 2026-12-14 release, all 24,970 match (20,182 affected).

## Differential test of the cpanfile shim (`tests/cpanfile-diff/`)

Caravan evaluates every cpanfile with perl, through a shim that implements Module::CPANfile's
DSL with core modules only (PER-101). `run` loads cpanfiles with both and compares prereqs
and features:

```
find ~/dev -name cpanfile -not -path '*/local/*' | tests/cpanfile-diff/run
```

Module::CPANfile isn't core: run it with a perl that has it.
