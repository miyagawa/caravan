# bead

A fast CPAN installer and Perl project manager in one binary, with no runtime
dependencies. It also stands in for cpanm, Carmel and Carton.

```sh
bead init --perl 5.44     # cpanfile + .perl-version; downloads that perl if needed
bead add Plack            # adds it to the cpanfile, builds it, writes cpanfile.snapshot
bead exec -- plackup      # runs with exactly the cpanfile's modules, on the pinned perl
```

On a checkout of a project like this, `bead install` installs what
`cpanfile.snapshot` says. That is all a teammate or CI needs.

## How it works

Every distribution is built once per perl into a shared store,
`~/.bead/builds/<perl>-<arch>/<AUTHOR>/<Dist-Version>`. A project is a cpanfile plus
the set of store builds that satisfy it, recorded in `cpanfile.snapshot`. Nothing is
copied into the project. `bead exec` puts that set on `@INC`, so modules the
cpanfile doesn't ask for can't be loaded by accident. This is Carmel's model.

* `cpanfile.snapshot.sha256` locks the sha256 of every archive in the snapshot. Commit
  it with the snapshot. A download or a store build whose archive doesn't match is
  refused, so every machine installs the same bytes. `BEAD_NO_INTEGRITY=1` turns it
  off.
* Installing a project whose builds are already in the store takes about 0.05s.
* Dependencies are fetched and built in parallel.
* Pure-Perl distributions are built without running `make`.
* Tests are not run unless you ask for them.

Cold-store installs of a whole dependency tree on an Apple M5 Max, against
cpm v1.0.1 on the same machine:

| target  | bead | cpm  |
|---------|-------:|-----:|
| Plack   | 1.1s   | 2.7s |
| Moose   | 1.6s   | 8.4s |
| Dancer2 | 1.7s   | 5.4s |

## Commands

| command | what it does |
|---|---|
| `bead init [--perl VER]` | writes a cpanfile, pins a perl in `.perl-version`, adds `local/` and `.bead/` to `.gitignore` |
| `bead add Foo Foo@1.2 'Foo>=1.0,<2'` | adds requirements (`--test`, `--develop`, ... for other phases) and installs |
| `bead remove Foo` | removes a requirement and installs |
| `bead update [Foo]` | moves the snapshot to the newest versions the cpanfile allows (all modules, or the ones named), and installs |
| `bead install` | installs the project; `--frozen` installs exactly the snapshot |
| `bead install -L local` | ... and copies the modules into `local/`, for deploying without bead |
| `bead package` | copies the snapshot's archives, build tools included, into `vendor/cache` (like `carmel package` / `carton bundle`) |
| `bead install --cached` | installs the project from `vendor/cache`, downloading nothing: for hosts without CPAN access |
| `bead run app.pl` | runs a script (or `-e '...'`) with the project's perl and modules; `bead run CMD` is exec |
| `bead exec -- CMD` | runs CMD with the project's modules and perl |
| `bead install -L DIR Foo` | installs modules into DIR, local::lib layout, in a project or not (never edits a cpanfile: that's `bead add`) |
| `bead install -g Foo` | installs into the perl's site library, or `~/perl5` if that isn't writable (never edits a cpanfile) |
| `bead perl list / install / pin / find / uninstall` | manages perls |

### Perls

`bead perl install 5.44` downloads a prebuilt
[relocatable-perl](https://github.com/skaji/relocatable-perl) into `~/.bead/perls`
in about a second, and checks it against GitHub's sha256 digest. Older releases with no
published digest are trusted on first use, and refused if they change later.

These perls are used, in this order:

1. The perl given by `--perl`.
2. `$BEAD_PERL`.
3. The nearest `.perl-version`, the same file plenv reads.
4. A cpanfile `requires 'perl', '5.040'`.
5. The perl on `PATH`.

A pinned perl that isn't installed is downloaded. Perls that plenv and perlbrew have
installed are found too.

## Compatibility commands

`bead cpanm`, `bead carmel`, `bead carton` and `bead cpm` take those tools' own
options and commands. Linking `bead` to `cpanm`, `carmel`, `carton` or `cpm` and running
it under that name does the same. They run against the original tools' test suites in `xt/`.

`bead cpm` covers `cpm install` and its common options. cpm.yml, `--target-perl` and
`--sudo` aren't supported, nor are custom resolver or builder plugins.

Some behaviours were changed on purpose:

* Tests don't run by default in project installs.
* `carton install` builds into the shared store and copies from there into `local/`.
* cpm refuses runtime-only circular dependencies; bead installs them.

### Git sources

A cpanfile `git` requirement (or a `.git` URL target) is cloned and built as if it were a
release tarball, so the ref must contain a buildable dist: a Makefile.PL or Build.PL, and
ideally META.json. bead doesn't run the author's release tool, so a Dist::Zilla
repository with only `dist.ini` won't build. Point `ref` at a branch or tag that holds the
built dist. Minilla repositories usually commit Build.PL and META.json and work as they are.
A git dependency's version isn't known before it's built, so it's built again on each install.

See [docs/DESIGN.md](docs/DESIGN.md).

## Environment

| variable | |
|---|---|
| `BEAD_HOME` | store, perls and state (default `~/.bead`) |
| `BEAD_CACHE_DIR` | downloads and indexes (default `$BEAD_HOME/cache`) |
| `BEAD_PERL` | the perl to use, like `.perl-version` |
| `BEAD_BUILD_LOG_ON_FAILURE` | `1`/`0`: print the end of a failed build's log (default: when stderr isn't a terminal) |
| `BEAD_NO_INTEGRITY` | `1`: don't write or check `cpanfile.snapshot.sha256` |
| `BEAD_TRACE` | `1`: timestamped build timeline on stderr |

## Building

```sh
cargo build --release      # target/release/bead
cargo test                 # unit tests
xt/bin/prove carmel -- t   # a ported suite: cpanm, carmel or carton
```
