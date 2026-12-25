# bead

A fast CPAN installer and Perl project manager in one binary, by the author of cpanm,
Carton and Carmel. It's written in Rust and needs no Perl modules or shared libraries;
building still uses perl, make, and a C compiler for XS, as cpanm does.

bead is meant to be a good neighbor to the tools already in use:

* It installs a distribution the way cpanm does: it runs the dist's own `Makefile.PL`
  or `Build.PL` and `make` or `./Build`, and `-L DIR` writes cpanm's local::lib layout.
* It reads and writes the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel,
  so a project can switch between bead and those tools either way, and teammates can
  use different ones. It adds no new formats: `.perl-version` is plenv's, `vendor/cache`
  is Carton's, `local/` is cpanm's.
* `bead cpanm`, `bead carton`, `bead carmel` and `bead cpm` take those tools' own options.

```sh
bead init --perl 5.44     # cpanfile + .perl-version; downloads that perl if needed
bead add Plack            # adds it to the cpanfile, builds it, writes cpanfile.snapshot
bead exec -- plackup      # runs with exactly the cpanfile's modules, on the pinned perl
```

On a checkout of a project like this, `bead install` installs what
`cpanfile.snapshot` says. In CI, `bead install --frozen` also fails if the snapshot
doesn't match the cpanfile.

## What bead adds

Things cpanm, Carton, Carmel and cpm don't do, all working with the same cpanfile and
`cpanfile.snapshot`:

* **Integrity lock.** `cpanfile.snapshot.sha256` records each archive's sha256, and a
  download or build that doesn't match is refused, as `Cargo.lock` or `uv.lock` checks do.
