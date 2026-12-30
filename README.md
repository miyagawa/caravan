# Caravan

A fast CPAN installer and Perl project manager, written in Rust.

Caravan builds distributions in parallel, shares builds across projects, and downloads ready-to-use perls when you need them. It reads and writes the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel.

[Highlights](#highlights) · [Speed](#speed) · [Installation](#installation) · [Features](#features) · [Everyday tasks](#everyday-tasks) · [Advanced topics](#advanced-topics) · [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel) · [FAQ](#faq) · [License](#license)

## Highlights

- One binary that installs modules, manages projects, and manages perls, in place of cpanm, cpm, Carton, and Carmel. It needs no CPAN modules to run.
- [16 times faster](#speed) than `cpanm -L`, and about 5 times faster than `cpm`, installing Dist::Zilla from scratch.
- [Manages projects](#projects) with `cpanfile` and `cpanfile.snapshot`, in the formats Carton and Carmel use, plus SHA-256 checksums for every archive.
- Builds each release once and reuses the build in every project on the same perl.
- [Runs any Perl script](#scripts) with the CPAN modules it needs, with no project and no setup: `caravan run --with Text::Table::Tiny report.pl`. A script can also list its modules itself.
- [Installs CPAN commands](#tools) such as `ack` and `perltidy`, each in an environment of its own.
- [Downloads and pins](#perl-versions) perl versions.
- Checks dependencies against the CPAN Security Group's advisories, and can hold back fresh releases for a [cooldown](#release-cooldown).
- Includes [`cpanm`, `cpm`, `carton`, and `carmel` aliases](#the-cpanm-and-carton-aliases) that run those tools' common commands as Caravan's, to make moving over easy.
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

Caravan runs on macOS and Linux. Install it with Cargo, Homebrew, or the install script:

```sh
cargo install caravan-perl                               # From crates.io
brew install miyagawa/tap/caravan                        # Homebrew
curl -fsSL https://caravan.cpanmin.us/install.sh | sh    # The install script
```

The install script downloads the prebuilt binary for your machine, checks its SHA-256, and puts it in `~/.local/bin`. Pass `--dir DIR` to install it somewhere else, or `--version VERSION` to pick a release: `curl -fsSL https://caravan.cpanmin.us/install.sh | sh -s -- --dir /usr/local/bin`.

You can also download the binary yourself from the [GitHub releases page](https://github.com/miyagawa/caravan/releases). Releases have archives for macOS (Apple silicon and Intel) and Linux (x86_64 and aarch64). The Linux binaries are statically linked, so they run on any distribution. Each archive has a `.sha256` file next to it. Unpack the archive and put `caravan` on your `PATH`.

In GitHub Actions, use the [setup-caravan](#github-actions) action.

Then install the man pages: `caravan generate man DIR` writes them into `DIR/man1`, `DIR/man5`, and `DIR/man7` (for example `caravan generate man ~/.local/share/man`). Run it again after upgrading Caravan.

### Requirements

- **Perl 5.24 or newer is supported.** Perl 5.12–5.22 is expected to work (not tested in CI). Perl older than 5.12 is refused.
- **Build tools:** Caravan needs no CPAN modules, but building distributions requires `perl`, `make`, and a C compiler for XS modules. Caravan can download `perl` for you, and it also works with the system perl and with perls from perlbrew and plenv.
- **macOS:** We strongly recommend installing your own perl, with perlbrew, plenv, or `caravan perl install`, instead of using `/usr/bin/perl`.

## Documentation

The main CLI's commands take `-h` (short help) and `--help` (full help). `caravan help COMMAND` opens the command's man page on a terminal once the man pages are installed, and prints the full help otherwise.

The man pages start at `man caravan`. Each command has its own (`man caravan-install`, `man caravan-lib-install`), `man caravan-toml` covers `caravan.toml` keys, and `man caravan-env` covers environment variables. `caravan help toml` and `caravan help env` show the same pages. The same reference is on the website, at [caravan.cpanmin.us/commands](https://caravan.cpanmin.us/commands/).

How Caravan works inside, and how it differs from the Perl tools it follows, is in [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md).

## Features

### Projects

Caravan manages a project's modules with a `cpanfile` and a lock file, as Carton and Carmel do:

```console
$ git init -q example && cd example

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

Commit `cpanfile`, `cpanfile.snapshot`, `cpanfile.snapshot.sha256`, and `.perl-version`. A teammate's checkout installs exactly the same versions:

```console
$ git clone -q https://github.com/example/project.git && cd project

$ caravan install --frozen
Up to date (36 dists)

$ caravan install --frozen --local
Up to date (36 dists)
Copied 29 dists into …/project/local
```

See [Everyday tasks](#everyday-tasks) for every project command.

### Scripts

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

The list ends at a blank line or at `=cut`. `=begin cpanfile` … `=end cpanfile` works too, for a list with blank lines or comments. The next run installs nothing and uses the same versions. A `#!/usr/bin/env -S caravan run --script` line makes the script run on its own. See [Run scripts and commands](#run-scripts-and-commands-run-exec).

### Tools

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

See [Install CPAN commands on your PATH](#install-cpan-commands-on-your-path-tool).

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

`caravan perl pin 5.42` took plenv's 5.42.3, the newest 5.42 installed. See [Manage perls](#manage-perls-perl).

### The cpanm and Carton aliases

`caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` take those tools' common commands and run the main CLI's command for each, so moving a script or a habit over is easy. The output and the exit status are Caravan's:

```console
$ caravan cpanm -nL mylib Try::Tiny
Installed 1 dist into …/mylib (perl 5.34.1)
To use …/mylib in your shell:
  export PERL5LIB="…/mylib/lib/perl5${PERL5LIB:+:$PERL5LIB}"
```

That's `caravan lib install -L mylib Try::Tiny`. An option an alias doesn't take is refused, naming what to use instead:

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

See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel) and [Switching from Carton or Carmel](#switching-from-carton-or-carmel).

## Everyday tasks

Project commands search for `cpanfile` in the current directory and its parents, stopping at the Git root. The commands that install (`install`, `add`, `remove`, `update`, `test-deps`, `run`, and `lib install`) take `-q` (errors only), `-v` (per-distribution steps), and `-vv` (full build output), before or after the command name (`caravan -q install`). Each run's build logs are in `~/.caravan/work/<run>/`: `build.log` for the run, and one log for each distribution it builds, such as `DBD-SQLite-1.76.log`. If a build fails, the error names that distribution's log. Set `CARAVAN_LOG_DIR` to put the logs somewhere else, for CI to upload.

Run `caravan help COMMAND` or `man caravan-COMMAND` for the complete option list of any command below.

### Lock files and sharing

Already have a `cpanfile`? Run `caravan install` in your checkout.

Outside a project, `caravan add` creates a `cpanfile` at a Git root or in an empty directory (never in `$HOME`). At a Git root it also adds `.caravan/` and `local/` to `.gitignore`. It writes the `requires` line, builds the module and its dependencies, and writes two lock files:

- **`cpanfile.snapshot`** — exact distribution versions (including build dependencies) shared by your team.
- **`cpanfile.snapshot.sha256`** — SHA-256 checksums for each CPAN archive. Caravan checks downloaded archives, and the builds it reuses, against it. Keeping checksums in a separate file lets Carton and Carmel read `cpanfile.snapshot`.

Commit `cpanfile`, `cpanfile.snapshot`, and `cpanfile.snapshot.sha256` (plus `.perl-version` if you pinned a perl). Ignore `.caravan/` and `local/`. After checkout, a teammate runs:

```sh
caravan install
caravan exec -- plackup app.psgi
```

`caravan run plackup app.psgi` does both in one step. `caravan run` installs the project first when it isn't installed or its install is out of date; `caravan exec` never installs or goes online. Neither requires setting `PERL5LIB`.

### Start a project and edit requirements (`init`, `add`, `remove`)

```sh
caravan init                        # Create an empty cpanfile
caravan init --perl 5.44            # Also pin perl 5.44 in .perl-version
caravan add DBI DBD::SQLite         # Add runtime requirements and install
caravan add Plack@1.0051            # Require an exact version
caravan add 'Plack>=1.0,<2'         # Require a version range (quote < and >)
caravan add --test Test::Fatal      # Add to the test section
caravan add --develop Perl::Tidy    # Add to the develop section
caravan remove DBD::SQLite          # Remove from all sections and reinstall (or caravan rm)
```

- **`init`**: Creates an empty `cpanfile` and updates `.gitignore` at a Git root. It never overwrites an existing `cpanfile` or `.perl-version`. Inside another project it refuses unless you pass `-f` / `--force`. See `man caravan-init`.
- **`add`**: Adds requirements, installs them, and updates `cpanfile.snapshot`. Adding an existing module replaces its requirement in that section. `add` and `remove` edit plain one-line requirements; for anything else they name the line for you to change by hand. Use `--test`, `--develop`, `--build`, `--configure`, or `--phase NAME` to choose a section (project installs use `runtime`, `test`, and `develop`). Restores `cpanfile` if the install fails. See `man caravan-add`.
- **`remove`**: Removes `requires`, `recommends`, and `suggests` lines for each module across all sections, then reinstalls. If another dependency still needs a module, it stays in the snapshot. See `man caravan-remove`.

### Install, list, update, and diff (`install`, `list`, `update`, `diff`)

```sh
caravan install                     # Install, keeping the snapshot's versions that still fit (or caravan i)
caravan install --frozen            # CI: exactly the snapshot's versions, or fail
caravan install --local             # Also copy runtime modules into local/
caravan install --feature mysql     # Enable a cpanfile feature (repeat for more)
```

- **`install`**: Installs the cpanfile's modules, keeping the versions in `cpanfile.snapshot` that still fit and updating the snapshot as needed. It reuses builds from `~/.caravan/builds/`. The snapshot covers every feature; only selected features go on `@INC`. Common flags:
  - `--frozen`: never change the snapshot. It fails if the snapshot is missing or doesn't satisfy the cpanfile, and without `cpanfile.snapshot.sha256` it warns that the archives aren't checked.
  - `--local`: also copy the runtime modules into `local/` (add `--with-test` or `--with-develop` to copy those phases too).
  - `--cached`: take CPAN archives only from `vendor/cache`, made by `caravan package`, and download none, for offline installs.
  - `-j N` / `--jobs N`: build N at a time (default: the CPU count).
  - `--feature NAME`, `--all-features`, `--no-features`: choose the cpanfile's features.
  - `--show-logs` / `--no-show-logs`: show or hide the end of a failed build's log.

  `caravan install` doesn't run the dependencies' tests: `caravan test-deps` does.

  See `man caravan-install`.

```sh
caravan list                        # List installed distributions by main module and version
caravan list --outdated             # Show newer CPAN releases (exits 1 if any are available)
caravan list --outdated --dev       # Also show TRIAL releases newer than the stable ones
caravan update Plack                # Update Plack within cpanfile limits
caravan update Plack@1.0051         # Take exactly that release
caravan update                      # Update all dependencies
caravan update --prune              # Update all, and drop the pins only other OSes recorded
caravan diff                        # Compare cpanfile.snapshot against HEAD (with changelogs)
caravan diff v1.0                   # Compare against a Git tag or commit
caravan diff old.snapshot new.snapshot
caravan diff --code=Plack,URI       # Show source diffs for specific modules
```

- **`list`**: Prints every distribution in the project. `--outdated` checks for newer releases, explains what holds any back, and reports security advisories. `--dev` also shows TRIAL releases newer than the pinned and newest stable versions, without changing the exit status. See `man caravan-list`.
- **`update`**: Installs newer versions allowed by `cpanfile`, updates `cpanfile.snapshot`, and checks security advisories. With module names, updates only those modules and what they need. If core perl satisfies a module, it stays on core unless you name it. See `man caravan-update`.
- **`diff`**: Lists added, removed, and changed distributions, security advisory changes, and changelog entries. Pass `--no-changes` to skip changelogs, or `--code[=MODULE,...]` to view source diffs instead. See `man caravan-diff`.

### Run scripts and commands (`run`, `exec`)

```sh
caravan run app.pl
caravan run -MPlack -e 'print "$Plack::VERSION\n"'
caravan run --with Data::Printer script.pl
caravan exec -- prove -lr t
```

- **`run`**: Runs a `.pl`/`.t` file, a file with a Perl `#!` line, perl switches (`-e`, `-M`), or any command. In a project, it installs first when `cpanfile`, `cpanfile.snapshot`, or the perl has changed. Pass `--frozen` to refuse snapshot changes. Put Caravan options before the script name. See `man caravan-run`.
  - **Ad-hoc modules:** `--with MODULE` (repeatable) adds modules for this run only, without touching `cpanfile` or the project's pins. Outside a project, that's all a script needs: `caravan run --with Text::Table::Tiny report.pl` installs the module and runs the script, and the same command again installs nothing. It takes what `caravan add` takes: a name, `Foo@1.0`, a range, `Foo/Bar.pm`, or a module from a source (`Foo@./dir`, `Foo@dist:AUTHOR/Foo-1.0.tar.gz`, `Foo@git+https://…#ref`). A relative path is from the current directory.
  - **Standalone scripts:** Add a `=for cpanfile` (or `=begin cpanfile` … `=end cpanfile`) POD block or pass `--script` to give a script its own isolated environment in `~/.caravan/scripts/`, even inside a project. Run `caravan run --refresh script.pl` to check for newer versions.

```perl
#!/usr/bin/env -S caravan run --script
=for cpanfile
Try::Tiny>=0.30
JSON::PP>=4.0    # newer than some perls' core copy
=cut

use strict;
use warnings;
use Try::Tiny;
use JSON::PP;
my $json = try { JSON::PP->new->encode({ ok => 1 }) } catch { "failed: $_" };
print "$json\n";
```

- **`exec`**: Needs a `caravan install` first (or use `caravan run`, which installs). Runs a command with the project's perl and scripts on `PATH` and its runtime, test, and develop modules on `@INC`. It excludes `site_perl`, OS vendor directories, and the shell's `PERL5LIB` (set `CARAVAN_KEEP_PERL5LIB=1` to keep `PERL5LIB`). Put `--` before the command so its options pass through. `caravan exec` replaces itself with the command (same PID, signals, and exit status). See `man caravan-exec`.

### Inspect dependencies (`tree`, `info`, `look`)

```sh
caravan tree                        # Full dependency tree from cpanfile
caravan tree Plack                  # Dependencies of Plack
caravan tree --invert URI           # Which requirements pull in URI?
caravan info Plack                  # Its pin, requirements, and what requires it
caravan info --outdated Plack       # Is there a newer release, and can caravan update take it?
caravan info --path Plack           # Just its build directory
caravan look Plack                  # A shell in its build directory
```

- **`tree`**: Shows each distribution once under the first requirement that needs it, tagging build-only edges with `[configure]`, `[build]`, or `[test]`. Use `-i` / `--invert` to trace a module back to `cpanfile`. See `man caravan-tree`.
- **`info`**: Describes a module as the project has it: the distribution and where its pin came from, the abstract, license and links, its runtime requirements with the version the project uses for each (the pin, `core`, or `not pinned`), what requires it, and its directory in `~/.caravan/builds/`. It reads local files only; a `latest` line comes from the copy of the index Caravan already has. `--outdated` asks the index and says whether `caravan update` takes the newer release or what holds it back. `--all` lists every phase's requirements and each package, `--path` prints only the build directory, and `--json` prints every field. Before `caravan install` has built it, it shows what the snapshot records. It exits 1 for a module the project doesn't have: `caravan lib info` describes any release. See `man caravan-info`.
- **`look`**: Opens `$SHELL` in that build directory, to read the source as it was built. It's shared by every project using that release, so change nothing there. Outside a project, `caravan lib look Plack` unpacks the release afresh under `~/.caravan/work/` instead (`Plack@1.0050`, `--dev`, `--perl`). See `man caravan-look` and `man caravan-lib-look`.

### Audit and test dependencies (`audit`, `test-deps`)

```sh
caravan audit                       # Check cpanfile.snapshot for known advisories
caravan audit --fix                 # Upgrade to fixed versions within cpanfile limits
caravan audit --fix --force         # Also change cpanfile limits that alone block a fix
caravan test-deps                   # Run test suites of all dependencies
caravan test-deps -j 2 --timeout 300 Plack URI
caravan test-deps --frozen           # CI, with lock-test-deps: only what the snapshot pins
```

- **`audit`**: Checks `cpanfile.snapshot` against the CPAN Security Group's advisories and exits 1 if any remain open. Use `--json` for machine output or `--offline` to read the local cache (`--fix` ignores both). `caravan update` and `caravan list --outdated` run this check too (set `CARAVAN_NO_AUDIT=1` to skip those; `caravan audit` always runs). Acknowledge false positives with `[[audit.ignore]]` in `caravan.toml`. See `man caravan-audit`.
- **`test-deps`**: Runs dependency test suites against the project's pinned versions, including reused builds. `caravan install` doesn't run them. Options: `-j N` / `--jobs N`, `--timeout SECONDS` (default: 1800, or `test-timeout` in `caravan.toml`), and `-q` to print only the failures. The modules only the tests need are resolved for that run, against the project's versions, and `cpanfile.snapshot` isn't written. See `man caravan-test-deps`.

  To pin them, set `lock-test-deps = true` under `[install]` in `caravan.toml` (or `export CARAVAN_LOCK_TEST_DEPS=1`):

  - `caravan install` and `caravan update` also resolve what each dependency's tests require and pin it in `cpanfile.snapshot`, at one version of each module. If a test requirement needs a newer version, it raises the pin. If it conflicts with another requirement, the install fails.
  - Those modules stay off `@INC` for `caravan exec` and `caravan run`, and out of `local/`.
  - `caravan test-deps` runs the suites with the pinned set. It installs first when the project is out of date, as `caravan run` does.
  - `caravan install --frozen` skips the test-only modules, so deploys don't build them. `caravan test-deps --frozen` builds them, and fails if a test requirement isn't pinned.
  - If only another OS's tests need a pin, `caravan install` and `caravan update` keep it. `caravan update --prune` drops it, and that OS's next install adds it again.
  - Turn the setting off, and the next `caravan install` drops the test-only pins.

### Package for offline installs (`package`)

```sh
caravan package                     # Copy CPAN archives and an index into vendor/cache
caravan package --cached            # Copy only from caravan's download cache (no network)
```

Run `caravan install` first, then `caravan package`, and ship `vendor/cache` with the project. On the offline host, run `caravan install --frozen --cached` (add `--local` for a `local/` copy). Supply local, URL, and Git sources separately. See `man caravan-package`.

### Install modules outside a project (`lib`)

Use `caravan lib` to install modules into a perl's site library or a `local::lib` directory. It ignores `cpanfile`, `caravan.toml`, `.perl-version`, and the shell's `PERL5LIB`.

```sh
caravan lib install Perl::Tidy              # Into the site library of the perl on PATH (or CARAVAN_PERL)
caravan lib install -l ~/perl5 Plack        # Into local::lib ~/perl5 (counts site library)
caravan lib install -L extlib Plack         # Into extlib with all non-core deps
caravan lib install --perl 5.44 Plack       # Into perl 5.44 (downloaded if needed)
caravan lib list                            # List distributions in the site library (or -l DIR)
caravan lib info Plack                      # The release an install would pick, and what's installed
caravan lib look Plack                      # A shell in a fresh unpack of its latest release
caravan lib uninstall --dry-run Plack       # Preview removal
caravan lib uninstall Plack                 # Remove its files (not its dependencies)
```

`caravan lib install` copies builds from `~/.caravan/builds/` like `cpm`. Pass `--use-install-command` to run each distribution's own install step, like `cpanm`. Installing a module that's already there upgrades it to the newest release, which can affect other programs using that perl. Caravan refuses a project's `local/` (one that `caravan install --local` or `carmel rollout` made), since the project's next install would replace it. Other common flags: `--reinstall`, `-t` / `--test`, `-f` / `--force`, `-j N`, `--pure-perl`, `--with-recommends`, `--with-suggests`, and `--dev` (take developer releases too). `caravan lib install --dry-run` (`-n`) prints the distributions an install would build, as a tree, and installs nothing; add `-v` for each one's requirements. If the site library isn't writable, Caravan refuses instead of running `sudo`. See `man caravan-lib` and `man caravan-lib-install`.

`caravan lib info Plack` describes the release `caravan lib install Plack` would pick (`Plack@1.0050` or `'Plack>=1.0,<1.1'` names another) and says what the site library has of it, or the `local::lib` with `-l` / `-L`. It never downloads an archive: when `~/.caravan/builds/` has a build of the release, it shows the abstract, license, links and requirements from it, with what's installed for each requirement; otherwise it shows the index's fields. For a release on public CPAN it asks MetaCPAN for the release date and says when the cooldown holds the latest release back. `--offline` reads the cached index and asks no server. With `--default-index`, or for a module a private index lists, no name goes to a public service. Inside a project it still ignores the project's indexes, and says so. `--json` prints every field. See `man caravan-lib-info`.

### Install CPAN commands on your PATH (`tool`)

Use `caravan tool` to install standalone CLI tools (`ack`, `perltidy`, `uni`, `sqitch`). Each tool gets its own environment under `~/.caravan/tools/<Dist>/` and a launcher in `~/.local/bin` by default (`CARAVAN_TOOL_BIN_DIR` names another; see `man caravan-tool-install`), isolated from your projects and `PERL5LIB`.

```sh
caravan tool install App::Ack                     # Installs ack
caravan tool install Perl::Tidy                   # Installs perltidy
caravan tool install --perl 5.44 App::Uni         # Installs uni on perl 5.44
caravan tool install App::Sqitch --with DBD::Pg   # Installs sqitch with an extra module
caravan tool list                                 # List installed tools, commands, and perls
caravan tool upgrade --all                        # Upgrade all tools
caravan tool upgrade --all --perl 5.44            # Move all tools to perl 5.44
caravan tool uninstall ack                        # Remove by module, dist, or command name
```

A tool stays on the perl it was installed with until you upgrade it with `--perl`. Caravan refuses to overwrite or delete launchers it didn't create unless you pass `--force`. See `man caravan-tool` and `man caravan-tool-install`.

### Manage perls (`perl`)

Caravan downloads ready-to-use [relocatable-perl](https://github.com/skaji/relocatable-perl) builds into `~/.caravan/perls/` and checks GitHub's SHA-256 checksums. For a release with no published checksum, Caravan records the first download's checksum and refuses a different one later.

```sh
caravan perl list                   # List perls from caravan, plenv, perlbrew, and PATH
caravan perl list --available       # Also show downloadable versions
caravan perl install 5.44           # Download the newest 5.44 (no-op if installed; -f reinstalls)
caravan perl pin 5.44               # Write .perl-version (downloads if needed)
caravan perl pin system             # Pin the perl on PATH
caravan perl find                   # Print the path to the pinned perl (never downloads)
caravan perl uninstall 5.42         # Remove a perl caravan installed
```

**Which perl runs a project?** Caravan checks in order:
1. `CARAVAN_PERL` (version, `system`, installed name, or path).
2. `.perl-version` at or above the project root. If it names a version, Caravan uses its own, plenv's or perlbrew's perl of that version. If none of them has it, Caravan uses the perl on `PATH` when its version is exactly the pinned one (`5.42.3`, not `5.42`), such as the perl a CI setup or a Docker image provides. Otherwise `caravan install` downloads it; `caravan exec` and `caravan run` fail instead of downloading. If relocatable-perl has no build of that version, the error names the nearest build to pin, or set `CARAVAN_PERL=system` to use the `PATH` perl.
3. The perl on `PATH`. If it doesn't satisfy `requires 'perl'` in `cpanfile` (write `'5.036'` or `'v5.36.0'`, not `'5.36'`), Caravan picks a matching installed perl or downloads one (unless downloads are off). If you chose a perl with `CARAVAN_PERL` or `.perl-version`, it must meet `requires 'perl'` too: Caravan fails rather than pick another.

**Turn perl downloads off** with `CARAVAN_NO_PERL_DOWNLOAD=1` for one machine or job, or for everyone on the project in `caravan.toml`:

```toml
[perl]
download = false
```

Then a missing perl is an error instead of a download, and Caravan doesn't ask GitHub for the list of builds. `caravan perl install` still downloads when you run it. `CARAVAN_NO_PERL_DOWNLOAD=0` overrides `caravan.toml`.

**Core modules and `requires 'perl'`.** The snapshot is for every perl from `requires 'perl'` up. If perl's core copy of a dual-life module is too old for the cpanfile, Caravan pins it from CPAN (`requires 'Carp', '1.50'` with `requires 'perl', '5.024'` pins Carp-1.50, as 5.24's core Carp is 1.40). On a perl whose own core copy is newer, `caravan install` uses core's and says so (`Using core Carp 1.54 (perl 5.44.0) in place of the pinned Carp-1.50`); the snapshot keeps the pin.

If `plenv` is on your `PATH` and lacks a caravan-installed version pinned in `.perl-version`, run scripts through `caravan run` or `caravan exec`. See `man caravan-perl`.

## Advanced topics

### Docker and deploy (`--frozen --local`)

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

Add `local/` and `.caravan/` to `.dockerignore`. If you commit `.perl-version`, Caravan uses the image's perl when the versions match exactly; otherwise add `ENV CARAVAN_PERL=system` (see the [FAQ](#my-project-pins-perl-version-for-plenv-which-perl-runs-in-ci-and-docker)). `--frozen` fails if `cpanfile.snapshot` is missing or cannot satisfy `cpanfile`. `--local` copies the runtime dependencies into `local/` (add `--with-test` or `--with-develop` if needed). When the modules change, Caravan replaces `local/lib/perl5` as a whole, so files you add there by hand are lost; files you add in `local/bin`, `local/man`, or next to them are kept. If the swap fails, Caravan puts the old copy back.

One `cpanfile.snapshot` works across macOS and Linux. If your `cpanfile` has OS-specific conditions (`if ($^O eq 'linux')`), run `caravan install` on Linux too and commit the added pins; later updates on macOS keep them. Run it on Linux again when new Linux-only requirements appear. The same goes for a module that a dependency requires only on some systems, such as Mozilla::CA, which IO::Socket::SSL requires on macOS: once a Mac has pinned it, installs and updates on Linux keep the pin, even when IO::Socket::SSL moves to a new release. Caravan can't tell such a pin from one that nothing needs any more. To drop the stale ones, run `caravan update --prune`, then `caravan install` on each other OS, and commit the snapshot. To run plain `perl` against Caravan's build cache without `local/`, use `perl -I.caravan -MCaravan::Setup app.pl` with the perl the project installed with. See `man caravan-install`.

### GitHub Actions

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
- **Perl:** `perl-version: system` makes Caravan use the perl on `PATH`, here the one actions-setup-perl installed, whatever `.perl-version` says. Give a version instead (`perl-version: "5.42"`) and the action downloads that perl with `caravan perl install` (then drop actions-setup-perl). Leave it out and Caravan picks the perl itself (see [Which perl runs a project](#manage-perls-perl)).
- **Cache:** `~/.caravan/builds` and `~/.caravan/cache` are cached, keyed on `cpanfile.snapshot`, the perl and the OS. When the snapshot changes, `caravan install` reuses the builds that still match. Turn it off with `cache: false`.
- **Windows** isn't supported yet: Caravan doesn't publish a Windows release.

See the [action's README](https://github.com/miyagawa/setup-caravan#readme) for every input and output.

### Private indexes and mirrors

A package index is any CPAN-style mirror or local directory with `modules/02packages.details.txt.gz`. Add private indexes ahead of public CPAN with `-i` / `--index` (repeatable), or replace public CPAN entirely with `--default-index`. With `-i`, a module your index doesn't list is looked up on public CPAN services, so its name leaves the machine; `--default-index` keeps names private.

```sh
caravan add -i https://pan.corp.example/ Corp::Util
export CARAVAN_DEFAULT_INDEX=https://cpan.corp.example/
caravan install --frozen
caravan tool install Perl::Critic
```

Caravan keeps a copy of each index and checks with its server on every run whether it has changed. That check takes a few milliseconds when nothing changed, so a module published a moment ago is found. To skip the check for a while, `export CARAVAN_INDEX_MAX_AGE=1h` (or set `index-max-age = "1h"` under `[install]` in `caravan.toml`). If the server can't be reached, Caravan uses the copy it has and says so.

Downloaded archives are kept in `~/.caravan/cache/dists/` (`$CARAVAN_CACHE_DIR/dists/`) and never downloaded twice. On CPAN a file name such as `MIYAGAWA/Plack-1.0057.tar.gz` always means the same file, so Caravan never checks for a newer copy. If a private mirror replaces an archive with a different file of the same name:

1. Delete that file from `~/.caravan/cache/dists/` (or delete the whole `dists` directory).
2. Run `caravan lib install --reinstall Module` with the same index. Until then, Caravan keeps using its build of the old archive from `~/.caravan/builds/`.
3. In a project, `cpanfile.snapshot.sha256` still has the old archive's checksum, so `caravan install` refuses the new one and names it. Once you've checked the new archive, delete its line from `cpanfile.snapshot.sha256` and run `caravan install` again.

`caravan add -i` also saves the index in `caravan.toml`. You can also declare indexes yourself:

```perl
# cpanfile: an index searched before public CPAN
mirror 'https://pan.corp.example/';
requires 'Corp::Util';
```

```toml
# caravan.toml: an index searched before public CPAN
[[index]]
name = "corp"
url = "https://pan.corp.example/"

# caravan.toml: replace public CPAN entirely
[[index]]
name = "mirror"
url = "https://cpan.corp.example/"
default = true

# caravan.toml: an index used only for the modules [sources] names
[[index]]
name = "vendor"
url = "https://vendor.example/cpan/"
explicit = true

[sources]
"Vendor::SDK" = { index = "vendor" }
```

The first index that lists a module owns it: if that index doesn't have the version you asked for, Caravan fails instead of trying public CPAN. With indexes besides the default, `--frozen` needs `cpanfile.snapshot.sha256` with every archive's checksum. See `man caravan-toml` and `man caravan-env`.

### `.netrc` logins

Keep credentials out of `cpanfile` and `caravan.toml` by putting index logins in `~/.netrc` (or the file in `NETRC`):

```
machine darkpan.example.com
  login alice
  password s3cret
```

Caravan sends the first matching `machine` entry as HTTP Basic auth (a password in the URL wins). Unlike `curl`, it ignores `default` entries, so the login doesn't go to every host. Caravan ignores the file if group or others can read it (`chmod 600 ~/.netrc`). Use `https://` URLs: over plain `http://` the password is sent unencrypted. Passwords are never written to `build.log`. See `man caravan-env`.

### Proxies and custom CA certificates

Caravan reads the usual proxy variables: `https_proxy`, `http_proxy`, `all_proxy`, and `no_proxy` (HTTP and SOCKS proxies; `https://` proxies are not supported). To trust a company's CA, or a TLS-inspecting proxy's, point `SSL_CERT_FILE` at a PEM file or `SSL_CERT_DIR` at a directory of them:

```sh
export https_proxy=http://proxy.corp.example:3128
export SSL_CERT_FILE=/etc/ssl/corp-ca.pem
```

See `man caravan-env`.

### Project settings in `caravan.toml`

Commit a `caravan.toml` next to `cpanfile` to share defaults for the main CLI's project commands (the `carton`, `carmel`, and `cpm install` aliases read it too; `caravan lib`, `caravan tool`, and standalone scripts ignore it):

```toml
[install]
cooldown = "3d"
cooldown-exempt = ["My::Internal"]
features = ["postgres"]
lock-test-deps = true
pure-perl = true

[[index]]
name = "corp"
url = "https://pan.corp.example/"

[sources]
"Corp::Util" = { index = "corp" }

[perl]
download = false

[exec]
keep-perl5lib = true

[[audit.ignore]]
id = "CPANSA-Foo-2024-01"
reason = "patched in our Foo 1.201"
until = "2027-06-30"
```

**Precedence:** command-line flags > environment variables > `caravan.toml` > defaults. Each setting is resolved independently. Lists replace lower levels (an empty value clears them), except package indexes, which combine in order (CLI, env, `cpanfile`, `caravan.toml`). Set an env switch to `0` to turn off a `true` setting in `caravan.toml`. A few settings have their own rules (`--pure-perl` is remembered, for one). Unknown keys are an error, and you can't turn off checksums or security audits with `caravan.toml`. See `man caravan-toml` for the details of each setting, and `man caravan-env` for the environment variables.

### Multiple cpanfiles

To maintain a separate dependency set (for example, a background worker) in the same repository, pass `--cpanfile FILE` to any project command:

```sh
caravan install --cpanfile cpanfile.worker
caravan exec --cpanfile cpanfile.worker -- perl worker.pl
```

Each cpanfile gets its own snapshot (`cpanfile.worker.snapshot`) and its own install state while sharing `~/.caravan/builds/`. See `man caravan-install` and `man caravan-env`.

### Pure-Perl installs

For hosts without a C compiler, portable `local/` directories, or fatpacking, pass `--pure-perl` to build distributions with `PUREPERL_ONLY=1` / `--pureperl-only`:

```sh
caravan install --pure-perl --frozen --local
```

Pure-Perl builds are stored separately under `~/.caravan/builds/<perl>-<arch>-pp/`. If a distribution has no pure-Perl fallback and compiles XS anyway, Caravan installs it and prints a warning naming the compiled extension. Set `pure-perl = true` in `caravan.toml` or `export CARAVAN_PURE_PERL=1` to make it the default (`--no-pure-perl` or `CARAVAN_PURE_PERL=0` turns it off). `caravan lib install` and `caravan tool install` accept `--pure-perl` too. See `man caravan-install` and `man caravan-toml`.

### Release cooldown

Skip freshly uploaded CPAN releases to reduce supply-chain risk. Specify a duration up to 7 days (`90s`, `30m`, `12h`, `3d`; a bare number means days; `0` disables):

```sh
caravan update --cooldown 3d
caravan update --cooldown 3d --cooldown-exempt Plack Plack   # Plack may be newer
```

Use `export CARAVAN_COOLDOWN=3d` across commands or `cooldown = "3d"` in `caravan.toml`. Works with `install`, `add`, `remove`, `update`, `list --outdated`, `audit --fix`, `test-deps`, `lib install`, and the aliases. Existing snapshot versions, exact pins (`== 0.30`), and `dist`, `url`, and `git` sources are not held back, nor are releases with no known upload date, such as a DarkPAN's. See `man caravan-install` and `man caravan-toml`.

### Git, URL, and local sources

Take a module from somewhere other than the index with `MODULE@SOURCE`:

```sh
caravan add Plack@dist:MIYAGAWA/Plack-1.0051.tar.gz             # Exact CPAN archive, by PAUSE path
caravan add Plack@./patches/Plack-1.0057-patched.tar.gz         # Local archive
caravan add Plack@../my-fork                                    # Local directory
caravan add Plack@https://example.org/Plack-1.0057.tar.gz       # Archive URL
caravan add Plack@git+https://github.com/me/Plack.git#my-branch # Git repo, at a branch
```

The module name is required, and Caravan warns when the source doesn't seem to provide it. How Caravan reads an argument:

| You write | Caravan reads it as |
|---|---|
| `Plack`, `Plack@1.0051`, `'Plack>=1.0050'` | A module from the index, at a version or in a range |
| `lib` | The `lib` module, even if there's a `lib/` directory here |
| `Foo/Bar.pm`, `Foo/Bar.pm@1.0`, `Foo/Bar.pm@./fork` | The module `Foo::Bar`, as perl names its file (`caravan add` writes `Foo::Bar`) |
| `./vendor/Foo-1.0.tar.gz`, `../my-fork`, `/abs/path`, `~/src/Foo` | A local archive or directory: a path starts with `./`, `../`, `/`, or `~/` |
| `dist:MIYAGAWA/Plack-1.0051.tar.gz` | A CPAN release, by its PAUSE path |
| `https://example.org/Plack-1.0057.tar.gz` | An archive URL |
| `git+https://github.com/me/Plack.git#my-branch` | A Git repository, at a branch, tag, or commit (also `git+ssh://`, `git+file://`, `git+git@host:path`) |
| `vendor/Foo-1.0.tar.gz`, `MIYAGAWA/Plack-1.0051.tar.gz` | An error that suggests `./vendor/Foo-1.0.tar.gz` (a local path), or for `AUTHOR/…` also `dist:MIYAGAWA/Plack-1.0051.tar.gz` (a CPAN release) |
| `lib/Foo/Bar.pm`, `./Foo/Bar.pm` | An error that suggests `Foo::Bar` |

Unlike cpanm, Caravan never looks at the disk to decide what an argument is. cpanm installs from a local file whenever one exists at the argument's path, so `MIYAGAWA/Plack-1.0051.tar.gz` is a local archive if that file is there and a CPAN release if not. In Caravan an argument means the same thing in every directory, whether or not a file of that name exists, because a local source has to be written as a path. A path is a file name, not a URL: `%20` in it is literal. `caravan lib install` and `caravan lib look` take the same sources, alone or as `MODULE@SOURCE`.

In `cpanfile`, write the same sources as options of `requires`:

```perl
requires 'Plack', dist => 'MIYAGAWA/Plack-1.0051.tar.gz';
requires 'Plack', url => 'file:patches/Plack-1.0057-patched.tar.gz'; # Relative to the cpanfile
requires 'Plack', url => 'file:../my-fork';                          # A local directory
requires 'Plack', url => 'https://example.org/Plack-1.0057.tar.gz';
requires 'Plack', git => 'https://github.com/me/Plack.git', ref => 'my-branch';
```

Caravan records the Git commit it used in `cpanfile.snapshot`, so `--frozen` builds that exact commit everywhere; `caravan update MODULE` moves it to the ref's latest commit. Local directories are rebuilt when their files change.

For per-distribution build flags, add `configure_args` and `env` to the `requires` line in `cpanfile`. Caravan also applies YAML [CPAN.pm distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions) from `vendor/prefs` (and `CARAVAN_DISTROPREFS`). If a build fails with Caravan where cpanm succeeds, run `caravan install --show-logs` or `CARAVAN_DISABLE=all caravan install -j 1 -v`. See `man caravan-add` and `man caravan-env`.

## Aliases for cpanm, cpm, Carton, and Carmel

`caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` turn those tools' common commands into the main CLI's, and run them. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `caravan` binary. They're there to make moving to Caravan easy, not to behave as the old tools did: the output, the exit status, `caravan.toml` and the `CARAVAN_*` settings are the main CLI's. Any other option or command exits 2 with a message naming the main-CLI form. `caravan cpanm --help` (or `caravan help cpanm`) lists what each alias takes.

### cpanm

| cpanm | runs |
|---|---|
| `cpanm Plack` | `caravan lib install -t Plack` (tests run, as in cpanm) |
| `cpanm -n Plack` | `caravan lib install Plack` |
| `cpanm -L DIR Plack`, `cpanm -l DIR Plack` | `caravan lib install -L DIR Plack`, `-l DIR` |
| `cpanm Plack@1.0`, `cpanm Plack~1.0` | `caravan lib install Plack@1.0`, `'Plack>=1.0'` |
| `cpanm -f Plack` | `caravan lib install --reinstall -t -f Plack` |
| `--mirror URL`; `--mirror-only` or `--from URL` | `-i URL`; `--default-index URL` |
| `-v`, `-q` | `-vv`, `-q` |
| `cpanm --installdeps .` | `caravan install`, with `-L local`: `--local` (it needs a `cpanfile`). Dependency tests don't run: use `caravan test-deps` |
| `--perl`, `-j`, `--cooldown`, `--dev`, `--pp`, `--with-feature`, `--with-recommends`, `--with-suggests` | the same `caravan lib install` options (`--pp` is `--pure-perl`). The last two are refused with `--installdeps .` |

Targets are cpanm's: modules, `AUTHOR/Dist-1.0.tar.gz`, paths, archive URLs, and `URL.git@ref`. A bare word is a module name even when a file has its name. `PERL_CPANM_OPT` is read, and with no targets on the command line they're read from stdin (`cpan-outdated -p | caravan cpanm`). The tests of a build Caravan reuses from `~/.caravan/builds/` aren't run again.

### cpm

| cpm | runs |
|---|---|
| `cpm install Plack` | `caravan lib install -L local Plack` |
| `cpm install -L DIR Plack` | `caravan lib install -L DIR Plack` |
| `cpm install -g Plack` | `caravan lib install Plack` (the perl's site library) |
| `cpm install` | `caravan install --local` (it needs a `cpanfile`) |
| `cpm install --cpanfile FILE` | `caravan install --local --cpanfile FILE` |
| `-w N`, `--mirror URL` | `-j N`, `-i URL` |
| `--test` | `-t` with modules. With a `cpanfile` it's refused: `caravan install` doesn't run dependency tests, `caravan test-deps` does |
| `--with-test`, `--with-develop` (no modules) | `caravan install --local --with-test`, `--with-develop` |
| `--perl`, `--cooldown`, `--feature`, `--pp`, `--show-build-log-on-failure` | the same `caravan lib install` options (`--pure-perl`, `--show-logs`) |

### Carton

| Carton | runs |
|---|---|
| `carton install` | `caravan install --local` |
| `carton install --deployment` | `caravan install --frozen --local` |
| `carton exec CMD` | `caravan exec -- CMD` |
| `carton list`, `carton tree` | `caravan list`, `caravan tree` |
| `carton show MODULE` | `caravan info MODULE` |
| `carton bundle` | `caravan package` (writes `vendor/cache` with an index) |

`carton install --cpanfile FILE` and `PERL_CARTON_CPANFILE` become `--cpanfile FILE`; the rest of Caravan doesn't read the variable. `carton update` is refused (exit 2): it would rewrite `cpanfile.snapshot` by Caravan's rules, not Carton's, so run `caravan update [MODULE]` yourself. `carton check` is refused too, as Caravan has no check that installs nothing (`caravan install --frozen` installs, and fails when the snapshot doesn't satisfy the cpanfile). So is `carton install --cached`: Carton falls back to CPAN for what `vendor/cache` lacks, while `caravan install --cached --local` installs from `vendor/cache` only, offline.

### Carmel

| Carmel | runs |
|---|---|
| `carmel install` | `caravan install` |
| `carmel exec CMD`, `carmel run CMD` | `caravan exec -- CMD` |
| `carmel rollout` | `caravan install --frozen --local --with-test --with-develop` |
| `carmel list`, `carmel tree` | `caravan list`, `caravan tree` |
| `carmel show MODULE`, `carmel info MODULE` | `caravan info MODULE` |
| `carmel look MODULE` | `caravan look MODULE` |
| `carmel diff` | `caravan diff` |
| `carmel package` | `caravan package` |

`PERL_CARMEL_CPANFILE` becomes `--cpanfile FILE`; the rest of Caravan doesn't read it. `carmel update` is refused (exit 2) for the same reason as `carton update`: run `caravan update [MODULE]`.

### Switching from Carton or Carmel

Run `caravan install` in an existing checkout, commit the new `cpanfile.snapshot.sha256`, and ignore `.caravan/` and `local/`. Teammates can keep using Carton, Carmel or cpm on the same snapshot. When one of them changes the snapshot, run `caravan install` and commit the updated `cpanfile.snapshot.sha256`.

| Familiar command | With Caravan |
|---|---|
| `cpanm -nL mylib Plack` | `caravan lib install -L mylib Plack` |
| `cpm install -L mylib Plack` | `caravan lib install -L mylib Plack` |
| `cpm install --feature mysql` | `caravan install --feature mysql --local` |
| `carmel install` | `caravan install` |
| `carton install` or `carmel rollout` | `caravan install --local` |
| `carton install --deployment` | `caravan install --frozen --local` |
| `carton install --cached` | `caravan install --cached --local` |
| `carton exec -- CMD` or `carmel exec -- CMD` | `caravan exec -- CMD` |
| `carton update Plack` or `carmel update Plack` | `caravan update Plack` |
| `carton bundle` or `carmel package` | `caravan package` |

Note: pass `--all-features` to match Carton's feature behavior, and `--with-test --with-develop` with `--local` to include test and develop modules like Carton and `carmel rollout`. `local/` gets runtime modules only: `carmel rollout` also copied the modules your dependencies need to configure and build, and Caravan leaves those out. `caravan install --local` takes over a `local/` that Carton or `cpanm -L` filled; from then on Caravan replaces `local/lib/perl5` as a whole, so don't add files there by hand.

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

The perl still has to meet the cpanfile's `requires 'perl'`. For a complete CI workflow, see [GitHub Actions](#github-actions).

#### How does Caravan relate to cpanm, Carton, Carmel, and cpm?

Caravan does their jobs in one binary. Its aliases (`caravan cpanm`, `caravan cpm`, `caravan carton`, `caravan carmel`) run their common commands as Caravan's, to make moving over easy. See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel).

#### How do I run a Perl script that needs CPAN modules?

Name the modules with `--with`: `caravan run --with Text::Table::Tiny report.pl`. You don't need a project, `sudo` or local::lib, and Caravan doesn't touch the system perl's library: the modules go into an environment under `~/.caravan`, and the same command again installs nothing. To keep the list with the script, so it runs without `--with`, put it in a `=for cpanfile` block. See [Run scripts and commands](#run-scripts-and-commands-run-exec).

#### Can my team keep using Carton, Carmel or cpm?

Yes. Caravan reads and writes the same `cpanfile` and `cpanfile.snapshot`, and keeps its checksums in a separate file. `cpm install` reads both files too, and installs the versions the snapshot pins. See [Switching from Carton or Carmel](#switching-from-carton-or-carmel).

#### Should I commit `cpanfile.snapshot` in my CPAN module's repository?

You don't have to. The snapshot pins versions for development and CI, but people who install your module from CPAN never use it: their installer reads the requirements in the distribution's `META.json`.

To leave the snapshot out, add `cpanfile.snapshot` and `cpanfile.snapshot.sha256` to `.gitignore`. Then `caravan install` takes the newest releases the cpanfile allows, so CI finds out when a new release of a dependency breaks your module. Builds still come from `~/.caravan/builds/`, so it stays fast. If you build releases with Minilla, which packs only the files git tracks, the ignored snapshot stays out of the tarball too. With [setup-caravan](#github-actions), set `cache-dependency-path: cpanfile`, because the cache key comes from `cpanfile.snapshot` by default.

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
