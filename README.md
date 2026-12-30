# Caravan

A fast CPAN installer and Perl project manager, written in Rust.

Caravan builds distributions in parallel, shares builds across projects, and downloads ready-to-use perls when you need them. It reads and writes the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel.

[Highlights](#highlights) · [Speed](#speed) · [Installation](#installation) · [Getting started](#getting-started) · [Commands](#commands) · [Documentation](#documentation) · [FAQ](#faq) · [License](#license)

## Highlights

- One binary that installs modules, manages projects, and manages perls, in place of cpanm, cpm, Carton, and Carmel. It needs no CPAN modules to run.
- [16 times faster](#speed) than `cpanm -L`, and about 5 times faster than `cpm`, installing Dist::Zilla from scratch.
- [Manages projects](#start-a-project) with `cpanfile` and `cpanfile.snapshot`, in the formats Carton and Carmel use, plus SHA-256 checksums for every archive.
- Builds each release once and reuses the build in every project on the same perl.
- [Runs any Perl script](#run-a-script) with the CPAN modules it needs, with no project and no setup: `caravan run --with Text::Table::Tiny report.pl`. A script can also list its modules itself.
- [Installs CPAN commands](#install-command-line-tools) such as `ack` and `perltidy`, each in an environment of its own.
- [Downloads and pins](#perl-versions) perl versions.
- Checks dependencies against the CPAN Security Group's advisories, and can hold back fresh releases for a [cooldown](https://caravan.cpanmin.us/commands/env#CARAVAN_COOLDOWN).
- Includes [`cpanm`, `cpm`, `carton`, and `carmel` aliases](#aliases-for-cpanm-cpm-carton-and-carmel) that run those tools' common commands as Caravan's, to make moving over easy.
- Runs on macOS and Linux.

Caravan is maintained by Tatsuhiko Miyagawa, the author of cpanm, Carton, and Carmel.

## Speed

Installing Dist::Zilla and its dependencies from scratch took **3.6 seconds** with `caravan install`: 16 times faster than `cpanm -L` and about 5 times faster than `cpm`. These measurements used an Apple M5 Max (18 CPUs), perl 5.34.1 for every tool, and tests off. Each time is the median of three runs.

| Seconds | caravan install | cpanm -L | cpm | carmel |
|---|---:|---:|---:|---:|
| Nothing downloaded or built | 3.6 | 58.2 | 18.0 | 61.5 |
| Fresh checkout, already built | < 0.1 | 58.2\* | 2.2 | 0.5 |

\* cpanm doesn't reuse builds, so it builds everything again. Times are rounded to 0.1 seconds.

## Installation

Caravan runs on macOS and Linux. Install it with the install script, Homebrew, or Cargo:

```sh
curl -fsSL https://caravan.cpanmin.us/install.sh | sh    # The install script
brew install miyagawa/tap/caravan                        # Homebrew
cargo install caravan-perl                               # From crates.io
```

The install script downloads the prebuilt binary for your machine, checks its SHA-256, and puts it in `~/.local/bin`. To install it somewhere else, pass `--dir DIR`, and to pick a release, pass `--version VERSION`: `curl -fsSL https://caravan.cpanmin.us/install.sh | sh -s -- --dir /usr/local/bin`. With Cargo, `cargo binstall caravan-perl` fetches the prebuilt binary instead of building it.

You can also download the binary yourself from the [GitHub releases page](https://github.com/miyagawa/caravan/releases). Releases have archives for macOS (Apple silicon and Intel) and Linux (x86_64 and aarch64). The Linux binaries are statically linked, so they run on any distribution. Each archive has a `.sha256` file next to it. Unpack the archive and put `caravan` on your `PATH`.

Check the install with `caravan --version`. If your shell can't find it, add `~/.local/bin` to your `PATH` (Cargo uses `~/.cargo/bin`). In GitHub Actions, use the [setup-caravan](#how-do-i-use-caravan-in-github-actions) action.

Then install the man pages: `caravan generate man DIR` writes them into `DIR/man1`, `DIR/man5`, and `DIR/man7` (for example `caravan generate man ~/.local/share/man`). Run it again after upgrading Caravan.

### Requirements

- **Perl 5.24 or newer is supported.** Perl 5.12–5.22 is expected to work (not tested in CI). Caravan refuses perl older than 5.12.
- **Build tools:** Caravan needs no CPAN modules, but building distributions requires `perl`, `make`, and a C compiler for XS modules. Caravan can download a prebuilt `perl` for you, on x86_64 and arm64 for both macOS and Linux. It also works with the system perl and with perls from perlbrew and plenv.
- **macOS:** We strongly recommend installing your own perl, with perlbrew, plenv, or `caravan perl install`, instead of using `/usr/bin/perl`.

## Getting started

### Run a script

Have a Perl script that stops with `Can't locate Text/Table/Tiny.pm in @INC`? Name the module with `--with`, and Caravan installs it for that script and runs it:

```console
$ perl report.pl
Can't locate Text/Table/Tiny.pm in @INC (you may need to install the Text::Table::Tiny module) ...

$ caravan run --with Text::Table::Tiny report.pl
Installed 5 dists in 457ms (built 5)
 + Ref-Util 0.204
 + Ref-Util-XS 0.117
 + String-TtyLength 0.03
 + Text-Table-Tiny 1.03
 + Unicode-EastAsianWidth 12.0
+------+---------+
| name | version |
+------+---------+
| perl | 5.34.1  |
+------+---------+
```

You need no cpanfile, no `sudo` and no local::lib setup, and the system perl's library stays as it is. The modules go into an environment under `~/.caravan`, and running the same command again installs nothing and uses the same versions. Repeat `--with` for more modules. One-liners work too: `caravan run --with JSON::MaybeXS -MJSON::MaybeXS -e 'print encode_json([1, 2])'`.

To keep the list with the script, so it runs without `--with`, put it in a `=for cpanfile` POD block:

```console
$ cat hello.pl
#!/usr/bin/env perl
=for cpanfile
Text::Table::Tiny
=cut

use Text::Table::Tiny 'generate_table';

print generate_table(rows => [['name', 'version'], ['perl', sprintf '%vd', $^V]], header_row => 1), "\n";

$ caravan run hello.pl
Installed 5 dists in 457ms (built 5)
 + Ref-Util 0.204
 + Ref-Util-XS 0.117
 + String-TtyLength 0.03
 + Text-Table-Tiny 1.03
 + Unicode-EastAsianWidth 12.0
+------+---------+
| name | version |
+------+---------+
| perl | 5.34.1  |
+------+---------+
```

The list ends at a blank line or at `=cut`. For a list with blank lines or comments, use `=begin cpanfile` … `=end cpanfile`. The next run installs nothing and uses the same versions. To make the script run on its own, start it with `#!/usr/bin/env -S caravan run --script`. See [`caravan run`](https://caravan.cpanmin.us/commands/run).

### Start a project

Caravan manages a project's modules with a `cpanfile` and a lock file, as Carton and Carmel do:

```console
$ git init -q myapp && cd myapp

$ caravan init --perl 5.44
Created cpanfile
Pinned perl 5.44.0 (~/.caravan/perls/5.44.0.1/bin/perl) in .perl-version
Created .gitignore with local/ and .caravan/

$ caravan add Plack
Adding Plack to cpanfile
Installed 36 dists in 347ms (all reused)
 + Plack 1.0057
 … and 35 more

$ caravan run -MPlack -e 'print "Plack $Plack::VERSION on perl $^V\n"'
Plack 1.0057 on perl v5.44.0
```

`caravan init --perl 5.44` pins the full version in `.perl-version` and downloads that perl if needed. Without `caravan init`, `caravan add` starts the project itself, with the perl on your `PATH`, but only at a Git root or in an empty directory, never in your home directory. `caravan add Plack` writes `requires 'Plack';` in the cpanfile, installs Plack and its dependencies, and writes two lock files:

- **`cpanfile.snapshot`** records the exact distribution versions, build tools included.
- **`cpanfile.snapshot.sha256`** records each CPAN archive's SHA-256, so Caravan can check the archives on later installs.

To start a server, run `caravan exec -- plackup app.psgi`. `caravan run` runs a Perl script or a one-liner, and `caravan exec --` any command, with the project's perl and modules, so you can leave `PERL5LIB` alone and skip activating a local::lib.

### Share with your team

Commit `cpanfile`, `cpanfile.snapshot`, and `cpanfile.snapshot.sha256` together, plus `.perl-version` if you pinned a perl and any patched archives the cpanfile uses, such as under `patches/`. Ignore `.caravan/` and `local/`. Ignore `vendor/cache/` too unless you keep CPAN archives in Git. A teammate's checkout then installs exactly the same versions:

```console
$ git clone -q https://github.com/example/myapp.git && cd myapp

$ caravan install --frozen
Up to date (36 dists)

$ caravan exec -- plackup app.psgi
```

`caravan run plackup app.psgi` does both in one step: `caravan run` installs the project first when it isn't installed or its install is out of date, and `caravan exec` never installs or goes online. Run `caravan install` again after a pull, a cpanfile edit or a change of perl.

In CI, `caravan install --frozen` leaves the snapshot as it is. It fails if the snapshot is missing or can't satisfy the cpanfile. If the checksum file is missing, it warns and installs without those checks. `caravan install` doesn't run your dependencies' tests: [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps) does. If you commit `.perl-version`, Caravan uses the CI's perl, or a Docker image's, when its version is exactly the pinned one (see the [FAQ](#my-project-pins-perl-version-for-plenv-which-perl-runs-in-ci-and-docker)).

### Existing project

In a checkout with a cpanfile, run `caravan install`. Keep your Carton or Carmel snapshot: Caravan uses the versions that still meet the cpanfile's requirements, and creates the snapshot if there's only a cpanfile. It adds `cpanfile.snapshot.sha256`; commit it. Teammates can keep using Carton, Carmel or cpm on the same snapshot. When one of them changes it, run `caravan install` and commit the changes to the checksums.

The first install may rebuild distributions you have in `~/.carmel`: Caravan keeps its own builds in `~/.caravan/builds/`. If your project uses forks, local sources or custom build options, check that each installer supports those cpanfile settings.

### Deploy

To run the app without Caravan, run `caravan install --frozen --local` on a machine with the same OS, architecture and perl as the host. It copies the snapshot's runtime modules into `local/` and never changes the snapshot. It builds whatever is missing first, so it needs no earlier install. Ship `local/` with the app, and start it with plain perl:

```sh
caravan install --frozen --local
perl -Ilocal/lib/perl5 local/bin/plackup app.psgi
```

`local/` is Caravan's: when the set of modules changes, Caravan replaces `local/lib/perl5` as a whole. To install modules into another directory, use `caravan lib install -L DIR`. For a Docker image, see the [FAQ](#how-do-i-build-a-docker-image).

To build without CPAN access, run `caravan package` after `caravan install`. It copies the CPAN archives, build dependencies included, and an index into `vendor/cache`. Ship `vendor/cache` with the project, and supply local, URL and Git sources separately. The host needs the right perl and build tools. There, `caravan install --frozen --cached` installs the recorded versions from those archives. Without Caravan, or if a distribution needs its own `make install` step, use cpanm with the same archives: `cpanm -L local -M file://$PWD/vendor/cache --installdeps .`. With Carton, use `carton install --cached`.

### Install command-line tools

Caravan installs commands from CPAN on your `PATH`, each with modules of its own, on the perl you choose:

```console
$ caravan tool install --perl 5.44 App::Ack
Installing App::Ack as a tool, for perl 5.44.0 (~/.caravan/perls/5.44.0.1/bin/perl)
Installed 2 dists in 416ms (built 2)
 + File-Next 1.18
 + ack v3.10.0
Installed ack v3.10.0: ack

$ ack --version
ack v3.10.0 (standard build)
Running under Perl v5.44.0 at ~/.caravan/perls/5.44.0.1/bin/perl
```

Add modules for one run with `caravan run --with`, without a project or a tool:

```console
$ caravan run --with JSON::MaybeXS -E 'use JSON::MaybeXS; say encode_json({perl => "$^V"})'
Installed 2 dists in 1.07s (built 2)
 + Cpanel-JSON-XS 4.86
 + JSON-MaybeXS 1.004008
{"perl":"v5.34.1"}
```

See [`caravan tool`](https://caravan.cpanmin.us/commands/tool).

### Perl versions

Caravan downloads [relocatable-perl](https://github.com/skaji/relocatable-perl) builds. It can also find and use the perls you already have from plenv, perlbrew, and `PATH`:

```console
$ caravan perl install 5.42
Downloading perl 5.42.2.0 (https://github.com/skaji/relocatable-perl/releases/download/5.42.2.0/perl-darwin-arm64.tar.gz)
Installed perl 5.42.2.0 into ~/.caravan/perls/5.42.2.0

$ caravan perl pin 5.42
Pinned perl 5.42.3 (~/.plenv/versions/5.42.3/bin/perl) in .perl-version

$ caravan run -e 'print "$^V\n"'
v5.42.3
```

`caravan perl pin 5.42` took plenv's 5.42.3, the newest 5.42 installed. plenv reads the same `.perl-version`: if plenv doesn't have that version, use `caravan run` or `caravan exec`, or `plenv install` it. See [`caravan perl`](https://caravan.cpanmin.us/commands/perl).

### Aliases for cpanm, cpm, Carton, and Carmel

`caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` take those tools' common commands and run the main CLI's command for each, so moving a script or a habit over is easy. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `caravan` binary. The output, the exit status and the settings are Caravan's:

```console
$ caravan cpanm -nL mylib Try::Tiny
Installed 1 dist into …/mylib (perl 5.34.1)
To use …/mylib in your shell:
  export PERL5LIB="…/mylib/lib/perl5${PERL5LIB:+:$PERL5LIB}"
```

That's `caravan lib install -L mylib Try::Tiny`. If an alias doesn't take an option, it refuses it and names what to use instead:

```console
$ caravan cpanm --scandeps Plack
caravan cpanm: --scandeps isn't supported. Use `caravan tree` or `caravan info` in a project, or `caravan lib info` or `caravan lib install --dry-run [-v]` outside one.
```

A Carton project needs no conversion. `caravan carton install` is `caravan install --local`, which reads the same snapshot and adds `cpanfile.snapshot.sha256`:

```console
$ caravan carton install
Installed 1 dist in 195ms (all reused)
 + Try-Tiny 0.32
Copied 1 dist into …/app/local
```

Each alias's page lists the commands it takes and what each one runs: [`caravan cpanm`](https://caravan.cpanmin.us/commands/cpanm), [`caravan cpm`](https://caravan.cpanmin.us/commands/cpm), [`caravan carton`](https://caravan.cpanmin.us/commands/carton), and [`caravan carmel`](https://caravan.cpanmin.us/commands/carmel), or `caravan help cpanm` in a terminal.

## Commands

Each command links to its page in the [command reference](https://caravan.cpanmin.us/commands/). In a terminal, run `caravan help COMMAND` or `man caravan-COMMAND`.

**Projects**

- [`caravan init`](https://caravan.cpanmin.us/commands/init): Create a cpanfile, and pin a perl with `--perl`.
- [`caravan add`](https://caravan.cpanmin.us/commands/add): Add requirements to the cpanfile and install them.
- [`caravan remove`](https://caravan.cpanmin.us/commands/remove): Remove requirements and reinstall.
- [`caravan install`](https://caravan.cpanmin.us/commands/install): Install the snapshot's versions (`--frozen` for CI, `--local` for deploys).
- [`caravan list`](https://caravan.cpanmin.us/commands/list): List the project's distributions, or newer releases with `--outdated`.
- [`caravan update`](https://caravan.cpanmin.us/commands/update): Install the newest versions the cpanfile allows.
- [`caravan diff`](https://caravan.cpanmin.us/commands/diff): Compare snapshots and read the changelogs.

**Run scripts and commands**

- [`caravan run`](https://caravan.cpanmin.us/commands/run): Run a script, a one-liner or a command, installing first if needed.
- [`caravan exec`](https://caravan.cpanmin.us/commands/exec): Run a command with the project's perl and modules.

**Inspect, audit and test dependencies**

- [`caravan tree`](https://caravan.cpanmin.us/commands/tree): Show the dependency tree, or why a module is there with `--invert`.
- [`caravan info`](https://caravan.cpanmin.us/commands/info): Describe a module's pin, requirements and what requires it.
- [`caravan look`](https://caravan.cpanmin.us/commands/look): Open a shell in a module's build directory.
- [`caravan audit`](https://caravan.cpanmin.us/commands/audit): Check the snapshot for security advisories, and fix them with `--fix`.
- [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps): Run the dependencies' test suites.
- [`caravan package`](https://caravan.cpanmin.us/commands/package): Copy CPAN archives into `vendor/cache` for offline installs.

**Outside a project**

- [`caravan lib`](https://caravan.cpanmin.us/commands/lib): Install, list, inspect and remove modules in a perl's site library or a local::lib.
- [`caravan tool`](https://caravan.cpanmin.us/commands/tool): Install CPAN commands on your `PATH`, each in an environment of its own.
- [`caravan perl`](https://caravan.cpanmin.us/commands/perl): List, download and pin perls.

**Settings**

- [Environment variables](https://caravan.cpanmin.us/commands/env) (`caravan help env`): Package indexes, logins, proxies, the cooldown, timeouts, and more.
- [`caravan.toml`](https://caravan.cpanmin.us/commands/toml) (`caravan help toml`): Project settings to commit next to the cpanfile.

## Documentation

The main CLI's commands take `-h` (short help) and `--help` (full help). Once the man pages are installed, `caravan help COMMAND` opens the command's man page on a terminal. Otherwise, it prints the full help.

The man pages start at `man caravan`. Each command has its own (`man caravan-install`, `man caravan-lib-install`), `man caravan-toml` covers `caravan.toml` keys, and `man caravan-env` covers environment variables. `caravan help toml` and `caravan help env` show the same pages. The same reference is on the website, at [caravan.cpanmin.us/commands](https://caravan.cpanmin.us/commands/).

[docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md) explains how Caravan works inside, and how it differs from the Perl tools it follows.

## Contributing

To build Caravan from source, install [Rust](https://www.rust-lang.org/tools/install) 1.95 or later:

```sh
git clone https://github.com/miyagawa/caravan.git
cd caravan
cargo build --release
cp target/release/caravan ~/.local/bin/
```

[tests/README.md](https://github.com/miyagawa/caravan/blob/master/tests/README.md) explains the integration suites: Caravan's own, and the suites of cpanm, Carton, Carmel, and cpm, ported to run against Caravan or the original tool. Run them with `tests/bin/prove` after `cargo build --release`. [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md) describes the code's layout and each part of Perl's toolchain that Caravan reimplements in Rust.

[CHANGELOG.md](https://github.com/miyagawa/caravan/blob/master/CHANGELOG.md) lists the changes in each release. If you make a change users will notice, add a file for it to [changes/](https://github.com/miyagawa/caravan/blob/master/changes/README.md) instead of editing `CHANGELOG.md`.

## FAQ

#### Why is it called Caravan?

Perl projects that travel well. A caravan travels as a group and carries everything it needs. Caravan does the same for a Perl project: it pins every CPAN dependency in `cpanfile.snapshot`, so the project arrives the same on your laptop, in CI and in production. The name also nods to Perl's camel, and keeps the "Car" of Carton and Carmel, the tools it follows.

#### What platforms does Caravan support?

macOS and Linux, on x86_64 and arm64. Caravan compiles for Windows, but that port is not finished or tested: `caravan perl install`, `caravan tool install`, and `--sudo` don't work there yet. See [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md).

#### Which perls does Caravan work with?

Perl 5.24 or newer is supported. Perl 5.12–5.22 is expected to work but is not tested in CI. See [Requirements](#requirements).

#### My project pins `.perl-version` for plenv. Which perl runs in CI and Docker?

The perl on `PATH`, when its version is exactly the pinned one. Commit `.perl-version` so plenv picks that perl on your machine. In CI with [actions-setup-perl](https://github.com/shogo82148/actions-setup-perl), or in a Docker image built on that perl version, Caravan uses the perl that's already there instead of downloading one.

If the versions differ, such as an image with 5.42.2 for a 5.42.3 pin, set `CARAVAN_PERL=system` on those machines to use the `PATH` perl anyway (`ENV CARAVAN_PERL=system` in a Dockerfile):

```sh
export CARAVAN_PERL=system
caravan install --frozen
caravan exec -- prove -lr t
```

The perl still has to meet the cpanfile's `requires 'perl'`. For a complete CI workflow, see [GitHub Actions](#how-do-i-use-caravan-in-github-actions). For the whole order in which Caravan picks a perl, see [`caravan perl`](https://caravan.cpanmin.us/commands/perl).

#### How do I use Caravan in GitHub Actions?

The [setup-caravan](https://github.com/marketplace/actions/setup-caravan) action installs Caravan on a Linux or macOS runner and caches its builds between runs:

```yaml
name: test
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v5
      - uses: shogo82148/actions-setup-perl@v1
        with:
          perl-version: "5.42.3"
      - uses: miyagawa/setup-caravan@v1
        with:
          perl-version: system
      - run: caravan install --frozen
      - run: caravan exec prove -lr t
```

- **Download:** the action fetches the Caravan release for the runner and checks its SHA-256 against the release's `SHA256SUMS`.
- **Perl:** with `perl-version: system`, Caravan uses the perl on `PATH`, here the one actions-setup-perl installed, whatever `.perl-version` says. If you give a version instead (`perl-version: "5.42"`), the action downloads that perl with `caravan perl install`, and you can drop actions-setup-perl. If you leave it out, Caravan picks the perl itself (see [`caravan perl`](https://caravan.cpanmin.us/commands/perl)).
- **Cache:** the action caches `~/.caravan/builds` and `~/.caravan/cache`, keyed on `cpanfile.snapshot`, the perl and the OS. When the snapshot changes, `caravan install` reuses the builds that still match. To turn the cache off, set `cache: false`.
- **Windows** isn't supported yet: Caravan doesn't publish a Windows release.

See the [action's README](https://github.com/miyagawa/setup-caravan#readme) for every input and output.

#### How do I build a Docker image?

To run your app without Caravan, install into `local/` on a machine with the same OS, architecture, and perl, then run plain `perl`:

```dockerfile
COPY cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 ./
RUN caravan install --frozen --local
COPY . .
CMD ["perl", "-Ilocal/lib/perl5", "local/bin/plackup", "app.psgi"]
```

When `cpanfile` or `cpanfile.snapshot` changes, Docker runs that step again in a fresh layer, without Caravan's build cache, so it builds every module again. To keep the cache between image builds, mount it with BuildKit, in place of the `RUN` line above:

```dockerfile
RUN --mount=type=cache,target=/root/.caravan/builds \
    --mount=type=cache,target=/root/.caravan/cache \
    caravan install --frozen --local
```

Then Caravan builds only the modules that changed and copies the rest into `local/` from the cache. `local/` holds copies, not links, so the image runs without the cache. Mount only `builds` and `cache`, not all of `~/.caravan`: if Caravan downloads a perl, it goes in `~/.caravan/perls`, which must stay in the image. If the image runs as another user, use that user's home directory in `target`.

Add `local/` and `.caravan/` to `.dockerignore`. If you commit `.perl-version`, Caravan uses the image's perl when the versions match exactly. If they don't, add `ENV CARAVAN_PERL=system` (see [above](#my-project-pins-perl-version-for-plenv-which-perl-runs-in-ci-and-docker)). To copy the test or develop modules into `local/` too, add `--with-test` or `--with-develop`. See [`caravan install`](https://caravan.cpanmin.us/commands/install).

#### How does Caravan relate to cpanm, Carton, Carmel, and cpm?

Caravan does their jobs in one binary. Its aliases (`caravan cpanm`, `caravan cpm`, `caravan carton`, `caravan carmel`) run their common commands as Caravan's, to make moving over easy. See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel).

#### How do I run a Perl script that needs CPAN modules?

Name the modules with `--with`: `caravan run --with Text::Table::Tiny report.pl`. You don't need a project, `sudo` or local::lib, and Caravan doesn't touch the system perl's library: the modules go into an environment under `~/.caravan`, and the same command again installs nothing. To keep the list with the script, so it runs without `--with`, put it in a `=for cpanfile` block. See [Run a script](#run-a-script).

#### Can my team keep using Carton, Carmel or cpm?

Yes. Caravan reads and writes the same `cpanfile` and `cpanfile.snapshot`, and keeps its checksums in a separate file. `cpm install` reads both files too, and installs the versions the snapshot pins. See [Existing project](#existing-project).

#### Should I commit `cpanfile.snapshot` in my CPAN module's repository?

You don't have to. The snapshot pins versions for development and CI, but people who install your module from CPAN never use it: their installer reads the requirements in the distribution's `META.json`.

To leave the snapshot out, add `cpanfile.snapshot` and `cpanfile.snapshot.sha256` to `.gitignore`. Then `caravan install` takes the newest releases the cpanfile allows, so CI finds out when a new release of a dependency breaks your module. Builds still come from `~/.caravan/builds/`, so it stays fast. If you build releases with Minilla, which packs only the files git tracks, the ignored snapshot stays out of the tarball too. With [setup-caravan](#how-do-i-use-caravan-in-github-actions), set `cache-dependency-path: cpanfile`, because the cache key comes from `cpanfile.snapshot` by default.

If you want development and CI to use fixed versions, commit the snapshot and run `caravan install --frozen` in CI. Then add a job that runs `caravan update` before the tests, so a breaking release still shows up.

`caravan install` installs the cpanfile's runtime, test, and develop requirements, as Carmel does. Like Carmel and cpanm's defaults, it skips `configure` requirements, `recommends`, and `suggests`. After an install, Caravan names the recommended and suggested modules it skipped. To install them for everyone, change the lines to `requires`. If they're optional, put the `requires` lines in a `feature` and select it with `--feature NAME`. If a development command needs one of them, list it under `on 'develop'`: for example, `minil` needs Module::Build::Tiny:

```perl
on develop => sub {
    requires 'Module::Build::Tiny';
};
```

#### Is this project vibe-coded?

AI agents wrote all of the code, but it took a lot of engineering experience to get it right. I'm the author of cpanm, Carton and Carmel. I know how these tools work inside, so I can tell when an agent gets something wrong and how it should be fixed.

I also made tons of decisions about how Caravan should work, and they often went against what the agents first proposed.

And I don't take the agents' word that it works:

- **Tests:** the integration tests include ones adapted from the cpanm, Carton, Carmel and cpm suites. CI runs them on every push to `master`.
- **Real CPAN distributions:** I installed the top 2,000 CPAN distributions with both cpanm and Caravan, and compared the results.
- **Daily use:** I've used Caravan in my own projects throughout its development.

## Acknowledgments

Caravan follows the behavior of [cpanm](https://metacpan.org/pod/App::cpanminus), [Carton](https://metacpan.org/pod/Carton), [Carmel](https://metacpan.org/pod/Carmel), and [cpm](https://metacpan.org/pod/App::cpm), and its integration tests are adapted from their suites. It reads `cpanfile` as [Module::CPANfile](https://metacpan.org/pod/Module::CPANfile) does, and version ranges as [CPAN::Meta::Requirements](https://metacpan.org/pod/CPAN::Meta::Requirements) does.

Caravan looks up releases on [MetaCPAN](https://metacpan.org) and [cpanmetadb](https://cpanmetadb.plackperl.org/), downloads perls from [relocatable-perl](https://github.com/skaji/relocatable-perl), checks advisories from the [CPAN Security Group](https://security.metacpan.org/), as [CPAN::Audit](https://metacpan.org/pod/CPAN::Audit) does, and applies [CPAN.pm distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions). Its Windows support is modeled on [uv](https://github.com/astral-sh/uv)'s.

## License

Copyright (c) 2026 Tatsuhiko Miyagawa.

Licensed under either of the [MIT License](https://github.com/miyagawa/caravan/blob/master/LICENSE-MIT) or the [Apache License, Version 2.0](https://github.com/miyagawa/caravan/blob/master/LICENSE-APACHE), at your option. Two parts come from other projects and keep their terms, the same as Perl itself: the embedded copy of [Parse::PMFile](https://metacpan.org/pod/Parse::PMFile) by Andreas König and Kenichi Ishigaki, and the test suites adapted from cpanm, Carton, Carmel and cpm. See [THIRD-PARTY.md](https://github.com/miyagawa/caravan/blob/master/THIRD-PARTY.md).