* **Release cooldown.** `--cooldown 7d` (or `BEAD_COOLDOWN`) skips releases younger than that
  when picking versions, so a compromised or broken upload has time to be caught;
  `--cooldown-exempt Foo` lets an urgent fix through. See [Cooldown](#cooldown).
* **Security advisories.** `bead audit` checks the snapshot against the CPAN Security Group's
  data and exits 1 for CI; `bead audit --fix` takes the fixed releases. `bead update`, `bead
  list --outdated` and `bead diff` show which advisories a change fixes or brings in.
* **Reviewing updates.** `bead diff` lists what changed in the snapshot since a git ref, with
  each dist's new changelog entries, and `--code` diffs the code between releases. `bead tree
  --invert Foo` shows why Foo is in the tree.
* **Perls.** `bead perl install 5.44` downloads a prebuilt perl in seconds, and
  `.perl-version` pins it per project. See [Perls](#perls).
* **Scripts with their own modules.** A script can declare its modules in a POD block (`=for cpanfile Plack>=1.0`), and
  `bead run` gives it its own cached environment, as `uv run` does. See
  [Scripts](#scripts-bead-run).
* **Isolation.** `bead exec` puts exactly the project's modules on `@INC` and hides
  site_perl, so a module the cpanfile doesn't list can't be loaded by accident.
* **Overrides in the cpanfile.** A line for any module in the tree picks its version, a
  release, a patched tarball in the repo or a git fork, and a dist can take its own build
  flags. See [Overriding and patching dependencies](#overriding-and-patching-dependencies).
* **Optional features, uv style.** The snapshot pins every cpanfile `feature`; `bead install
  --feature NAME` installs one.
* **Speed.** Each dist is built once per perl into a shared artifact repository, and installs run
  in parallel: a project whose artifacts are all built installs in well under a second.

## How it works

Every distribution is built once per perl into a shared artifact repository,
`~/.bead/builds/<perl>-<arch>/<AUTHOR>/<Dist-Version>`. A project is a cpanfile plus
the set of artifacts that satisfy it, recorded in `cpanfile.snapshot`. Nothing is
copied into the project. `bead exec` puts that set on `@INC`, so modules the
cpanfile doesn't ask for can't be loaded by accident. This is Carmel's model. The site
library directories are hidden; a `PERL5LIB` you set yourself stays, after the project's
modules.

* `cpanfile.snapshot.sha256` locks the sha256 of every archive in the snapshot. Commit
  it with the snapshot. It's a separate file so that `cpanfile.snapshot` stays exactly
  what Carton and Carmel read. A download or an artifact whose archive doesn't match is
  refused, so every machine installs the same bytes. `BEAD_NO_INTEGRITY=1` turns it
  off.
* Every distribution is configured and built with its own `Makefile.PL`/`Build.PL` and
  `make`. Only dists whose META.json says `x_static_install: 1` are installed without
  them, as cpm does.
* The speed comes from scheduling: many distributions are fetched and built at once, a
  build starts while its runtime dependencies are still installing, and MakeMaker builds
  get `make -j`.
* Tests are not run unless you ask for them (`-t`), as with Carton, Carmel and cpm.
* Installing a project whose artifacts are already built takes well under 0.1s for
  a Plack-sized tree.

Installs of a whole dependency tree into an empty artifact repository, with tests off, on an Apple M5
Max with perl 5.34.1 (best of 3, archives already downloaded; cpm v1.0.1 with `-w18`):

| target      | bead  | cpm    |
|-------------|------:|-------:|
| Plack       | 1.28s |  3.12s |
| Moose       | 1.81s |  9.59s |
| Dancer2     | 2.58s |  6.27s |
| Dist::Zilla | 6.34s | 15.76s |

With nothing downloaded yet, bead takes 1.50s, 2.07s and 6.55s for Plack, Moose and
Dist::Zilla, against 11.99s, 12.41s and 55.8s for `cpanm -n`.

## Commands

These need a project: a cpanfile in the current directory or above it, up to the root of
a git checkout. Run from a subdirectory, they still keep the snapshot, `.bead/` and
`local/` at the project's root.

| command | what it does |
|---|---|
| `bead init [--perl VER] [--no-pin]` | writes a cpanfile and pins a perl in `.perl-version` (with no `--perl`, the newest perl bead installed); in a git checkout, adds `local/` and `.bead/` to `.gitignore` |
| `bead add Foo Foo@1.2 'Foo>=1.0,<2'` | adds requirements (`--test`, `--develop`, ... for other phases) and installs |
| `bead add ./patches/Foo-1.0.tar.gz`, `AUTHOR/Foo-1.0.tar.gz`, `https://.../Foo-1.0.tar.gz`, `https://github.com/me/foo.git@v1` | adds a dist from somewhere other than CPAN's index: writes `url`, `dist` or `git`/`ref` (`--ref` too). The module comes from a local dist's META, else from the name; `Foo::Bar=SOURCE` names it. Paths are written relative to the cpanfile, as `file:patches/Foo-1.0.tar.gz` |
| `bead remove Foo` | removes a requirement and installs |
| `bead update [Foo]` | moves the snapshot to the newest versions the cpanfile allows (all modules, or the ones named), and installs; then lists the security advisories the update fixed and those still open, each with the release that fixes it and what takes it (`bead add 'Foo>=2'`, or `--cooldown-exempt Foo` when the cooldown holds it back) |
| `bead install` | installs the project; `--frozen` installs exactly the snapshot |
| `bead install -L local` | ... and copies the modules into `local/`, for deploying without bead |
| `bead install --feature NAME` | ... with the cpanfile's `feature NAME` too (`--all-features`: all of them), as uv installs extras. `cpanfile.snapshot` pins every feature whichever are installed; `bead update` and `bead add` keep the last install's choice |
| `bead package` | copies the snapshot's archives, build tools included, into `vendor/cache` (like `carmel package` / `carton bundle`) |
| `bead install --cached` | installs the project from `vendor/cache`, downloading nothing: for hosts without CPAN access |
| `bead run app.pl` | runs a script (or `-e '...'`) with the project's perl and modules; any other command runs as with `bead exec` |
| `bead run --with Plack app.pl` | a script that declares its modules (a `=begin cpanfile` POD block), or a run with `--with`, gets its own cached environment, in a project or not, as `uv run` does; `#!/usr/bin/env -S bead run --script` runs it directly |
| `bead exec -- CMD` | runs CMD with the project's modules and perl. Like `bead run`, it replaces itself with CMD (exec), so a supervisor (runit, systemd, Server::Starter) gets CMD's own PID, signals and exit code |
| `perl -I.bead -MBead::Setup app.pl` | the project's modules in a plain perl, with no bead at run time (`use Bead::Setup;` in a script works too): `bead install` writes `.bead/Bead/Setup.pm`, which puts the artifacts' directories on `@INC` and takes site_perl off. The dists' scripts still need `bead exec` |
| `bead list` | lists the resolved distributions, by main module and version |
| `bead list --outdated` | dists with a newer release on CPAN: whether `bead update` takes it, or which version range (the cpanfile's, or another dist's) or the cooldown keeps it out; the security advisories that affect the pinned version, and whether the newer release fixes them; exits 1 if any, for CI |
| `bead audit` | checks `cpanfile.snapshot`'s dists against the CPAN Security Group's advisories: id, CVEs, severity, the affected and fixed versions. Exits 1 if any dist is affected, for CI. The data is the advisory release file (every advisory, those against C libraries a dist bundles among them) and the live feed MetaCPAN indexes (new CVEs first), cached for an hour; `--offline` uses the cache, `--json` prints JSON |
| `bead audit --fix` | takes the releases that fix the affected dists, as `npm audit fix` does: `bead update` for the ones the cpanfile's ranges allow (the cpanfile isn't touched); one the cpanfile caps below the fix gets its `bead add 'Foo>=X'` line, and `--force` runs it; one the cooldown holds back gets `--cooldown-exempt Foo`; one another dist caps, or with no fixed release, is listed. Exits 1 while any advisory is open |
| `bead test-deps [Foo]` | runs the dependencies' test suites (all, or the named ones) against exactly the project's set, in parallel (`-j N`, `--timeout SECONDS` per suite). The suites' own requirements (Test::Time...) are pinned in `cpanfile.snapshot`, so the next run tests against the same set; `bead install` keeps them, and `bead update` lets them go |
| `bead tree [Foo]` | the dependency tree, or the part under Foo |
| `bead tree --invert Foo` | what requires Foo, every path up to the cpanfile ("why is this here?"); a dist shown before ends in `(*)` |
| `bead show Foo` | Foo's version, distribution and artifact directory |
| `bead diff [REF]` | what changed in `cpanfile.snapshot` since git's HEAD (or REF; or between two snapshot files), the security advisories each change fixes or brings in (by CVE), and what each changed dist's changelog adds; `--no-changes` for the list and advisories only; `--code` (or `--code=Foo`) for the upgraded dists' code diff between releases |

