# Caravan

A fast CPAN installer and Perl project manager, written in Rust.

Caravan builds distributions in parallel, shares builds across projects, and downloads ready-to-use perls when you need them. It reads and writes the same `cpanfile` and `cpanfile.snapshot` files as Carton and Carmel.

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

Caravan runs on macOS and Linux. Install it with the install script, Homebrew, or Cargo.

The install script downloads the prebuilt binary for your machine, checks its SHA-256 checksum, and puts it in `~/.local/bin`:

```sh
curl -fsSL https://caravan.cpanmin.us/install.sh | sh
```

If you want to install it somewhere else, pass `--dir DIR`. If you want a specific release, pass `--version VERSION`. For example: `curl -fsSL https://caravan.cpanmin.us/install.sh | sh -s -- --dir /usr/local/bin`.

With Homebrew:

```sh
brew install miyagawa/tap/caravan
```

With Cargo, from crates.io:

```sh
cargo install caravan-perl
```

To download the prebuilt binary instead of building it, run `cargo binstall caravan-perl`.

You can also download the binary yourself from the [GitHub releases page](https://github.com/miyagawa/caravan/releases). Each release includes archives for macOS (Apple silicon and Intel) and Linux (x86_64 and aarch64). The Linux binaries are statically linked, so they run on any Linux distribution. Each archive has a `.sha256` file next to it. Unpack the archive and put `caravan` on your `PATH`.

Run `caravan --version` to check the install. If your shell can't find `caravan`, add `~/.local/bin` to your `PATH` (or `~/.cargo/bin` if you used Cargo). If you use GitHub Actions, use the setup-caravan action: see the [GitHub Actions guide](https://caravan.cpanmin.us/guides/github-actions).

Then install the man pages by running `caravan generate man DIR` (for example, `caravan generate man ~/.local/share/man`). Caravan writes them into `DIR/man1`, `DIR/man5`, and `DIR/man7`. When you upgrade Caravan, run this command again.

### Requirements

- **Perl 5.24 or newer:** Caravan supports Perl 5.24 and newer. Perl 5.12–5.22 should work, though CI doesn't test those versions. If a perl is older than 5.12, Caravan refuses to use it.
- **Build tools:** Caravan needs no CPAN modules to run. When you build distributions, you need `perl` and `make`. If a module uses XS, you also need a C compiler. On macOS and Linux (x86_64 and arm64), Caravan can download a prebuilt `perl` for you. Caravan also works with your system perl and with perls from perlbrew and plenv.
- **macOS:** We strongly recommend that you install your own perl with perlbrew, plenv, or `caravan perl install`, instead of using `/usr/bin/perl`.

## Getting started

### Run a script

If a Perl script stops with `Can't locate Text/Table/Tiny.pm in @INC`, pass the module name with `--with`. Caravan installs the module for that script and runs it:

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

You don't need a `cpanfile`, `sudo`, or a local::lib setup, and Caravan leaves your system perl's library as it is. Caravan puts the modules in an environment under `~/.caravan`. When you run the same command again, Caravan installs nothing and uses the same versions. If you need more modules, repeat `--with`. You can also run one-liners: `caravan run --with JSON::MaybeXS -MJSON::MaybeXS -e 'print encode_json([1, 2])'`.

If you want to keep the module list with the script so you can run it without `--with`, put the list in a `=for cpanfile` POD block:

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

Caravan stops reading the list at a blank line or at `=cut`. If your list has blank lines or comments, use `=begin cpanfile` … `=end cpanfile`. To start the list from the script's `use` lines, run `caravan run --auto --write hello.pl`, then check what it wrote: it's a best guess. When you run the script again, Caravan installs nothing and uses the same versions. If you want to run the script on its own, start it with `#!/usr/bin/env -S caravan run --script`. See [`caravan run`](https://caravan.cpanmin.us/commands/run).

### Start a project

Caravan manages a project's modules with a `cpanfile` and a lock file, just like Carton and Carmel:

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

When you run `caravan init --perl 5.44`, Caravan pins the full version in `.perl-version` and downloads that perl if you don't have it. If you skip `caravan init` and run `caravan add`, Caravan starts the project itself with the perl on your `PATH`. Caravan only does this at a Git root or in an empty directory, and never in your home directory. When you run `caravan add Plack`, Caravan adds `requires 'Plack';` to the `cpanfile`, installs Plack and its dependencies, and writes two lock files:

- **`cpanfile.snapshot`**: Caravan records the exact distribution versions here, including build tools.
- **`cpanfile.snapshot.sha256`**: Caravan records each CPAN archive's SHA-256 checksum here, so it can check the archives on later installs. Before it records a new one, it compares the archive with the author's `CHECKSUMS` file on CPAN.

To start a server, write a PSGI app and run it with `caravan exec`:

```sh
cat > app.psgi <<'PERL'
my $app = sub {
    return [200, ['Content-Type' => 'text/plain'], ["Hello from perl $^V\n"]];
};
PERL

caravan exec -- plackup app.psgi
```

Open the address that `plackup` prints, and press Ctrl+C to stop the server. Use `caravan run` for a Perl script or a one-liner, and use `caravan exec --` for any command. Caravan runs both with the project's perl and modules, so you don't have to touch `PERL5LIB` or activate a local::lib.

### Share with your team

Commit `cpanfile`, `cpanfile.snapshot`, and `cpanfile.snapshot.sha256` together. If you pinned a perl, commit `.perl-version` too. If your `cpanfile` uses patched archives (such as under `patches/`), commit those as well. Ignore `.caravan/` and `local/`. If you don't keep CPAN archives in Git, ignore `vendor/cache/` too. When a teammate checks out the project, they can install the exact same versions:

```console
$ git clone -q https://github.com/example/myapp.git && cd myapp

$ caravan install --frozen
Up to date (36 dists)

$ caravan exec -- plackup app.psgi
```

You can do both in one step with `caravan run plackup app.psgi`. When you use `caravan run`, Caravan installs the project first if it isn't installed or is out of date. When you use `caravan exec`, Caravan never installs anything or goes online. When you pull changes, edit `cpanfile`, or change your perl, run `caravan install` again.

In CI, run `caravan install --frozen`. Caravan leaves the snapshot as it is, and it fails if the snapshot is missing or doesn't meet the `cpanfile`'s requirements. If the checksum file is missing and you use only the default index, Caravan prints a warning and installs without checking checksums. When you run `caravan install`, Caravan doesn't run your dependencies' tests. To run those tests, use [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps). If you commit `.perl-version` and the perl in CI or a Docker image matches that exact version, Caravan uses that perl (see the [FAQ](#my-project-pins-perl-version-for-plenv-which-perl-runs-in-ci-and-docker)). For complete workflows, see the [GitHub Actions guide](https://caravan.cpanmin.us/guides/github-actions).

### Existing project

If your project already has a `cpanfile`, run `caravan install`. Keep your Carton or Carmel snapshot. Caravan uses the versions that still meet the `cpanfile`'s requirements. If you only have a `cpanfile`, Caravan creates the snapshot. Caravan also adds `cpanfile.snapshot.sha256`, which you should commit. Your teammates can keep using Carton, Carmel, or cpm with the same snapshot. When a teammate changes the snapshot, run `caravan install` and commit the updated checksums.

The first time you run `caravan install`, Caravan may rebuild distributions you already have in `~/.carmel`, because Caravan keeps its own builds in `~/.caravan/builds/`. If your project uses forks, local sources, or custom build options, check that each installer supports those `cpanfile` settings.

For the commands you know from Carton, Carmel, cpanm and cpm, what works differently, and a checklist for a Carmel app that deploys with Docker, see the [migration guide](https://caravan.cpanmin.us/guides/migrating).

### Deploy

If you want to run your app without Caravan, run `caravan install --frozen --local` on a machine with the same OS, architecture, and perl as the host. Caravan copies the snapshot's runtime modules into `local/` and never changes the snapshot. If anything is missing, Caravan builds it first, so you don't need an earlier install. Ship `local/` with the app, and start it with plain perl:

```sh
caravan install --frozen --local
perl -Ilocal/lib/perl5 local/bin/plackup app.psgi
```

Caravan owns `local/`. When your set of modules changes, Caravan replaces all of `local/lib/perl5`. If you want to install modules into another directory, use `caravan lib install -L DIR`. If you are building a Docker image or deploying with Kamal, see the [Docker guide](https://caravan.cpanmin.us/guides/docker).

If you need to build without CPAN access, run `caravan package` after `caravan install`. Caravan copies the CPAN archives (including build dependencies) and an index into `vendor/cache`. Ship `vendor/cache` with the project, and supply any local, URL, or Git sources separately. The host needs the right perl and build tools. On the host, run `caravan install --frozen --cached`, and Caravan installs the recorded versions from those archives. If the host doesn't have Caravan, or if a distribution needs its own `make install` step, use cpanm with the same archives: `cpanm -L local -M file://$PWD/vendor/cache --installdeps .`. If you use Carton, run `carton install --cached`.

### Install command-line tools

Caravan installs commands from CPAN on your `PATH`, each with its own modules and on the perl you choose:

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

If you only need modules for one run, with no project and no tool, use `caravan run --with`:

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

relocatable-perl has builds for macOS and for glibc Linux (amd64 and arm64). On musl Linux, such as Alpine, Caravan doesn't download a perl: install one with `apk add perl`, and Caravan uses the perl on `PATH`. If the project pins a version in `.perl-version`, also set `CARAVAN_PERL=system`.

In this example, Caravan picked plenv's 5.42.3 for `caravan perl pin 5.42`, because it is the newest 5.42 installed. plenv reads the same `.perl-version` file. If plenv doesn't have that version, use `caravan run` or `caravan exec`, or install it with `plenv install`. See [`caravan perl`](https://caravan.cpanmin.us/commands/perl).

### Aliases for cpanm, cpm, Carton, and Carmel

You can run `caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` with those tools' common commands. Caravan runs the matching main command for each one, so moving a script or a habit over is easy. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `caravan` binary. The output, the exit status and the settings are Caravan's:

```console
$ caravan cpanm -nL mylib Try::Tiny
Installed 1 dist into …/mylib (perl 5.34.1)
To use …/mylib in your shell:
  export PERL5LIB="…/mylib/lib/perl5${PERL5LIB:+:$PERL5LIB}"
```

Here, Caravan runs `caravan lib install -L mylib Try::Tiny`. If an alias doesn't support an option, Caravan refuses it and tells you what to use instead:

```console
$ caravan cpanm --scandeps Plack
caravan cpanm: --scandeps isn't supported. Use `caravan tree` or `caravan info` in a project, or `caravan lib info` or `caravan lib install --dry-run [-v]` outside one.
```

If you're working on someone else's module, you can install its dependencies the way you do with cpanm, even when its repository has only a `Makefile.PL` or `Build.PL`. Caravan runs `caravan lib installdeps`. It reads the cpanfile if there is one. Otherwise it runs `Makefile.PL` or `Build.PL` and installs the requirements from the `MYMETA.json` that the script writes. It doesn't write a snapshot into the checkout:

```console
$ git clone https://github.com/jmcnamara/excel-writer-xlsx && cd excel-writer-xlsx
$ caravan cpanm -nL local --installdeps .
Running Makefile.PL in . to read its requirements
Installed 1 dist into …/excel-writer-xlsx/local (perl 5.34.1)
To use …/excel-writer-xlsx/local in your shell:
  export PERL5LIB="…/excel-writer-xlsx/local/lib/perl5${PERL5LIB:+:$PERL5LIB}"
  export PATH="…/excel-writer-xlsx/local/bin:$PATH"
$ prove -Ilocal/lib/perl5 -lr t
```

If you have a Carton project, you don't need to convert it. When you run `caravan carton install`, Caravan runs `caravan install --local`, reads the same snapshot, and adds `cpanfile.snapshot.sha256`:

```console
$ caravan carton install
Installed 1 dist in 195ms (all reused)
 + Try-Tiny 0.32
Copied 1 dist into …/app/local
```

To see which commands each alias accepts and what Caravan runs for each one, check [`caravan cpanm`](https://caravan.cpanmin.us/commands/cpanm), [`caravan cpm`](https://caravan.cpanmin.us/commands/cpm), [`caravan carton`](https://caravan.cpanmin.us/commands/carton), and [`caravan carmel`](https://caravan.cpanmin.us/commands/carmel), or run `caravan help cpanm` in a terminal.

## Commands

Each command links to its page in the [command reference](https://caravan.cpanmin.us/commands/). In a terminal, you can also run `caravan help COMMAND` or `man caravan-COMMAND`.

**Projects**

- [`caravan init`](https://caravan.cpanmin.us/commands/init): Create a `cpanfile`. Add `--perl` to pin a perl too.
- [`caravan add`](https://caravan.cpanmin.us/commands/add): Add requirements to the `cpanfile` and install them.
- [`caravan remove`](https://caravan.cpanmin.us/commands/remove) (or `caravan rm`): Remove requirements and reinstall.
- [`caravan install`](https://caravan.cpanmin.us/commands/install) (or `caravan i`): Install the versions from the snapshot (use `--frozen` for CI, or `--local` for deploys).
- [`caravan list`](https://caravan.cpanmin.us/commands/list): List the project's distributions. Add `--outdated` to see newer releases.
- [`caravan update`](https://caravan.cpanmin.us/commands/update): Install the newest versions the `cpanfile` allows.
- [`caravan prune`](https://caravan.cpanmin.us/commands/prune): Drop the pins in `cpanfile.snapshot` that this machine doesn't need.
- [`caravan diff`](https://caravan.cpanmin.us/commands/diff): Compare snapshots and read their changelogs.

**Run scripts and commands**

- [`caravan run`](https://caravan.cpanmin.us/commands/run): Run a script, a one-liner, or a command. Caravan installs first if needed.
- [`caravan exec`](https://caravan.cpanmin.us/commands/exec): Run a command with the project's perl and modules.

**Inspect, audit and test dependencies**

- [`caravan tree`](https://caravan.cpanmin.us/commands/tree): Show the dependency tree. Add `--invert` to see why a module is included.
- [`caravan info`](https://caravan.cpanmin.us/commands/info): Show a module's pinned version, its requirements, and what requires it.
- [`caravan look`](https://caravan.cpanmin.us/commands/look): Open a shell in a module's build directory.
- [`caravan audit`](https://caravan.cpanmin.us/commands/audit): Check the snapshot for security advisories. `caravan audit fix` upgrades what it can, and `caravan audit ack` acknowledges an advisory that doesn't affect your application.
- [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps): Run the test suites for your dependencies.
- [`caravan package`](https://caravan.cpanmin.us/commands/package): Copy CPAN archives into `vendor/cache` for offline installs.

**Outside a project**

- [`caravan lib`](https://caravan.cpanmin.us/commands/lib): Install, list, inspect, and remove modules in a perl's site library or a local::lib, or install a checkout's dependencies there.
- [`caravan tool`](https://caravan.cpanmin.us/commands/tool): Install CPAN commands on your `PATH`, each in its own environment.
- [`caravan perl`](https://caravan.cpanmin.us/commands/perl): List, download, and pin perls.

**Coding agents**

- [`caravan skill`](https://caravan.cpanmin.us/commands/skill): Print the skill file that tells Claude Code, Codex, and other coding agents how to use Caravan. `caravan skill install` puts a short skill where they look for skills.

**Settings**

- [Environment variables](https://caravan.cpanmin.us/commands/env) (`caravan help env`): Set package indexes, logins, proxies, the cooldown, timeouts, and more.
- [`caravan.toml`](https://caravan.cpanmin.us/commands/toml) (`caravan help toml`): Project settings that you commit next to `cpanfile`.

## Documentation

Pass `-h` to any main command for short help, or `--help` for full help. If you installed the man pages and run `caravan help COMMAND` in a terminal, Caravan opens the command's man page. Otherwise, Caravan prints the full help.

Start with `man caravan` to read the man pages. Each command has its own page (such as `man caravan-install` and `man caravan-lib-install`). Read `man caravan-toml` for the keys in `caravan.toml`, and `man caravan-env` for environment variables. You can also view those two pages with `caravan help toml` and `caravan help env`. The website has the same reference at [caravan.cpanmin.us/commands](https://caravan.cpanmin.us/commands/).

The [guides](https://caravan.cpanmin.us/guides/) walk through [migrating from Carton, Carmel, cpanm and cpm](https://caravan.cpanmin.us/guides/migrating), [testing in GitHub Actions](https://caravan.cpanmin.us/guides/github-actions), [deploying with Docker](https://caravan.cpanmin.us/guides/docker), and [how Caravan builds and runs your dependencies](https://caravan.cpanmin.us/guides/how-it-works). They're also in [docs/guides](https://github.com/miyagawa/caravan/tree/master/docs/guides).

[docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md) explains how Caravan works inside and how it differs from the Perl tools it follows.

## Contributing

To build Caravan from source, install [Rust](https://www.rust-lang.org/tools/install) 1.95 or later:

```sh
git clone https://github.com/miyagawa/caravan.git
cd caravan
cargo build --release
cp target/release/caravan ~/.local/bin/
```

[tests/README.md](https://github.com/miyagawa/caravan/blob/master/tests/README.md) explains the integration test suites. They include Caravan's own tests, plus the test suites of cpanm, Carton, Carmel, and cpm, adapted to run against either Caravan or the original tool. After you run `cargo build --release`, run the tests with `tests/bin/prove`. [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md) describes the code's layout and each part of Perl's toolchain that Caravan reimplements in Rust.

[CHANGELOG.md](https://github.com/miyagawa/caravan/blob/master/CHANGELOG.md) lists the changes in each release. If you make a change that users will notice, add a file for it in [changes/](https://github.com/miyagawa/caravan/blob/master/changes/README.md) instead of editing `CHANGELOG.md`.

## FAQ

#### Why is it called Caravan?

Perl projects that travel well. A caravan travels as a group and carries everything it needs. Caravan does the same for a Perl project: it pins every CPAN dependency in `cpanfile.snapshot`, so the project arrives the same on your laptop, in CI, and in production. The name also nods to Perl's camel, and it keeps the "Car" from Carton and Carmel, the tools it follows.

#### What platforms does Caravan support?

Caravan supports macOS and Linux on x86_64 and arm64. It compiles for Windows, but Windows support isn't finished or tested yet. On Windows, `caravan perl install`, `caravan tool install`, and `--sudo` don't work yet. See [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md).

#### Which perls does Caravan work with?

Caravan supports Perl 5.24 and newer. Perl 5.12–5.22 should work, though CI doesn't test those versions. See [Requirements](#requirements).

#### My project pins `.perl-version` for plenv. Which perl runs in CI and Docker?

If the perl on `PATH` matches the pinned version exactly, Caravan uses it. Commit `.perl-version` so plenv picks that perl on your machine. When you run in CI with [actions-setup-perl](https://github.com/shogo82148/actions-setup-perl), or in a Docker image built on that perl version, Caravan uses the perl that's already there instead of downloading one.

If the versions differ (for example, an image has 5.42.2 while `.perl-version` pins 5.42.3), set `CARAVAN_PERL=system` on those machines (or add `ENV CARAVAN_PERL=system` in a Dockerfile) so Caravan uses the perl on `PATH` anyway:

```sh
export CARAVAN_PERL=system
caravan install --frozen
caravan exec -- prove -lr t
```

That perl still has to meet the `requires 'perl'` requirement in your `cpanfile`. If you want a complete CI workflow, see [GitHub Actions](#how-do-i-use-caravan-in-github-actions). To see the full order Caravan follows when picking a perl, see [`caravan perl`](https://caravan.cpanmin.us/commands/perl).

#### How do I use Caravan in GitHub Actions?

Use the [setup-caravan](https://github.com/marketplace/actions/setup-caravan) action. It installs Caravan on a Linux or macOS runner and caches its builds between runs. Then run `caravan install --frozen` and `caravan exec prove -lr t`. The [GitHub Actions guide](https://caravan.cpanmin.us/guides/github-actions) has complete workflows, including one in a perl container, and covers choosing the perl, pinning the Caravan release, the cache and build logs.

#### How do I build a Docker image?

Install Caravan in the image, run `caravan install --frozen`, and start the app with `caravan exec`. Or run `caravan install --frozen --local` and start it with plain `perl -Ilocal/lib/perl5`. The [Docker guide](https://caravan.cpanmin.us/guides/docker) has the Dockerfiles, and covers the build cache, the image's perl, `.dockerignore` and deploying with Kamal.

#### How does Caravan relate to cpanm, Carton, Carmel, and cpm?

Caravan does the jobs of all four tools in one binary. With its aliases (`caravan cpanm`, `caravan cpm`, `caravan carton`, `caravan carmel`), you can run their common commands through Caravan, so moving over is easy. See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel).

#### How do I run a Perl script that needs CPAN modules?

Name the modules with `--with`, like `caravan run --with Text::Table::Tiny report.pl`. You don't need a project, `sudo`, or local::lib, and Caravan doesn't touch the system perl's library. Caravan puts the modules in an environment under `~/.caravan`. When you run the same command again, Caravan installs nothing. If you want to keep the list with the script so you can run it without `--with`, put it in a `=for cpanfile` block. See [Run a script](#run-a-script).

#### How do I use Caravan with a coding agent?

Run `caravan skill install`. Caravan puts a short skill in `~/.claude/skills/caravan` for Claude Code, and in `~/.agents/skills/caravan` for Codex and other agents that read `~/.agents/skills`. If you set `CLAUDE_CONFIG_DIR`, Caravan writes Claude Code's skill under that directory. When a task needs Caravan, the agent runs `caravan skill`, which prints the rules and commands for the Caravan you have installed, so the skill stays current when you update Caravan. If the agent doesn't pick the skill on its own, ask for it by name: `/caravan` in Claude Code, or `$caravan` in Codex.

To set it up for one project, run `caravan skill install --project` and commit the files it writes. If your agent doesn't read skills, tell it to run `caravan skill`.

#### Can my team keep using Carton, Carmel or cpm?

Yes. Caravan reads and writes the same `cpanfile` and `cpanfile.snapshot` files, and keeps its checksums in a separate file. When you run `cpm install`, cpm reads `cpanfile` and `cpanfile.snapshot` too and installs the versions pinned in the snapshot. See [Existing project](#existing-project).

#### How do I install the dependencies of a CPAN module I'm working on?

If it's someone else's module, install its dependencies into your perl's site library and run the tools without Caravan:

```console
$ git clone https://github.com/jmcnamara/excel-writer-xlsx && cd excel-writer-xlsx
$ caravan lib installdeps
Running Makefile.PL in . to read its requirements
Installed 1 dist into …/.plenv/versions/5.34.1/lib/perl5/site_perl/5.34.1 (perl 5.34.1)
Run `plenv rehash` so plenv's shims find the new commands
$ prove -lr t
```

`caravan lib installdeps` reads the checkout's cpanfile if it has one. Otherwise it runs `Makefile.PL` or `Build.PL` and installs the requirements listed in the `MYMETA.json` that the script writes, as `cpanm --installdeps .` does. It installs the build, test and runtime requirements, and the develop ones with `--with-develop`. It doesn't write a snapshot or `.caravan/`, so the checkout has nothing new to keep out of your pull request. `caravan cpanm --installdeps .` and `caravan cpm install -g` do the same. If you'd rather keep them out of the site library, pass `-L local`, and then run `prove -Ilocal/lib/perl5 -lr t`.

If it's your own module and it has a cpanfile, as Minilla and Milla modules do, use `caravan install` and `caravan exec prove -lr t`. You don't have to commit the snapshot (see the next question).

If your module has no cpanfile, install its dependencies into the site library as above. If you want to use `caravan install`, you can make a cpanfile from its `Makefile.PL` or `Build.PL` once with `mymeta-cpanfile`, which comes with Module::CPANfile:

```console
$ caravan tool install Module::CPANfile
$ perl Makefile.PL && mymeta-cpanfile > cpanfile
```

#### Should I commit `cpanfile.snapshot` in my CPAN module's repository?

You don't have to. Caravan uses the snapshot to pin versions for development and CI, but people who install your module from CPAN never use it. Their installer reads the requirements from the distribution's `META.json`.

If you want to leave the snapshot out, add `cpanfile.snapshot` and `cpanfile.snapshot.sha256` to `.gitignore`. Then when you run `caravan install`, Caravan installs the newest releases the `cpanfile` allows, so CI finds out when a new release of a dependency breaks your module. Caravan still reuses builds from `~/.caravan/builds/`, so installs stay fast. If you build releases with Minilla, Minilla packs only the files Git tracks, so it leaves the ignored snapshot out of the tarball too. If you use [setup-caravan](#how-do-i-use-caravan-in-github-actions), set `cache-dependency-path: cpanfile`, because the action builds the cache key from `cpanfile.snapshot` by default.

If you want development and CI to use fixed versions, commit the snapshot and run `caravan install --frozen` in CI. Then add a job that runs `caravan update` before the tests, so you still catch any breaking release.

When you run `caravan install`, Caravan installs the `cpanfile`'s runtime, test, and develop requirements, as Carmel does. Like Carmel and cpanm by default, Caravan skips `configure` requirements, `recommends`, and `suggests`. After an install, Caravan lists the recommended and suggested modules it skipped. If you want to install them for everyone, change those lines to `requires`. If they are optional, put the `requires` lines in a `feature` and select it with `--feature NAME`. If a development command needs one of them, list it under `on 'develop'`. For example, `minil` needs Module::Build::Tiny:

```perl
on develop => sub {
    requires 'Module::Build::Tiny';
};
```

#### My author tools need a newer perl than my module supports. What do I do?

Set a separate minimum perl version for the develop requirements, with a `requires 'perl'` inside `on develop`. Keep the top-level `requires 'perl'` at the oldest perl your module supports:

```perl
requires 'perl', '5.010';

on develop => sub {
    requires 'perl', '5.024';
    requires 'Test::MinimumVersion::Fast';
};
```

If only the develop requirements need a release, Caravan checks it against perl 5.024. If your runtime or test requirements also need it, Caravan checks it against perl 5.010. If your perl is older than 5.024, as in a CI job that tests on 5.16, `caravan install` skips the develop requirements and says so. If there's a `cpanfile.snapshot`, Caravan installs the rest from it and doesn't update it. To update the snapshot, with `caravan add`, `caravan update` or an edited cpanfile, use perl 5.024 or newer. When people install your module from CPAN, their installer skips develop requirements, so this line doesn't change which perl versions your module supports.

#### Is this project vibe-coded?

AI agents wrote all of the code, but it took a lot of engineering experience to get it right. I'm the author of cpanm, Carton and Carmel. I know how these tools work inside, so I can tell when an agent gets something wrong and how it should be fixed.

I also made tons of decisions about how Caravan should work, and they often went against what the agents first proposed.

And I don't take the agents' word that it works:

- **Tests:** the integration tests include ones adapted from the cpanm, Carton, Carmel and cpm suites. CI runs them on every push to `master`.
- **Real CPAN distributions:** I installed the top 2,000 CPAN distributions with both cpanm and Caravan, and compared the results.
- **Daily use:** I've used Caravan in my own projects throughout its development.

## Acknowledgments

Caravan follows the behavior of [cpanm](https://metacpan.org/pod/App::cpanminus), [Carton](https://metacpan.org/pod/Carton), [Carmel](https://metacpan.org/pod/Carmel), and [cpm](https://metacpan.org/pod/App::cpm), and its integration tests are adapted from their suites. Caravan reads `cpanfile` files as [Module::CPANfile](https://metacpan.org/pod/Module::CPANfile) does, and reads version ranges as [CPAN::Meta::Requirements](https://metacpan.org/pod/CPAN::Meta::Requirements) does.

Caravan looks up releases on [MetaCPAN](https://metacpan.org) and [cpanmetadb](https://cpanmetadb.plackperl.org/), and downloads perls from [relocatable-perl](https://github.com/skaji/relocatable-perl). It checks advisories from the [CPAN Security Group](https://security.metacpan.org/), as [CPAN::Audit](https://metacpan.org/pod/CPAN::Audit) does, and applies [CPAN.pm distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions). Its Windows support is modeled on [uv](https://github.com/astral-sh/uv)'s.

## License

Copyright (c) 2026 Tatsuhiko Miyagawa.

Licensed under either of the [MIT License](https://github.com/miyagawa/caravan/blob/master/LICENSE-MIT) or the [Apache License, Version 2.0](https://github.com/miyagawa/caravan/blob/master/LICENSE-APACHE), at your option. Two parts come from other projects and keep their terms, the same as Perl itself: the embedded copy of [Parse::PMFile](https://metacpan.org/pod/Parse::PMFile) by Andreas König and Kenichi Ishigaki, and the test suites adapted from cpanm, Carton, Carmel and cpm. See [THIRD-PARTY.md](https://github.com/miyagawa/caravan/blob/master/THIRD-PARTY.md).
