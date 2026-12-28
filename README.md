# bead

A fast CPAN installer and Perl project manager, written in Rust.

bead builds distributions in parallel, shares builds across projects, and downloads ready-to-use perls when you need them. It reads and writes the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel.

[Highlights](#highlights) · [Installation](#installation) · [Features](#features) · [Everyday tasks](#everyday-tasks) · [Advanced topics](#advanced-topics) · [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel) · [Speed](#speed) · [FAQ](#faq) · [License](#license)

## Highlights

- One binary that installs modules, manages projects, and manages perls, in place of cpanm, cpm, Carton, and Carmel. It needs no CPAN modules to run.
- [17 times faster](#speed) than `cpanm -L`, and about 5 times faster than `cpm`, installing Dist::Zilla from scratch.
- [Manages projects](#projects) with `cpanfile` and `cpanfile.snapshot`, in the formats Carton and Carmel use, plus SHA-256 checksums for every archive.
- Builds each release once and reuses the build in every project on the same perl.
- [Runs scripts](#scripts) that list their own modules in POD.
- [Installs CPAN commands](#tools) such as `ack` and `perltidy`, each in an environment of its own.
- [Downloads and pins](#perl-versions) perl versions.
- Checks dependencies against the CPAN Security Group's advisories, and can hold back fresh releases for a [cooldown](#release-cooldown).
- Includes [`cpanm`, `cpm`, `carton`, and `carmel` aliases](#the-cpanm-and-carton-aliases) that run those tools' common commands as bead's, to make moving over easy.
- Runs on macOS and Linux.
- Written by Tatsuhiko Miyagawa, the author of cpanm, Carton, and Carmel.

## Installation

bead runs on macOS and Linux. Install it with Cargo, Homebrew, or the install script:

```sh
cargo install bead                                    # From crates.io
brew install miyagawa/tap/bead                        # Homebrew
curl -fsSL https://bead.cpanmin.us/install.sh | sh    # The install script
```

Then install the man pages: `bead generate man DIR` writes them into `DIR/man1`, `DIR/man5`, and `DIR/man7` (for example `bead generate man ~/.local/share/man`). Run it again after upgrading bead.

### Requirements

- **Perl 5.24 or newer is supported.** Perl 5.12–5.22 is expected to work (not tested in CI). Perl older than 5.12 is refused.
- **Build tools:** bead needs no CPAN modules, but building distributions requires `perl`, `make`, and a C compiler for XS modules. bead can download `perl` for you, and it also works with the system perl and with perls from perlbrew and plenv.
- **macOS:** We strongly recommend installing your own perl, with perlbrew, plenv, or `bead perl install`, instead of using `/usr/bin/perl`.

## Documentation

The main CLI's commands take `-h` (short help) and `--help` (full help). `bead help COMMAND` opens the command's man page on a terminal once the man pages are installed, and prints the full help otherwise.

The man pages start at `man bead`. Each command has its own (`man bead-install`, `man bead-lib-install`), `man bead-toml` covers `bead.toml` keys, and `man bead-env` covers environment variables.

How bead works inside, and how it differs from the Perl tools it follows, is in [docs/DESIGN.md](docs/DESIGN.md).

## Features

### Projects

bead manages a project's modules with a `cpanfile` and a lock file, as Carton and Carmel do:

```console
$ git init -q example && cd example

$ bead init --perl 5.44
Created cpanfile
Pinned perl 5.44.0 (~/.bead/perls/5.44.0.1/bin/perl) in .perl-version
Created .gitignore with local/ and .bead/

$ bead add Plack
Adding Plack to cpanfile
Installed 36 dists in 347ms (all reused)
 + Plack 1.0057
 … and 35 more

$ bead run -MPlack -e 'print "Plack $Plack::VERSION on perl $^V\n"'
Plack 1.0057 on perl v5.44.0
```

Commit `cpanfile`, `cpanfile.snapshot`, `cpanfile.snapshot.sha256`, and `.perl-version`. A teammate's checkout installs exactly the same versions:

```console
$ git clone -q https://github.com/example/project.git && cd project

$ bead install --frozen
Up to date (36 dists)

$ bead install --frozen --local
Up to date (36 dists)
Copied 29 dists into …/project/local
```

See [Everyday tasks](#everyday-tasks) for every project command.

### Scripts

A script can list the modules it needs in a `=for cpanfile` POD block. bead installs them into an environment of the script's own:

```console
$ cat hello.pl
#!/usr/bin/env perl
=for cpanfile
Text::Table::Tiny
=cut

use Text::Table::Tiny 'generate_table';

print generate_table(rows => [['name', 'version'], ['perl', sprintf '%vd', $^V]], header_row => 1), "\n";

$ bead run hello.pl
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

The list ends at a blank line or at `=cut`. `=begin cpanfile` … `=end cpanfile` works too, for a list with blank lines or comments. The next run installs nothing and uses the same versions. A `#!/usr/bin/env -S bead run --script` line makes the script run on its own. See [Run scripts and commands](#run-scripts-and-commands-run-exec).

### Tools

bead installs commands from CPAN on your `PATH`, each with modules of its own, on the perl you choose:

```console
$ bead tool install --perl 5.44 App::Ack
Installing App::Ack as a tool, for perl 5.44.0 (~/.bead/perls/5.44.0.1/bin/perl)
Installed 2 dists in 416ms (built 2)
 + File-Next 1.18
 + ack v3.10.0
Installed ack v3.10.0: ack

$ ack --version
ack v3.10.0 (standard build)
Running under Perl v5.44.0 at ~/.bead/perls/5.44.0.1/bin/perl
```

Add modules for one run with `bead run --with`, without a project or a tool:

```console
$ bead run --with JSON::MaybeXS -E 'use JSON::MaybeXS; say encode_json({perl => "$^V"})'
Installed 2 dists in 1.07s (built 2)
 + Cpanel-JSON-XS 4.86
 + JSON-MaybeXS 1.004008
{"perl":"v5.34.1"}
```

See [Install CPAN commands on your PATH](#install-cpan-commands-on-your-path-tool).

### Perl versions

bead downloads [relocatable-perl](https://github.com/skaji/relocatable-perl) builds. It can also find and use the perls you already have from plenv, perlbrew, and `PATH`:

```console
$ bead perl install 5.42
Downloading perl 5.42.2.0 (https://github.com/skaji/relocatable-perl/releases/download/5.42.2.0/perl-darwin-arm64.tar.gz)
Installed perl 5.42.2.0 into ~/.bead/perls/5.42.2.0

$ bead perl pin 5.42
Pinned perl 5.42.3 (~/.plenv/versions/5.42.3/bin/perl) in .perl-version

$ bead run -e 'print "$^V\n"'
v5.42.3
```

`bead perl pin 5.42` took plenv's 5.42.3, the newest 5.42 installed. See [Manage perls](#manage-perls-perl).

### The cpanm and Carton aliases

`bead cpanm`, `bead cpm`, `bead carton`, and `bead carmel` take those tools' common commands and run the main CLI's command for each, so moving a script or a habit over is easy. The output and the exit status are bead's:

```console
$ bead cpanm -nL mylib Try::Tiny
Installed 1 dist into …/mylib (perl 5.34.1)
To use …/mylib in your shell:
  export PERL5LIB="…/mylib/lib/perl5${PERL5LIB:+:$PERL5LIB}"
```

That's `bead lib install -L mylib Try::Tiny`. An option an alias doesn't take is refused, naming what to use instead:

```console
$ bead cpanm --scandeps Plack
bead cpanm: --scandeps isn't supported. Use `bead tree` or `bead info` in a project, or `bead lib info` or `bead lib install --dry-run [-v]` outside one.
```

A Carton project needs no conversion. `bead carton install` is `bead install --local`, which reads the same snapshot and adds `cpanfile.snapshot.sha256`:

```console
$ bead carton install
Installed 1 dist in 195ms (all reused)
 + Try-Tiny 0.32
Copied 1 dist into …/app/local
```

See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel) and [Switching from Carton or Carmel](#switching-from-carton-or-carmel).

## Everyday tasks

Project commands search for `cpanfile` in the current directory and its parents, stopping at the Git root. The commands that install (`install`, `add`, `remove`, `update`, `test-deps`, `run`, and `lib install`) take `-q` (errors only), `-v` (per-distribution steps), and `-vv` (full build output), before or after the command name (`bead -q install`). Each run's build logs are in `~/.bead/work/<run>/`: `build.log` for the run, and one log for each distribution it builds, such as `DBD-SQLite-1.76.log`. A failure names its distribution's log. Set `BEAD_LOG_DIR` to put the logs somewhere else, for CI to upload.

Run `bead help COMMAND` or `man bead-COMMAND` for the complete option list of any command below.

### Lock files and sharing

Already have a `cpanfile`? Run `bead install` in your checkout.

Outside a project, `bead add` creates a `cpanfile` at a Git root or in an empty directory (never in `$HOME`). At a Git root it also adds `.bead/` and `local/` to `.gitignore`. It writes the `requires` line, builds the module and its dependencies, and writes two lock files:

- **`cpanfile.snapshot`** — exact distribution versions (including build dependencies) shared by your team.
- **`cpanfile.snapshot.sha256`** — SHA-256 checksums for each CPAN archive. bead checks downloaded archives, and the builds it reuses, against it. Keeping checksums in a separate file lets Carton and Carmel read `cpanfile.snapshot`.

Commit `cpanfile`, `cpanfile.snapshot`, and `cpanfile.snapshot.sha256` (plus `.perl-version` if you pinned a perl). Ignore `.bead/` and `local/`. After checkout, a teammate runs:

```sh
bead install
bead exec -- plackup app.psgi
```

`bead run plackup app.psgi` does both in one step. `bead run` installs the project first when it isn't installed or its install is out of date; `bead exec` never installs or goes online. Neither requires setting `PERL5LIB`.

### Start a project and edit requirements (`init`, `add`, `remove`)

```sh
bead init                        # Create an empty cpanfile
bead init --perl 5.44            # Also pin perl 5.44 in .perl-version
bead add DBI DBD::SQLite         # Add runtime requirements and install
bead add Plack@1.0051            # Require an exact version
bead add 'Plack>=1.0,<2'         # Require a version range (quote < and >)
bead add --test Test::Fatal      # Add to the test section
bead add --develop Perl::Tidy    # Add to the develop section
bead remove DBD::SQLite          # Remove from all sections and reinstall (or bead rm)
```

- **`init`**: Creates an empty `cpanfile` and updates `.gitignore` at a Git root. It never overwrites an existing `cpanfile` or `.perl-version`. Inside another project it refuses unless you pass `-f` / `--force`. See `man bead-init`.
- **`add`**: Adds requirements, installs them, and updates `cpanfile.snapshot`. Adding an existing module replaces its requirement in that section. `add` and `remove` edit plain one-line requirements; for anything else they name the line for you to change by hand. Use `--test`, `--develop`, `--build`, `--configure`, or `--phase NAME` to choose a section (project installs use `runtime`, `test`, and `develop`). Restores `cpanfile` if the install fails. See `man bead-add`.
- **`remove`**: Removes `requires`, `recommends`, and `suggests` lines for each module across all sections, then reinstalls. A module stays in the snapshot if another dependency needs it. See `man bead-remove`.

### Install, list, update, and diff (`install`, `list`, `update`, `diff`)

```sh
bead install                     # Install, keeping the snapshot's versions that still fit (or bead i)
bead install --frozen            # CI: exactly the snapshot's versions, or fail
bead install --local             # Also copy runtime modules into local/
bead install --feature mysql     # Enable a cpanfile feature (repeat for more)
```

- **`install`**: Installs the cpanfile's modules, keeping the versions in `cpanfile.snapshot` that still fit and updating the snapshot as needed. It reuses builds from `~/.bead/builds/`. The snapshot covers every feature; only selected features go on `@INC`. Common flags:
  - `--frozen`: never change the snapshot. It fails if the snapshot is missing or doesn't satisfy the cpanfile, and without `cpanfile.snapshot.sha256` it warns that the archives aren't checked.
  - `--local`: also copy the runtime modules into `local/` (add `--with-test` or `--with-develop` to copy those phases too).
  - `--cached`: take CPAN archives only from `vendor/cache`, made by `bead package`, and download none, for offline installs.
  - `-j N` / `--jobs N`: build N at a time (default: the CPU count).
  - `--feature NAME`, `--all-features`, `--no-features`: choose the cpanfile's features.
  - `--show-logs` / `--no-show-logs`: show or hide the end of a failed build's log.

  `bead install` doesn't run the dependencies' tests: `bead test-deps` does.

  See `man bead-install`.

```sh
bead list                        # List installed distributions by main module and version
bead list --outdated             # Show newer CPAN releases (exits 1 if any are available)
bead list --outdated --dev       # Also show TRIAL releases newer than the stable ones
bead update Plack                # Update Plack within cpanfile limits
bead update Plack@1.0051         # Take exactly that release
bead update                      # Update all dependencies
bead diff                        # Compare cpanfile.snapshot against HEAD (with changelogs)
bead diff v1.0                   # Compare against a Git tag or commit
bead diff old.snapshot new.snapshot
bead diff --code=Plack,URI       # Show source diffs for specific modules
```

- **`list`**: Prints every distribution in the project. `--outdated` checks for newer releases, explains what holds any back, and reports security advisories. `--dev` also shows TRIAL releases newer than the pinned and newest stable versions, without changing the exit status. See `man bead-list`.
- **`update`**: Installs newer versions allowed by `cpanfile`, updates `cpanfile.snapshot`, and checks security advisories. With module names, updates only those modules and what they need. A module satisfied by core perl stays on core unless you name it. See `man bead-update`.
- **`diff`**: Lists added, removed, and changed distributions, security advisory changes, and changelog entries. Pass `--no-changes` to skip changelogs, or `--code[=MODULE,...]` to view source diffs instead. See `man bead-diff`.

### Run scripts and commands (`run`, `exec`)

```sh
bead run app.pl
bead run -MPlack -e 'print "$Plack::VERSION\n"'
bead run --with Data::Printer script.pl
bead exec -- prove -lr t
```

- **`run`**: Runs a `.pl`/`.t` file, a file with a Perl `#!` line, perl switches (`-e`, `-M`), or any command. In a project, it installs first when `cpanfile`, `cpanfile.snapshot`, or the perl has changed. Pass `--frozen` to refuse snapshot changes. Put bead options before the script name. See `man bead-run`.
  - **Ad-hoc modules:** `--with MODULE` (repeatable) adds modules for this run only, without touching `cpanfile` or the project's pins. It takes what `bead add` takes: a name, `Foo@1.0`, a range, `Foo/Bar.pm`, or a module from a source (`Foo@./dir`, `Foo@dist:AUTHOR/Foo-1.0.tar.gz`, `Foo@git+https://…#ref`). A relative path is from the current directory.
  - **Standalone scripts:** Add a `=for cpanfile` (or `=begin cpanfile` … `=end cpanfile`) POD block or pass `--script` to give a script its own isolated environment in `~/.bead/scripts/`, even inside a project. Run `bead run --refresh script.pl` to check for newer versions.

```perl
#!/usr/bin/env -S bead run --script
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

- **`exec`**: Needs a `bead install` first (or use `bead run`, which installs). Runs a command with the project's perl and scripts on `PATH` and its runtime, test, and develop modules on `@INC`. It excludes `site_perl`, OS vendor directories, and the shell's `PERL5LIB` (set `BEAD_KEEP_PERL5LIB=1` to keep `PERL5LIB`). Put `--` before the command so its options pass through. `bead exec` replaces itself with the command (same PID, signals, and exit status). See `man bead-exec`.

### Inspect dependencies (`tree`, `info`, `look`)

```sh
bead tree                        # Full dependency tree from cpanfile
bead tree Plack                  # Dependencies of Plack
bead tree --invert URI           # Which requirements pull in URI?
bead info Plack                  # Its pin, requirements, and what requires it
bead info --outdated Plack       # Is there a newer release, and can bead update take it?
bead info --path Plack           # Just its build directory
bead look Plack                  # A shell in its build directory
```

- **`tree`**: Shows each distribution once under the first requirement that needs it, tagging build-only edges with `[configure]`, `[build]`, or `[test]`. Use `-i` / `--invert` to trace a module back to `cpanfile`. See `man bead-tree`.
- **`info`**: Describes a module as the project has it: the distribution and where its pin came from, the abstract, license and links, its runtime requirements with the version the project uses for each (the pin, `core`, or `not pinned`), what requires it, and its directory in `~/.bead/builds/`. It reads local files only; a `latest` line comes from the copy of the index bead already has. `--outdated` asks the index and says whether `bead update` takes the newer release or what holds it back. `--all` lists every phase's requirements and each package, `--path` prints only the build directory, and `--json` prints every field. Before `bead install` has built it, it shows what the snapshot records. It exits 1 for a module the project doesn't have: `bead lib info` describes any release. See `man bead-info`.
- **`look`**: Opens `$SHELL` in that build directory, to read the source as it was built. It's shared by every project using that release, so change nothing there. Outside a project, `bead lib look Plack` unpacks the release afresh under `~/.bead/work/` instead (`Plack@1.0050`, `--dev`, `--perl`). See `man bead-look` and `man bead-lib-look`.

### Audit and test dependencies (`audit`, `test-deps`)

```sh
bead audit                       # Check cpanfile.snapshot for known advisories
bead audit --fix                 # Upgrade to fixed versions within cpanfile limits
bead audit --fix --force         # Also change cpanfile limits that alone block a fix
bead test-deps                   # Run test suites of all dependencies
bead test-deps -j 2 --timeout 300 Plack URI
bead test-deps --frozen           # CI, with lock-test-deps: only what the snapshot pins
```

- **`audit`**: Checks `cpanfile.snapshot` against the CPAN Security Group's advisories and exits 1 if any remain open. Use `--json` for machine output or `--offline` to read the local cache (`--fix` ignores both). `bead update` and `bead list --outdated` run this check too (set `BEAD_NO_AUDIT=1` to skip those; `bead audit` always runs). Acknowledge false positives with `[[audit.ignore]]` in `bead.toml`. See `man bead-audit`.
- **`test-deps`**: Runs dependency test suites against the project's pinned versions, including reused builds. `bead install` doesn't run them. Options: `-j N` / `--jobs N`, `--timeout SECONDS` (default: 1800, or `test-timeout` in `bead.toml`), and `-q` to print only the failures. The modules only the tests need are resolved for that run, against the project's versions, and `cpanfile.snapshot` isn't written. See `man bead-test-deps`.

  To pin them, set `lock-test-deps = true` under `[install]` in `bead.toml` (or `export BEAD_LOCK_TEST_DEPS=1`):

  - `bead install` and `bead update` also resolve what each dependency's tests require and pin it in `cpanfile.snapshot`, at one version of each module. A test requirement can raise a pin, and one that conflicts with another requirement fails the install.
  - Those modules stay off `@INC` for `bead exec` and `bead run`, and out of `local/`.
  - `bead test-deps` runs the suites with the pinned set. It installs first when the project is out of date, as `bead run` does.
  - `bead install --frozen` skips the test-only modules, so deploys don't build them. `bead test-deps --frozen` builds them, and fails if a test requirement isn't pinned.
  - A pin only another OS's tests need is kept by `bead install`; a full `bead update` drops it, and that OS's next install adds it again.
  - Turn the setting off, and the next `bead install` drops the test-only pins.

### Package for offline installs (`package`)

```sh
bead package                     # Copy CPAN archives and an index into vendor/cache
bead package --cached            # Copy only from bead's download cache (no network)
```

Run `bead install` first, then `bead package`, and ship `vendor/cache` with the project. On the offline host, run `bead install --frozen --cached` (add `--local` for a `local/` copy). Supply local, URL, and Git sources separately. See `man bead-package`.

### Install modules outside a project (`lib`)

Use `bead lib` to install modules into a perl's site library or a `local::lib` directory. It ignores `cpanfile`, `bead.toml`, `.perl-version`, and the shell's `PERL5LIB`.

```sh
bead lib install Perl::Tidy              # Into the site library of the perl on PATH (or BEAD_PERL)
bead lib install -l ~/perl5 Plack        # Into local::lib ~/perl5 (counts site library)
bead lib install -L extlib Plack         # Into extlib with all non-core deps
bead lib install --perl 5.44 Plack       # Into perl 5.44 (downloaded if needed)
bead lib list                            # List distributions in the site library (or -l DIR)
bead lib info Plack                      # The release an install would pick, and what's installed
bead lib look Plack                      # A shell in a fresh unpack of its latest release
bead lib uninstall --dry-run Plack       # Preview removal
bead lib uninstall Plack                 # Remove its files (not its dependencies)
```

`bead lib install` copies builds from `~/.bead/builds/` like `cpm`. Pass `--use-install-command` to run each distribution's own install step, like `cpanm`. Installing a module that's already there upgrades it to the newest release, which can affect other programs using that perl. bead refuses a project's `local/` (one that `bead install --local` or `carmel rollout` made), since the project's next install would replace it. Other common flags: `--reinstall`, `-t` / `--test`, `-f` / `--force`, `-j N`, `--pure-perl`, `--with-recommends`, `--with-suggests`, and `--dev` (take developer releases too). `bead lib install --dry-run` (`-n`) prints the distributions an install would build, as a tree, and installs nothing; add `-v` for each one's requirements. If the site library isn't writable, bead refuses instead of running `sudo`. See `man bead-lib` and `man bead-lib-install`.

`bead lib info Plack` describes the release `bead lib install Plack` would pick (`Plack@1.0050` or `'Plack>=1.0,<1.1'` names another) and says what the site library has of it, or the `local::lib` with `-l` / `-L`. It never downloads an archive: when `~/.bead/builds/` has a build of the release, it shows the abstract, license, links and requirements from it, with what's installed for each requirement; otherwise it shows the index's fields. For a release on public CPAN it asks MetaCPAN for the release date and says when the cooldown holds the latest release back. `--offline` reads the cached index and asks no server. With `--default-index`, or for a module a private index lists, no name goes to a public service. Inside a project it still ignores the project's indexes, and says so. `--json` prints every field. See `man bead-lib-info`.

### Install CPAN commands on your PATH (`tool`)

Use `bead tool` to install standalone CLI tools (`ack`, `perltidy`, `dzil`, `sqitch`). Each tool gets its own environment under `~/.bead/tools/<Dist>/` and a launcher in `~/.local/bin` by default (`BEAD_TOOL_BIN_DIR` names another; see `man bead-tool-install`), isolated from your projects and `PERL5LIB`.

```sh
bead tool install App::Ack                     # Installs ack
bead tool install Perl::Tidy                   # Installs perltidy
bead tool install --perl 5.44 Dist::Zilla      # Installs dzil on perl 5.44
bead tool install App::Sqitch --with DBD::Pg   # Installs sqitch with an extra module
bead tool list                                 # List installed tools, commands, and perls
bead tool upgrade --all                        # Upgrade all tools
bead tool upgrade --all --perl 5.44            # Move all tools to perl 5.44
bead tool uninstall ack                        # Remove by module, dist, or command name
```

A tool stays on the perl it was installed with until you upgrade it with `--perl`. bead refuses to overwrite or delete launchers it didn't create unless you pass `--force`. See `man bead-tool` and `man bead-tool-install`.

### Manage perls (`perl`)

bead downloads ready-to-use [relocatable-perl](https://github.com/skaji/relocatable-perl) builds into `~/.bead/perls/` and checks GitHub's SHA-256 checksums. For a release with no published checksum, bead records the first download's checksum and refuses a different one later.

```sh
bead perl list                   # List perls from bead, plenv, perlbrew, and PATH
bead perl list --available       # Also show downloadable versions
bead perl install 5.44           # Download the newest 5.44 (no-op if installed; -f reinstalls)
bead perl pin 5.44               # Write .perl-version (downloads if needed)
bead perl pin system             # Pin the perl on PATH
bead perl find                   # Print the path to the pinned perl (never downloads)
bead perl uninstall 5.42         # Remove a perl bead installed
```

**Which perl runs a project?** bead checks in order:
1. `BEAD_PERL` (version, `system`, installed name, or path).
2. `.perl-version` at or above the project root (`bead install` downloads a missing version; `bead exec` and `bead run` fail instead of downloading).
3. The perl on `PATH`. If it doesn't satisfy `requires 'perl'` in `cpanfile` (write `'5.036'` or `'v5.36.0'`, not `'5.36'`), bead picks a matching installed perl or downloads one (unless downloads are off). A perl you chose with `BEAD_PERL` or `.perl-version` must meet `requires 'perl'` too: bead fails rather than pick another.

**Core modules and `requires 'perl'`.** The snapshot is for every perl from `requires 'perl'` up. A dual-life module that perl's core has too old for the cpanfile is pinned from CPAN (`requires 'Carp', '1.50'` with `requires 'perl', '5.024'` pins Carp-1.50, as 5.24's core Carp is 1.40). On a perl whose own core copy is newer, `bead install` uses core's and says so (`Using core Carp 1.54 (perl 5.44.0) in place of the pinned Carp-1.50`); the snapshot keeps the pin.

If `plenv` is on your `PATH` and lacks a bead-installed version pinned in `.perl-version`, run scripts through `bead run` or `bead exec`. See `man bead-perl`.

## Advanced topics

### Docker and deploy (`--frozen --local`)

To run your app without bead, install into `local/` on a machine with the same OS, architecture, and perl, then run plain `perl`:

```dockerfile
COPY cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 ./
RUN bead install --frozen --local
COPY . .
CMD ["perl", "-Ilocal/lib/perl5", "local/bin/plackup", "app.psgi"]
```

Add `local/` and `.bead/` to `.dockerignore`. `--frozen` fails if `cpanfile.snapshot` is missing or cannot satisfy `cpanfile`. `--local` copies the runtime dependencies into `local/` (add `--with-test` or `--with-develop` if needed). When the modules change, bead replaces `local/lib/perl5` as a whole, so files you add there by hand are lost; files you add in `local/bin`, `local/man`, or next to them are kept. If the swap fails, bead puts the old copy back.

One `cpanfile.snapshot` works across macOS and Linux. If your `cpanfile` has OS-specific conditions (`if ($^O eq 'linux')`), run `bead install` on Linux too and commit the added pins; later updates on macOS keep them. Run it on Linux again when new Linux-only requirements appear. To run plain `perl` against bead's build cache without `local/`, use `perl -I.bead -MBead::Setup app.pl` with the perl the project installed with. See `man bead-install`.

### Private indexes and mirrors

A package index is any CPAN-style mirror or local directory with `modules/02packages.details.txt.gz`. Add private indexes ahead of public CPAN with `-i` / `--index` (repeatable), or replace public CPAN entirely with `--default-index`. With `-i`, a module your index doesn't list is looked up on public CPAN services, so its name leaves the machine; `--default-index` keeps names private.

```sh
bead add -i https://pan.corp.example/ Corp::Util
export BEAD_DEFAULT_INDEX=https://cpan.corp.example/
bead install --frozen
bead tool install Perl::Critic
```

bead keeps a copy of each index and checks with its server on every run whether it has changed. That check takes a few milliseconds when nothing changed, so a module published a moment ago is found. To skip the check for a while, `export BEAD_INDEX_MAX_AGE=1h` (or set `index-max-age = "1h"` under `[install]` in `bead.toml`). If the server can't be reached, bead uses the copy it has and says so.

Downloaded archives are kept in `~/.bead/cache/dists/` (`$BEAD_CACHE_DIR/dists/`) and never downloaded twice. On CPAN a file name such as `MIYAGAWA/Plack-1.0057.tar.gz` always means the same file, so bead never checks for a newer copy. If a private mirror replaces an archive with a different file of the same name:

1. Delete that file from `~/.bead/cache/dists/` (or delete the whole `dists` directory).
2. Run `bead lib install --reinstall Module` with the same index. Until then, bead keeps using its build of the old archive from `~/.bead/builds/`.
3. In a project, `cpanfile.snapshot.sha256` still has the old archive's checksum, so `bead install` refuses the new one and names it. Once you've checked the new archive, delete its line from `cpanfile.snapshot.sha256` and run `bead install` again.

`bead add -i` also saves the index in `bead.toml`. You can also declare indexes yourself:

```perl
# cpanfile: an index searched before public CPAN
mirror 'https://pan.corp.example/';
requires 'Corp::Util';
```

```toml
# bead.toml: an index searched before public CPAN
[[index]]
name = "corp"
url = "https://pan.corp.example/"

# bead.toml: replace public CPAN entirely
[[index]]
name = "mirror"
url = "https://cpan.corp.example/"
default = true

# bead.toml: an index used only for the modules [sources] names
[[index]]
name = "vendor"
url = "https://vendor.example/cpan/"
explicit = true

[sources]
"Vendor::SDK" = { index = "vendor" }
```

The first index that lists a module owns it: if that index doesn't have the version you asked for, bead fails instead of trying public CPAN. With indexes besides the default, `--frozen` needs `cpanfile.snapshot.sha256` with every archive's checksum. See `man bead-toml` and `man bead-env`.

### `.netrc` logins

Keep credentials out of `cpanfile` and `bead.toml` by putting index logins in `~/.netrc` (or the file in `NETRC`):

```
machine darkpan.example.com
  login alice
  password s3cret
```

bead sends the first matching `machine` entry as HTTP Basic auth (a password in the URL wins). Unlike `curl`, it ignores `default` entries, so the login doesn't go to every host. bead ignores the file if group or others can read it (`chmod 600 ~/.netrc`). Use `https://` URLs: over plain `http://` the password is sent unencrypted. Passwords are never written to `build.log`. See `man bead-env`.

### Proxies and custom CA certificates

bead reads the usual proxy variables: `https_proxy`, `http_proxy`, `all_proxy`, and `no_proxy` (HTTP and SOCKS proxies; `https://` proxies are not supported). To trust a company's CA, or a TLS-inspecting proxy's, point `SSL_CERT_FILE` at a PEM file or `SSL_CERT_DIR` at a directory of them:

```sh
export https_proxy=http://proxy.corp.example:3128
export SSL_CERT_FILE=/etc/ssl/corp-ca.pem
```

See `man bead-env`.

### Project settings in `bead.toml`

Commit a `bead.toml` next to `cpanfile` to share defaults for the main CLI's project commands (the `carton`, `carmel`, and `cpm install` aliases read it too; `bead lib`, `bead tool`, and standalone scripts ignore it):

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

**Precedence:** command-line flags > environment variables > `bead.toml` > defaults. Each setting is resolved independently. Lists replace lower levels (an empty value clears them), except package indexes, which combine in order (CLI, env, `cpanfile`, `bead.toml`). Set an env switch to `0` to turn off a `true` setting in `bead.toml`. A few settings have their own rules (`--pure-perl` is remembered, for one). Unknown keys are an error, and you can't turn off checksums or security audits with `bead.toml`. See `man bead-toml` for the details of each setting, and `man bead-env` for the environment variables.

### Multiple cpanfiles

To maintain a separate dependency set (for example, a background worker) in the same repository, pass `--cpanfile FILE` to any project command:

```sh
bead install --cpanfile cpanfile.worker
bead exec --cpanfile cpanfile.worker -- perl worker.pl
```

Each cpanfile gets its own snapshot (`cpanfile.worker.snapshot`) and its own install state while sharing `~/.bead/builds/`. See `man bead-install` and `man bead-env`.

### Pure-Perl installs

For hosts without a C compiler, portable `local/` directories, or fatpacking, pass `--pure-perl` to build distributions with `PUREPERL_ONLY=1` / `--pureperl-only`:

```sh
bead install --pure-perl --frozen --local
```

Pure-Perl builds are stored separately under `~/.bead/builds/<perl>-<arch>-pp/`. If a distribution has no pure-Perl fallback and compiles XS anyway, bead installs it and prints a warning naming the compiled extension. Set `pure-perl = true` in `bead.toml` or `export BEAD_PURE_PERL=1` to make it the default (`--no-pure-perl` or `BEAD_PURE_PERL=0` turns it off). `bead lib install` and `bead tool install` accept `--pure-perl` too. See `man bead-install` and `man bead-toml`.

### Release cooldown

Skip freshly uploaded CPAN releases to reduce supply-chain risk. Specify a duration up to 7 days (`90s`, `30m`, `12h`, `3d`; a bare number means days; `0` disables):

```sh
bead update --cooldown 3d
bead update --cooldown 3d --cooldown-exempt Plack Plack   # Plack may be newer
```

Use `export BEAD_COOLDOWN=3d` across commands or `cooldown = "3d"` in `bead.toml`. Works with `install`, `add`, `remove`, `update`, `list --outdated`, `audit --fix`, `test-deps`, `lib install`, and the aliases. Existing snapshot versions, exact pins (`== 0.30`), and `dist`, `url`, and `git` sources are not held back, nor are releases with no known upload date, such as a DarkPAN's. See `man bead-install` and `man bead-toml`.

### Git, URL, and local sources

Take a module from somewhere other than the index with `MODULE@SOURCE`:

```sh
bead add Plack@dist:MIYAGAWA/Plack-1.0051.tar.gz             # Exact CPAN archive, by PAUSE path
bead add Plack@./patches/Plack-1.0057-patched.tar.gz         # Local archive
bead add Plack@../my-fork                                    # Local directory
bead add Plack@https://example.org/Plack-1.0057.tar.gz       # Archive URL
bead add Plack@git+https://github.com/me/Plack.git#my-branch # Git repo, at a branch
```

The module name is required, and bead warns when the source doesn't seem to provide it. How bead reads an argument:

| You write | bead reads it as |
|---|---|
| `Plack`, `Plack@1.0051`, `'Plack>=1.0050'` | A module from the index, at a version or in a range |
| `lib` | The `lib` module, even if there's a `lib/` directory here |
| `Foo/Bar.pm`, `Foo/Bar.pm@1.0`, `Foo/Bar.pm@./fork` | The module `Foo::Bar`, as perl names its file (`bead add` writes `Foo::Bar`) |
| `./vendor/Foo-1.0.tar.gz`, `../my-fork`, `/abs/path`, `~/src/Foo` | A local archive or directory: a path starts with `./`, `../`, `/`, or `~/` |
| `dist:MIYAGAWA/Plack-1.0051.tar.gz` | A CPAN release, by its PAUSE path |
| `https://example.org/Plack-1.0057.tar.gz` | An archive URL |
| `git+https://github.com/me/Plack.git#my-branch` | A Git repository, at a branch, tag, or commit (also `git+ssh://`, `git+file://`, `git+git@host:path`) |
| `vendor/Foo-1.0.tar.gz`, `MIYAGAWA/Plack-1.0051.tar.gz` | An error that suggests `./vendor/Foo-1.0.tar.gz` (a local path), or for `AUTHOR/…` also `dist:MIYAGAWA/Plack-1.0051.tar.gz` (a CPAN release) |
| `lib/Foo/Bar.pm`, `./Foo/Bar.pm` | An error that suggests `Foo::Bar` |

Unlike cpanm, bead never looks at the disk to decide what an argument is. cpanm installs from a local file whenever one exists at the argument's path, so `MIYAGAWA/Plack-1.0051.tar.gz` is a local archive if that file is there and a CPAN release if not. In bead an argument means the same thing in every directory, whether or not a file of that name exists, because a local source has to be written as a path. A path is a file name, not a URL: `%20` in it is literal. `bead lib install` and `bead lib look` take the same sources, alone or as `MODULE@SOURCE`.

In `cpanfile`, write the same sources as options of `requires`:

```perl
requires 'Plack', dist => 'MIYAGAWA/Plack-1.0051.tar.gz';
requires 'Plack', url => 'file:patches/Plack-1.0057-patched.tar.gz'; # Relative to the cpanfile
requires 'Plack', url => 'file:../my-fork';                          # A local directory
requires 'Plack', url => 'https://example.org/Plack-1.0057.tar.gz';
requires 'Plack', git => 'https://github.com/me/Plack.git', ref => 'my-branch';
```

bead records the Git commit it used in `cpanfile.snapshot`, so `--frozen` builds that exact commit everywhere; `bead update MODULE` moves it to the ref's latest commit. Local directories are rebuilt when their files change.

For per-distribution build flags, add `configure_args` and `env` to the `requires` line in `cpanfile`. bead also applies YAML [CPAN.pm distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions) from `vendor/prefs` (and `BEAD_DISTROPREFS`). If a build fails with bead where cpanm succeeds, run `bead install --show-logs` or `BEAD_DISABLE=all bead install -j 1 -v`. See `man bead-add` and `man bead-env`.

## Aliases for cpanm, cpm, Carton, and Carmel

`bead cpanm`, `bead cpm`, `bead carton`, and `bead carmel` turn those tools' common commands into the main CLI's, and run them. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `bead` binary. They're there to make moving to bead easy, not to behave as the old tools did: the output, the exit status, `bead.toml` and the `BEAD_*` settings are the main CLI's. Any other option or command exits 2 with a message naming the main-CLI form. `bead cpanm --help` (or `bead help cpanm`) lists what each alias takes.

### cpanm

| cpanm | runs |
|---|---|
| `cpanm Plack` | `bead lib install -t Plack` (tests run, as in cpanm) |
| `cpanm -n Plack` | `bead lib install Plack` |
| `cpanm -L DIR Plack`, `cpanm -l DIR Plack` | `bead lib install -L DIR Plack`, `-l DIR` |
| `cpanm Plack@1.0`, `cpanm Plack~1.0` | `bead lib install Plack@1.0`, `'Plack>=1.0'` |
| `cpanm -f Plack` | `bead lib install --reinstall -t -f Plack` |
| `--mirror URL`; `--mirror-only` or `--from URL` | `-i URL`; `--default-index URL` |
| `-v`, `-q` | `-vv`, `-q` |
| `cpanm --installdeps .` | `bead install`, with `-L local`: `--local` (it needs a `cpanfile`). Dependency tests don't run: use `bead test-deps` |
| `--perl`, `-j`, `--cooldown`, `--dev`, `--pp`, `--with-feature`, `--with-recommends` | the same `bead lib install` options (`--pp` is `--pure-perl`) |

Targets are cpanm's: modules, `AUTHOR/Dist-1.0.tar.gz`, paths, archive URLs, and `URL.git@ref`. A bare word is a module name even when a file has its name. `PERL_CPANM_OPT` is read, and with no targets on the command line they're read from stdin (`cpan-outdated -p | bead cpanm`). The tests of a build bead reuses from `~/.bead/builds/` aren't run again.

### cpm

| cpm | runs |
|---|---|
| `cpm install Plack` | `bead lib install -L local Plack` |
| `cpm install -L DIR Plack` | `bead lib install -L DIR Plack` |
| `cpm install -g Plack` | `bead lib install Plack` (the perl's site library) |
| `cpm install` | `bead install --local` (it needs a `cpanfile`) |
| `cpm install --cpanfile FILE` | `bead install --local --cpanfile FILE` |
| `-w N`, `--mirror URL` | `-j N`, `-i URL` |
| `--test` | `-t` with modules. With a `cpanfile` it's refused: `bead install` doesn't run dependency tests, `bead test-deps` does |
| `--with-test`, `--with-develop` (no modules) | `bead install --local --with-test`, `--with-develop` |
| `--perl`, `--cooldown`, `--feature`, `--pp`, `--show-build-log-on-failure` | the same `bead lib install` options (`--pure-perl`, `--show-logs`) |

### Carton

| Carton | runs |
|---|---|
| `carton install` | `bead install --local` |
| `carton install --deployment` | `bead install --frozen --local` |
| `carton exec CMD` | `bead exec -- CMD` |
| `carton list`, `carton tree` | `bead list`, `bead tree` |
| `carton show MODULE` | `bead info MODULE` |
| `carton bundle` | `bead package` (writes `vendor/cache` with an index) |

`carton install --cpanfile FILE` and `PERL_CARTON_CPANFILE` become `--cpanfile FILE`; the rest of bead doesn't read the variable. `carton update` is refused (exit 2): it would rewrite `cpanfile.snapshot` by bead's rules, not Carton's, so run `bead update [MODULE]` yourself. `carton check` is refused too, as bead has no check that installs nothing (`bead install --frozen` installs, and fails when the snapshot doesn't satisfy the cpanfile). So is `carton install --cached`: Carton falls back to CPAN for what `vendor/cache` lacks, while `bead install --cached --local` installs from `vendor/cache` only, offline.

### Carmel

| Carmel | runs |
|---|---|
| `carmel install` | `bead install` |
| `carmel exec CMD`, `carmel run CMD` | `bead exec -- CMD` |
| `carmel rollout` | `bead install --frozen --local --with-test --with-develop` |
| `carmel list`, `carmel tree` | `bead list`, `bead tree` |
| `carmel show MODULE`, `carmel info MODULE` | `bead info MODULE` |
| `carmel look MODULE` | `bead look MODULE` |
| `carmel diff` | `bead diff` |
| `carmel package` | `bead package` |

`PERL_CARMEL_CPANFILE` becomes `--cpanfile FILE`; the rest of bead doesn't read it. `carmel update` is refused (exit 2) for the same reason as `carton update`: run `bead update [MODULE]`.

### Switching from Carton or Carmel

Run `bead install` in an existing checkout, commit the new `cpanfile.snapshot.sha256`, and ignore `.bead/` and `local/`. Teammates can keep using Carton, Carmel or cpm on the same snapshot. When one of them changes the snapshot, run `bead install` and commit the updated `cpanfile.snapshot.sha256`.

| Familiar command | With bead |
|---|---|
| `cpanm -nL mylib Plack` | `bead lib install -L mylib Plack` |
| `cpm install -L mylib Plack` | `bead lib install -L mylib Plack` |
| `cpm install --feature mysql` | `bead install --feature mysql --local` |
| `carmel install` | `bead install` |
| `carton install` or `carmel rollout` | `bead install --local` |
| `carton install --deployment` | `bead install --frozen --local` |
| `carton install --cached` | `bead install --cached --local` |
| `carton exec -- CMD` or `carmel exec -- CMD` | `bead exec -- CMD` |
| `carton update Plack` or `carmel update Plack` | `bead update Plack` |
| `carton bundle` or `carmel package` | `bead package` |

Note: pass `--all-features` to match Carton's feature behaviour, and `--with-test --with-develop` with `--local` to include test and develop modules like Carton and `carmel rollout`. `local/` gets runtime modules only: `carmel rollout` also copied the modules your dependencies need to configure and build, and bead leaves those out. `bead install --local` takes over a `local/` that Carton or `cpanm -L` filled; from then on bead replaces `local/lib/perl5` as a whole, so don't add files there by hand.

## Speed

Installing Dist::Zilla and its dependencies from scratch took **3.4 seconds** with `bead install`: 17 times faster than `cpanm -L` and about 5 times faster than `cpm`. These measurements used an Apple M5 Max (18 CPUs), perl 5.34.1 for every tool, and tests off. Each time is the median of three runs.

| Seconds | bead install | cpanm -L | cpm | carmel |
|---|---:|---:|---:|---:|
| Nothing downloaded or built | 3.4 | 58.2 | 17.9 | 60.2 |
| Fresh checkout, already built | < 0.1 | 57.4\* | 2.1 | 0.5 |

\* cpanm does not reuse builds. Times are rounded to 0.1 seconds.

## Contributing

To build bead from source, install [Rust](https://www.rust-lang.org/tools/install) 1.95 or later:

```sh
git clone https://github.com/miyagawa/bead.git
cd bead
cargo build --release
cp target/release/bead ~/.local/bin/
```

[tests/README.md](tests/README.md) explains the integration suites: bead's own, and the suites of cpanm, Carton, Carmel, and cpm, ported to run against bead or the original tool. Run them with `tests/bin/prove` after `cargo build --release`. [docs/DESIGN.md](docs/DESIGN.md) describes the code's layout and each part of Perl's toolchain that bead reimplements in Rust.

## FAQ

#### What platforms does bead support?

macOS and Linux, on x86_64 and arm64. bead compiles for Windows, but that port is not finished or tested: `bead perl install`, `bead tool install`, and `--sudo` don't work there yet. See [docs/DESIGN.md](docs/DESIGN.md).

#### Which perls does bead work with?

Perl 5.24 or newer is supported. Perl 5.12–5.22 is expected to work but is not tested in CI. See [Requirements](#requirements).

#### How does bead relate to cpanm, Carton, Carmel, and cpm?

bead does their jobs in one binary. Its aliases (`bead cpanm`, `bead cpm`, `bead carton`, `bead carmel`) run their common commands as bead's, to make moving over easy. See [Aliases](#aliases-for-cpanm-cpm-carton-and-carmel).

#### Can my team keep using Carton, Carmel or cpm?

Yes. bead reads and writes the same `cpanfile` and `cpanfile.snapshot`, and keeps its checksums in a separate file. `cpm install` reads both files too, and installs the versions the snapshot pins. See [Switching from Carton or Carmel](#switching-from-carton-or-carmel).

## Acknowledgements

bead follows the behaviour of [cpanm](https://metacpan.org/pod/App::cpanminus), [Carton](https://metacpan.org/pod/Carton), [Carmel](https://metacpan.org/pod/Carmel), and [cpm](https://metacpan.org/pod/App::cpm), and its integration tests are adapted from their suites. It reads `cpanfile` as [Module::CPANfile](https://metacpan.org/pod/Module::CPANfile) does, and version ranges as [CPAN::Meta::Requirements](https://metacpan.org/pod/CPAN::Meta::Requirements) does.

bead looks up releases on [MetaCPAN](https://metacpan.org) and [cpanmetadb](https://cpanmetadb.plackperl.org/), downloads perls from [relocatable-perl](https://github.com/skaji/relocatable-perl), checks advisories from the [CPAN Security Group](https://security.metacpan.org/), as [CPAN::Audit](https://metacpan.org/pod/CPAN::Audit) does, and applies [CPAN.pm distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions). Its Windows support is modeled on [uv](https://github.com/astral-sh/uv)'s.

## License

Copyright (c) 2026 Tatsuhiko Miyagawa.

Licensed under either of the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE), at your option. The test suites adapted from cpanm, Carton, Carmel and cpm keep those distributions' terms, the same as Perl itself: see [tests/LICENSE.md](tests/LICENSE.md).