`bead init` starts a project in the current directory. `bead perl list / install / pin /
find / uninstall` manages perls anywhere.

To install modules without a project, use the compatibility commands. They take those
tools' options and keep their defaults:

| command | what it does |
|---|---|
| `bead cpanm -nL DIR Foo` | installs Foo into DIR, as `cpanm -nL` does |
| `bead cpm install -L DIR Foo` | the same, as cpm does, building through bead's shared artifact repository |
| `bead cpm install -g Foo` | installs into the perl's site library |

### install, --frozen and --cached

`bead install` installs what `cpanfile.snapshot` pins. It doesn't move a pinned dist to a
newer release: only `bead update` does. The two options change different things, and can
be used together:

* `--frozen` doesn't let the snapshot change. Use it in CI and deploys, where the snapshot
  is the input.
* `--cached` doesn't download anything: archives come only from `vendor/cache`, written by
  `bead package`. Use it on hosts without CPAN access.

When the cpanfile and the snapshot agree, `bead install` and `bead install --frozen` install
the same thing. They differ when someone changed the cpanfile and didn't commit the new
snapshot:

| the cpanfile, against the snapshot | `bead install` | `bead install --frozen` |
|---|---|---|
| agrees with it | installs the snapshot | the same |
| asks for a newer version than the pin | takes it, rewrites the snapshot | fails (exit 1), naming the pin and the requirement |
| has a new requirement | adds it to the snapshot | fails (exit 1) |
| dropped a requirement | drops it from the snapshot | doesn't install it; the snapshot keeps it |
| (no `cpanfile.snapshot.sha256`) | writes it | warns, and installs without checking the archives |
| (no snapshot) | resolves everything, writes one | fails (exit 1) |

So in CI, `--frozen` catches a cpanfile change whose snapshot wasn't committed, instead of
testing versions nobody locked.

`--cached` alone works like `bead install`, with `vendor/cache` as the only source: a change
the cache can satisfy updates the snapshot, and one it can't fails ("isn't in
vendor/cache"). With `--frozen`, it installs exactly the snapshot from the cache.

| where | command |
|---|---|
| development | `bead install` (after a pull; `bead add` and `bead update` install too) |
| CI | `bead install --frozen` |
| deploy | `bead install --frozen`, with `-L local` if the app runs without bead |
| deploy without CPAN access | `bead package` where the project installs; ship `vendor/cache` with the project; `bead install --frozen --cached` on the host |
| deploy with each dist's own install step, without bead on the host | `bead package`; ship `vendor/cache`; `cpanm -L local -M file://$PWD/vendor/cache --installdeps .` on the host, or `carton install --cached` |

### One snapshot for several perls and platforms

Like Carton's, a snapshot leaves out a module the perl's core satisfies. With
`requires 'perl', '5.036'` in the cpanfile, a module only counts as core if every perl from
5.36 up has it in core at a version that satisfies the requirement. Otherwise the snapshot
pins it. So a snapshot written on perl 5.40 also installs with `--frozen` on 5.36, where
core is older. On every perl, the pin is installed even when that perl's core has a newer
copy, so all of them get the same version. If a release in the snapshot needs a newer perl
than `requires 'perl'` allows, `bead install` doesn't write the snapshot. It names the
release and the `requires` line that would keep an older one. Without `requires 'perl'`,
the snapshot is judged against the perl that writes it.

Some dists need other modules on other systems: File::HomeDir needs Mac::SystemDirectory on
macOS only. A snapshot written on macOS pins it, and Linux simply doesn't install it. To cover
a platform the snapshot wasn't written on, run `bead install` there once, for example in a CI
job, and commit what it adds. `bead install` keeps the pins another platform needs: an entry
stays as long as the cpanfile reaches it through the requirements the snapshot recorded. It
goes when the requirement that reached it is dropped, or when the dist that needed it moves
to another release. A cpanfile can branch on the OS itself:

```perl
requires 'Try::Tiny';
if ($^O eq 'MSWin32') { requires 'Win32::Console' }
```

`bead install` on Linux reads the cpanfile as macOS and Windows would too (with `$^O` set to
darwin and MSWin32), so it keeps Windows' pins. A line removed for every OS lets its pins go.
`--frozen` on a platform whose needs aren't in the snapshot says so.

### Scripts: bead run

`bead run app.pl` runs a script with the project's perl and modules. A script can instead
declare the modules it needs, in a POD block that perl skips:

```perl
#!/usr/bin/env -S bead run --script
use strict;
use Try::Tiny;
use JSON::PP;

=for cpanfile
Try::Tiny>=0.30
JSON::PP>=4.0

=cut

my $json = try { JSON::PP->new->canonical->encode({ ok => 1 }) } catch { "failed: $_" };
print "$json\n";
```

`bead run app.pl` (or `./app.pl`, with that `#!` line) installs those modules into an
environment of the script's own and runs it, as `uv run` does for a script's inline
metadata. The modules are built into the artifact repository once; the environment is cached under
`~/.bead/scripts/`, keyed by the block and the perl, so later runs start at once and
keep the versions they resolved. `--refresh` resolves them again, for newer releases.

Each line names a module, with a version range if it needs one (`DBI==1.643`, `Plack>=1.0,
<2`, `perl>=5.036`), the way `--with` takes it; several can share a line (`=for cpanfile DBI
Plack>=1.0`). A line in cpanfile syntax works too, for what a module name can't say:
`requires 'Foo', url => 'file:patches/Foo-1.0.tar.gz';`. The `=for` block ends at a blank
line; for a longer one with blank lines in it, use `=begin cpanfile` ... `=end cpanfile`.

`--with` adds modules for one run, with or without a block:

```sh
bead run --with Plack --with 'JSON::PP>=4' app.pl
bead run --with Data::Printer -e 'use DDP; p %ENV'
```

A script with a block, or a run with `--with`, gets this environment even inside a project,
and the project's modules aren't in it. Outside a project, a script with neither runs with
core modules only. Options go before the script; anything after it is the script's own.
The environment's versions aren't committed anywhere: for a lock that the team shares, make
the script part of a project.

### Perls

`bead perl install 5.44` downloads a prebuilt
[relocatable-perl](https://github.com/skaji/relocatable-perl) into `~/.bead/perls`
in seconds, with nothing to compile, and checks it against GitHub's sha256 digest. Older releases with no
published digest are trusted on first use, and refused if they change later.

These perls are used, in this order:

1. The perl given by `--perl` (`bead cpanm`, `bead cpm`; a project's perl is its pin).
2. `$BEAD_PERL`.
3. The nearest `.perl-version`, the same file plenv reads. `bead perl pin` writes the
   full version (`5.42.3`), as plenv names its perls.
4. If the perl on `PATH` doesn't satisfy `./cpanfile`'s `requires 'perl', '5.040'`, an
   installed perl that does.
5. The perl on `PATH`.

A pinned perl that isn't installed is downloaded. Perls that plenv and perlbrew have
installed are found too. `bead cpanm` uses only `--perl` or the perl on `PATH`, as cpanm does.

### Overriding and patching dependencies

A cpanfile line for a module applies wherever that module appears in the tree, not just
at the top: list a dependency's dependency to choose its version or where it comes from.

```perl
requires 'Test::Fatal';                 # which requires Try::Tiny 0.07 or later

requires 'Try::Tiny', '== 0.30';        # a version: everything that uses Try::Tiny gets 0.30
requires 'Try::Tiny', dist => 'ETHER/Try-Tiny-0.29.tar.gz';           # a release
requires 'Try::Tiny', url => 'file:patches/Try-Tiny-0.32-patched.tar.gz';  # your patched copy
requires 'Try::Tiny', git => 'https://github.com/me/Try-Tiny.git', ref => 'fix-x';  # a fork
```

`bead add` writes these lines for you: `bead add 'Try::Tiny==0.30'`, `bead add
ETHER/Try-Tiny-0.29.tar.gz`, `bead add ./patches/Try-Tiny-0.32-patched.tar.gz`, `bead add
https://github.com/me/Try-Tiny.git@fix-x`.

* A version has to fit what the other dists ask for. If it doesn't, the install stops and
  lists who asked for what.
* With `dist`, `url` or `git`, the module is built from there, and only that build is used,
  even if the artifact repository has another build of the same version. Another project that asks for
  plain `Try::Tiny` doesn't get your patched build.
* The pin covers the dist's other packages too. With `XML::SAX` pinned to a repo, a dist
  that requires `XML::SAX::DocumentLocator` gets that build, not CPAN's XML-SAX. Pin the
  dist's main module (the one named like the dist).
* To patch a dist: unpack it, make the change, pack it again (`tar czf`), and commit the
  tarball with the project. A `url` path is relative to the cpanfile, in every bead command including the cpanm, Carton and cpm modes: `file:patches/x.tar.gz` (as Perl's URI::file reads it), or a plain `patches/x.tar.gz`. bead also reads `file://patches/…` that way, but don't write it: to URI::file it names a host `patches`, and cpm reads it relative to the working directory. Only bead reads relative paths so far: Carton and cpm need `file:///` and an absolute path, and cpanm (1.7) and released Carmel ignore a cpanfile's `url` altogether.
* In `cpanfile.snapshot`, a `dist` pin is an ordinary entry, and its archive's digest goes
  into `cpanfile.snapshot.sha256`. A `url` or `git` build is named after its tarball or
  checkout (`Try-Tiny-0.32-patched`) with an empty `pathname:`, and has no digest line,
  since the tarball or the ref is in the cpanfile.
* Carton honors the same `dist` and `url` lines (through cpanm's Menlo), but not `git`.
  Released Carmel ignores all three: it resolves and builds from CPAN's index.

### Build options for one dist

A dist that needs flags to build (a library in a non-standard place, an `OPTIMIZE` level)
takes them on its line in the cpanfile, wherever it appears in the dependency tree:

```perl
requires 'DBD::mysql', '5.0',
  configure_args => 'LIBS="-L/opt/homebrew/lib -lzstd"',
  env => { MYSQL_CONFIG => "$ENV{HOMEBREW_PREFIX}/opt/mysql@8.4/bin/mysql_config" };
```

`configure_args` are added to its `Makefile.PL` or `Build.PL` (before a run's
`--configure-args`), and `env` is set for each of its build steps. A build made with options
is a separate artifact, kept under `PAUSEID@KEY/`. A project gets it only when its
cpanfile asks for the same options, and other projects keep using the plain build. The
snapshot doesn't record the options: they live in the cpanfile, which is committed. Carton
and Carmel ignore these keys, so the cpanfile still works there.

### Cooldown

`bead install --cooldown 7d` (also `add`, `update`, `bead cpm install` and `bead cpanm`), or
`BEAD_COOLDOWN=7d` for every run, skips releases uploaded less than 7 days ago when bead
picks a new version, and takes the newest older release on CPAN that fits. That gives the
community time to catch a compromised or broken upload. It never touches what
`cpanfile.snapshot` already pins, and never downgrades it, and an exact `== 1.0` is taken
as asked. `--cooldown-exempt Foo,Bar` (or `BEAD_COOLDOWN_EXEMPT`) lets an urgent fix through.
The longest cooldown is 7 days: that's long enough to catch a bad upload, and longer only holds fixes back.

Release dates come from MetaCPAN, cached for good, so a cooldown run needs to reach
MetaCPAN once per new release. Older releases come from MetaDB's history, which lists
BackPAN's too, and download from cpan.metacpan.org.

## Compatibility commands

`bead cpanm`, `bead carmel`, `bead carton` and `bead cpm` take those tools' own
options and commands. Symlinking `bead` to `cpanm`, `carmel`, `carton` or `cpm` and running
it under that name does the same. They run against the original tools' test suites in `xt/`.

`bead cpanm` installs the way cpanm does, one build per install. For speed without a
project, use `bead cpm install -L DIR Foo`: it builds through bead's shared artifact repository, so a
module built once is installed into the next lib instead of built again.

`bead cpm` covers `cpm install` and its common options, `--target-perl` included (core
modules and `requires 'perl'` are judged for that perl version, from Module::CoreList).
cpm.yml and `--sudo` aren't supported, nor are custom resolver or builder plugins.

Some behaviours were changed on purpose:

* `carton install` builds into the shared artifact repository and installs from there into `local/` with
  ExtUtils::Install, as Carmel's rollout does, instead of running each dist's `make install`.
  So `local/` has no `.packlist` files, and a dist's own install steps (Makefile install
  hooks, install-path overrides, `perllocal.pod`) don't run. One that matters: XML::SAX's
  parser list (`XML/SAX/ParserDetails.ini`) is written at install time, so without it
  XML::SAX falls back to its pure-Perl parser. `bead cpm` installs the same way (as cpm does
  by default; there are packlists); `bead cpanm` runs `make install`, as cpanm does.
* cpm refuses runtime-only circular dependencies; bead installs them.

### Git sources

A cpanfile `git` requirement (or a `.git` URL target) is cloned and built as if it were a
release tarball, so the ref must contain a buildable dist: a Makefile.PL or Build.PL, and
ideally META.json. bead doesn't run the author's release tool, so a Dist::Zilla
repository with only `dist.ini` won't build. Point `ref` at a branch or tag that holds the
built dist. Minilla repositories usually commit Build.PL and META.json and work as they are.
A git target's version isn't known before it's built, so `bead cpanm`
and `bead cpm` build it again on each install. A project reuses the build its snapshot records.

See [docs/DESIGN.md](docs/DESIGN.md).

## Migrating from Carton, Carmel or cpm

The cpanfile and `cpanfile.snapshot` stay as they are: run `bead install` in the project
and it installs what the snapshot pins. Then:

* Commit `cpanfile.snapshot.sha256`, which `bead install` writes next to the snapshot, and
  add `/.bead/` to `.gitignore` (`bead init` does that in a new project).
* bead builds every dist once into `~/.bead`. The first install builds the project again,
  even if Carmel's `~/.carmel` already has the builds; later projects reuse bead's.
* Teammates and deploy scripts that still run Carton or Carmel can keep doing so: they read
  the same snapshot. Or symlink `bead` to `carton`, `carmel` or `cpm` and keep the scripts
  unchanged (see [Compatibility commands](#compatibility-commands)).

From **Carton**:

| Carton | bead |
|---|---|
| `carton install` | `bead install` |
| `carton install --deployment` | `bead install --frozen` |
| `carton exec -- CMD` | `bead exec -- CMD` |
| `carton update [Foo]` | `bead update [Foo]` |
| `carton bundle`, then `carton install --cached` | `bead package`, then `bead install --cached` (the same `vendor/cache`) |

bead keeps the modules in its artifact repository, not in `local/`. Anything that expects `local/lib/perl5`
(a Docker image without bead, `perl -Ilocal/lib/perl5`) gets it from `bead install -L
local`. Carton installs every cpanfile `feature`; `bead install` only installs the ones named
with `--feature NAME` or `--all-features`, though the snapshot pins all of them.

From **Carmel**:

| Carmel | bead |
|---|---|
| `carmel install` | `bead install` |
| `carmel exec -- CMD` | `bead exec -- CMD` |
| `carmel update [Foo]` | `bead update [Foo]` |
| `carmel rollout` | `bead install -L local` |
| `carmel package` | `bead package` |
| `use Carmel::Setup;` in the app | `use Bead::Setup;`, run as `perl -I.bead app.pl` |
| `perl -Ilocal/lib/perl5 ...` after a rollout | the same, after `bead install -L local` |

A `local/` written by `bead install -L local` has no `local/.carmel`, so Carmel's own `carmel
exec` ignores it and loads its own builds; `bead carmel rollout` writes one, if a Carmel
teammate needs it.

From **cpm**:

| cpm | bead |
|---|---|
| `cpm install` (from a cpanfile, into `local/`) | `bead install`, and `bead install -L local` where something needs `local/` |
| `cpm install --feature NAME` | `bead install --feature NAME` |
| `cpm install -L DIR Foo`, `cpm install -g Foo` | `bead cpm install -L DIR Foo`, `bead cpm install -g Foo` (no project) |

cpm writes no lock; `bead install` writes `cpanfile.snapshot` and its `.sha256`, which the
project commits, so every machine and CI run installs the same versions (`bead install
--frozen` in CI). `bead cpm install` keeps cpm's behavior, options included, if you'd rather
not lock yet. cpm.yml, `--sudo` and resolver or builder plugins aren't supported.

## Environment

| variable | effect |
|---|---|
| `BEAD_HOME` | artifacts, perls and state (default `~/.bead`) |
| `BEAD_CACHE_DIR` | downloads and indexes (default `$BEAD_HOME/cache`) |
| `BEAD_PERL` | the perl to use, like `.perl-version` |
| `BEAD_BUILD_LOG_ON_FAILURE` | `1`/`0`: print the end of a failed build's log (default: when stderr isn't a terminal) |
| `BEAD_COOLDOWN` | `7d`, `12h` (at most 7d): skip CPAN releases younger than that when picking a version, as `--cooldown` does for one run (see below) |
| `BEAD_NO_INTEGRITY` | `1`: don't write or check `cpanfile.snapshot.sha256` |
| `BEAD_TRACE` | `1`: timestamped build timeline on stderr |
| `BEAD_DISABLE` | comma list, or `all`: turn off bead's departures from cpanm's build, to rule them out when a dist fails: `static` (`x_static_install`), `make-j`, `split-deps` (start a build before its runtime dependencies are installed), `cc-probe`, `par-rollout` (one perl process installs from the artifact repository instead of up to four), `config-first` (build slots go first to what a dist needs before it can configure), `mm-shell` (`MKPATH=mkdir -p` for MakeMaker Makefiles), `quiet-cc` (build steps tell clang not to print `-Wcompound-token-split-by-macro`, which perl's headers set off hundreds of times in a big XS dist), `par-unpack` (write an archive's files from several threads) |

## Building

```sh
cargo build --release      # target/release/bead
cargo test                 # unit tests
xt/bin/prove carmel -- t   # a ported suite: cpanm, carmel, carton or cpm
```
