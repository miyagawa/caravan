# bead

bead is a fast CPAN installer and Perl project manager from the author of cpanm,
Carton and Carmel. It builds several distributions at once, reuses builds across
projects and can install a different perl for each project. It reads and writes
the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel.

[Install](#install-bead) · [Walkthrough](#five-minutes-with-a-new-project) ·
[Everyday tasks](#everyday-tasks) · [Scripts](#run-a-script-with-its-own-modules) ·
[Perls](#manage-perls) · [Compatibility](#use-bead-with-cpanm-cpm-carton-or-carmel) ·
[Speed](#speed)

## Install bead

bead runs on macOS and Linux. On both systems it can download prebuilt perls
for x86_64 and arm64. To build bead from source, install
[Rust](https://www.rust-lang.org/tools/install) 1.95 or later.

```sh
git clone https://github.com/miyagawa/bead.git
cd bead
cargo build --release
mkdir -p "$HOME/.local/bin"
cp target/release/bead "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
bead --version
```

Cargo is the build tool that comes with Rust. The result is one executable.
Keep its directory on your `PATH` in future shells.

bead itself needs no CPAN modules. To build distributions you'll still need
perl, `make` and, for XS modules, a C compiler. bead can download perl for you.

## Requirements

bead is one executable, but the projects it builds and runs need a perl. The
same rules apply to every command, including `bead cpanm`, `bead cpm`,
`bead carton` and `bead carmel`:

- **Perl 5.24 or newer is supported.** CI runs the test suites on perl 5.24,
  5.42 and the newest release. The
  minimum follows the Perl toolchain's
  [Lyon amendment](https://github.com/Perl-Toolchain-Gang/toolchain-site/blob/master/lyon-amendment.md):
  bead may require a perl released at least ten years ago. The minimum is raised
  at most once a year, with notice.
- **Perl 5.12 to 5.22 is expected to work.** These versions are not tested in
  CI. Bugs on them are fixed when the fix is simple. `bead perl install` accepts
  these versions with a note. The prebuilt perls it downloads start at 5.36, so
  get older versions from plenv or perlbrew.
- **HTTP proxies and extra CAs come from the environment.** bead goes through
  the proxy `https_proxy`, `http_proxy` or `all_proxy` names (in either case),
  except to the hosts `no_proxy` lists, as curl, cpanm and cpm do. The proxy is
  an http one or a SOCKS one (`socks5://`, `socks5h://`, `socks4://`,
  `socks4a://`); `https://` proxies aren't supported. A
  proxy that refuses the connection fails the fetch at once, and the error
  names it. bead trusts the root certificates built into it and the ones the
  system trusts: a CA added to the macOS keychain, the Windows store, or a Linux
  distribution's bundle (`update-ca-certificates`). `SSL_CERT_FILE` and
  `SSL_CERT_DIR` name the system's CAs instead, as they do for OpenSSL and curl.
- **On macOS, use a perl of your own, not `/usr/bin/perl`.** Apple's perl runs
  under the hardened runtime, which refuses to load a library by a relative
  path, so some XS modules fail to build there (Term::ReadKey, and so
  Dist::Zilla): "relative path not allowed in hardened program". Its
  `/System/Library/Perl/Extras` also ships CPAN modules, which bead keeps off a
  project's `@INC`. `bead init --perl 5.44` starts a project with a prebuilt
  perl, and `bead perl pin 5.44` switches an existing one
  ([Manage perls](#manage-perls)).
- **Perl older than 5.12 is refused.** Every command stops and names the perl it
  found and the minimum version. On those perls, upgraded core modules are
  installed into perl's own library directory. bead can't keep them out of a
  project, so the snapshot wouldn't describe what runs. Keep using cpanm, Carton
  or Carmel on those perls.

## Five minutes with a new project

Already have a `cpanfile`? Run `bead install` in the checkout and skip to
[everyday tasks](#everyday-tasks).

### Start a project and add Plack

```sh
git init myapp
cd myapp
bead add Plack
```

With no `cpanfile` here or above, `bead add` starts a project: it creates the
`cpanfile` and, at the root of a Git checkout, adds `.bead/` and `local/` to
`.gitignore` (only the lines it lacks). It does this only at a Git root or in an
empty directory (one with no entries but `.git`; dotfiles count), and never in
your home directory. It prints each file it creates, and removes them again if
the add fails or you interrupt it. Inside a project, from any subdirectory, it adds to the
project's `cpanfile`. Elsewhere, or for an empty cpanfile, run `bead init`
first. The project uses the perl on your `PATH`; to pin a version for everyone,
see [Manage perls](#manage-perls). On macOS, where that's `/usr/bin/perl`,
start with `bead init --perl 5.44` instead, so the project gets a perl of its
own (see [Requirements](#requirements)). In a subdirectory of a project,
`bead init` refuses, since a cpanfile there would hide the project's from bead
commands run below it; `bead init --force` starts a separate project anyway.

`bead add Plack` writes `requires 'Plack';` in the cpanfile and installs Plack
and its dependencies. It also writes two files.

* **`cpanfile.snapshot`** records the exact distribution versions, including the
  tools needed to build them. This is the snapshot your team shares.
* **`cpanfile.snapshot.sha256`** records a checksum for each CPAN archive.
  bead checks that another download of the same release has the same contents.

While it works, bead shows one status line, redrawn in place, with the number of
distributions done and the ones in progress, such as
`Building 12/36 · Plack, HTTP-Message`. When the install finishes, the line goes
away and bead prints a summary and the snapshot's changes, on stderr.

```
Adding Plack to cpanfile
Installed 36 dists in 1.66s (built 7, reused 29)
 + Plack 1.0057
 … and 35 more
```

"Reused" counts distributions bead had already built, for this project or
another. When nothing was built and the snapshot didn't change, the summary is
just `Up to date (36 dists)`. A dist the snapshot pins only for a cpanfile
feature you didn't select isn't on `@INC`, and its line says so:
` + Cpanel-JSON-XS 4.86 (feature json, not selected)`. With `--local`, `Copied 36 dists into local/`
follows the summary. A short list of changes is printed whole; a long one lists the
cpanfile's own requirements and counts the rest. A new version shows as
` ~ URI 5.30 -> 5.40`. A dist from Git that moved to another commit shows
the short commit IDs: ` ~ Try-Tiny 0.32: 3f2a9c1 -> 8b0e7d2`, or
` ~ Try-Tiny 0.32 -> 0.33 (3f2a9c1 -> 8b0e7d2)` with a new version. Warnings and errors print as they happen. When stderr
isn't a terminal, as in CI logs, there's no status line and the rest is the same.

| option | prints |
|---|---|
| `-q` | errors only |
| (none) | the status line on a terminal, then the summary and the changes |
| `-v` | each distribution's steps, such as `Configuring Plack-1.0057 ... OK` and `Built Plack-1.0057`, and every change |
| `-vv` | the build commands' own output too (Makefile.PL, make, tests) |

The commands that install (`install`, `add`, `remove`, `update`, `test-deps`,
`run` and `lib install`) take them, before or after the command's name:
`bead -q install` is `bead install -q`.

At every level, the run's build log (`~/.bead/work/*/build.log`, linked from
`~/.bead/build.log`) has everything, including each command's output (the first
1 MiB and the last 4 MiB of a command that prints more). It starts with what
the run used: the command line, the perl, the mirrors, whether tests ran,
where modules went, and the environment variables that change those
(`BEAD_*`, `PERL_CPANM_OPT` and the other front ends' variables, `PERL_MM_OPT`,
`PERL_MB_OPT`, `PERL5LIB`). URLs there lose their user and password, and a
variable whose name or value looks like a secret is listed without its value.
When a build fails, bead prints the end of its log and the log's path. `NO_COLOR`,
`CLICOLOR=0` and `TERM=dumb` turn colour and the status line off.

The `bead cpanm`, `bead cpm`, `bead carmel` and `bead carton` front ends print
what their tool prints, with its `-q` and `-v`: cpanm's lines, or for `bead cpm`
cpm's (`DONE build Foo-1.0`, `FAIL configure Bar-2.0`, its terminal progress with
`--progress tty`, and `3 distributions installed.`).

### Run a one-liner and a web app

```sh
bead run -MPlack -e 'print "Plack $Plack::VERSION on perl $^V\n"'

cat > app.psgi <<'PERL'
my $app = sub {
    return [200, ['Content-Type' => 'text/plain'], ["Hello from perl $^V\n"]];
};
PERL

bead exec -- plackup app.psgi
```

Open the address printed by `plackup`. Press Ctrl-C to stop the server.

Use `bead run app.pl` for a Perl script and `bead exec -- COMMAND` for any
command. Both use the project's perl and modules. You don't need to set
`PERL5LIB` or activate a local::lib.

`bead run` installs the project first when it needs to: in a fresh checkout,
or after the cpanfile, `cpanfile.snapshot` or the perl changed. It prints one
line saying why before anything builds, and uses the snapshot's versions and
the features the last `bead install` chose. `bead run --frozen` fails instead
of writing or changing the snapshot. `bead exec` never installs: in a fresh
checkout it asks for `bead install` first, and after a change it warns and
uses the last install.

### Share the project

* **Commit** `cpanfile`, `cpanfile.snapshot` and `cpanfile.snapshot.sha256`.
  Include `.perl-version` if the team shares a perl version and any patched
  archives the cpanfile refers to under `patches/`.
* **Ignore** `.bead/` and `local/`. If you use [`bead package`](#deploy),
  ship `vendor/cache` with the project (commit it, or copy it at deploy time).

```sh
git add app.psgi cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 .gitignore
git commit -m 'Start the Plack app'
```

After checkout, a teammate can start the app in two commands.

```sh
bead install
bead exec -- plackup app.psgi
```

`bead run plackup app.psgi` does both. After a pull, run `bead install` again,
or let `bead run` do it. bead keeps the versions in the snapshot
as long as they meet the cpanfile's requirements. It builds only what's missing.

### Deploy

To run the app without bead, make a local::lib copy on a machine with the
same perl and platform as the host. `bead install --frozen --local` puts
exactly the versions in the snapshot into `local/`. `--frozen` never changes
the snapshot and fails if the cpanfile needs something the snapshot doesn't
have. `local/` gets the runtime requirements of the features you select, and
what they need at run time. Add `--with-test` or `--with-develop` to copy the
test or develop requirements too (`carmel rollout` copies all three). `bead install`
builds those either way, so `bead exec` still finds them. The flags aren't
remembered: a later `bead install` copies the runtime requirements again, so
pass them each time. bead replaces the modules in `local/` (`lib/perl5/`,
and the scripts and man pages the dists installed) as a whole; files you add
next to them are kept.

```sh
bead install --frozen --local
perl -Ilocal/lib/perl5 local/bin/plackup app.psgi
```

In a Dockerfile with perl and bead, install before copying the rest of the
app, so the layer is rebuilt only when the snapshot changes:

```dockerfile
COPY cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 ./
RUN bead install --frozen --local
COPY . .
CMD ["perl", "-Ilocal/lib/perl5", "local/bin/plackup", "app.psgi"]
```

List `local/` and `.bead/` in `.dockerignore` so `COPY . .` keeps the image's own.

Ship `local/` with the app. The copy always goes into `local/`, next to the
cpanfile. bead replaces the modules in it when the set of modules changes,
in a `local/` that cpanm -L or Carton installed too. It builds the new copy
next to it and swaps it in, so a failed install leaves the old one. Files
bead didn't put there, such as a `notes.txt` or `bin/mine`, are kept. It
refuses only a `local/` it didn't make and that has files no installer put in
its `lib/`, `bin/` or `man/`, such as your own `lib/App.pm`.
Later installs keep the project's `local/` in sync.
To install modules into some other directory, use `bead lib install -L DIR Foo`.

To build on a host without CPAN access, collect the archives on a machine
where you've already run `bead install`.

```sh
bead package
```

Ship `vendor/cache` with the project (commit it, or copy it at deploy time).
It contains an index and the CPAN
archive of every dist `cpanfile.snapshot` pins, including build dependencies
and those only another OS or perl needs. A `file:` mirror's archives are copied
from the mirror itself. An archive missing from bead's
download cache is downloaded again from the dist's mirror and checked against
`cpanfile.snapshot.sha256`; `bead package --cached` downloads nothing and fails
instead. Supply local, URL or Git sources separately. The host needs the right
perl and build tools.

If the host has bead, use the packaged archives with `--cached`.

```sh
bead install --frozen --cached
bead exec -- plackup app.psgi
```

Or `bead install --frozen --cached --local` for a `local/` copy from those archives.
Before it builds anything, `--cached` checks that `vendor/cache` has every CPAN
release the snapshot pins for the cpanfile's requirements that bead hasn't built
yet (with the cpanfile's build options); if some are missing (the
snapshot changed after `bead package`), it fails listing them. Run
`bead package` again.

If the host has neither bead nor CPAN access, or a distribution needs its own
`make install` step, use the same `vendor/cache` with cpanm on the host.

```sh
cpanm -L local -M file://$PWD/vendor/cache --installdeps .
```

With Carton, run `carton install --cached` instead.

#### Deploy without a compiler (pure-Perl installs)

A host with no C compiler, a `local/` you copy to another platform, or a script
you fatpack needs modules without compiled XS. Many XS distributions have a
pure-Perl fallback that `PUREPERL_ONLY=1` (Makefile.PL) or `--pureperl-only`
(Build.PL) selects. `--pure-perl` builds every distribution that way:

```sh
bead install --pure-perl --frozen --local
perl -Ilocal/lib/perl5 app.pl
```

Pure-Perl builds go into an artifact repository of their own,
`~/.bead/builds/<perl>-<arch>-pp/`, so a pure-Perl build and a compiled one of
the same release never stand in for each other. After each build, and for each
build it reuses, bead checks for a compiled extension (a file ending in the
perl's `dlext`, such as `.so` or `.bundle`, in its `blib/arch`). A distribution
that compiled XS anyway, because it has no fallback, installs as it is, and bead
names it, one line each:

```
! DBI has no pure-Perl build: it compiled XS (blib/arch/auto/DBI/DBI.bundle)
```

Those still need a compiler on the build machine, and a host with the same
perl and platform to run on.

`bead add`, `bead update`, `bead remove` and `bead run` keep the `--pure-perl`
the last `bead install` chose, and `.bead/env.json` records it. A plain
`bead install` goes back to the project's setting: commit it in bead.toml so
everyone and CI install the same way.

```toml
[install]
pure-perl = true
```

`BEAD_PURE_PERL=1` does the same from the environment, `BEAD_PURE_PERL=0` and
`--no-pure-perl` turn it off. When the setting changes, `bead run` installs the
project again, and `bead exec` says it's out of date. Switching keeps the
snapshot's releases. A distribution can ask for other prerequisites when it's
configured pure-Perl, though, and an install without `--frozen` records what the
build asked for, so the snapshot can gain or lose a dependency. The install's summary
says when it's pure-Perl: `Installed 12 dists in 1.20s (built 3, reused 9, pure-Perl)`,
or `Up to date (12 dists, pure-Perl)`.

`PUREPERL_ONLY=1` in `PERL_MM_OPT`, or `--pureperl-only` in `PERL_MB_OPT`, counts
as `--pure-perl` in the main CLI, with the same artifact repository and warning.
`BEAD_PURE_PERL` wins over it, so `BEAD_PURE_PERL=0` turns it off, and bead.toml's
`pure-perl` comes after it. In order: the command line, the last `bead install`'s
`--pure-perl` or `--no-pure-perl` (for add, update, remove and run), `BEAD_PURE_PERL`,
the shell's `PERL_MM_OPT` / `PERL_MB_OPT`, bead.toml. A script's own environment
(`bead run --script`, or a script with its own module list) follows only the shell's
`PUREPERL_ONLY=1`: it has no flag.
`bead lib install --pure-perl` and `bead tool install --pure-perl` take it too, and
`bead tool upgrade` keeps it. `bead lib install --pure-perl` over a compiled
install in the same lib replaces it. The compatibility front ends keep their
tools' behaviour and don't warn about compiled extensions: `bead cpanm --pp`
installs as cpanm does, with no artifact repository, and `bead cpm install --pp`'s
pure-Perl builds use the `-pp` artifact repository, as `bead carmel` and
`bead carton` do with `PUREPERL_ONLY=1` in `PERL_MM_OPT`.

To fatpack a script, copy the project's pure-Perl modules into App::FatPacker's
`fatlib/` and pack the script with them. When the install named no distribution
with compiled XS, the copy's arch directory holds only bead's install records,
so it's left out. A distribution it named can't be fatpacked: its modules are in
that arch directory, next to its extension, so check the warnings and what's in
`local/lib/perl5/<archname>` first.

```sh
bead install --pure-perl --local
rm -rf fatlib && cp -R local/lib/perl5 fatlib
rm -rf "fatlib/$(bead exec perl -MConfig -e 'print $Config{archname}')"
bead tool install App::FatPacker
fatpack file script.pl > script.packed.pl
```

## Which install command should I use?

| Goal | Command |
|---|---|
| Set up a checkout or pick up a cpanfile edit | `bead install` |
| Install in CI without changing the snapshot | `bead install --frozen` |
| Get a copy in `local/lib/perl5` and `local/bin` | `bead install --local` |
| Deploy the snapshot's versions into `local/` | `bead install --frozen --local` |
| Deploy to a host without a C compiler | `bead install --pure-perl --frozen --local` |
| Use the CPAN archives in `vendor/cache` | `bead install --cached` |
| Use a module outside a project (copies builds, like cpm) | `bead lib install Plack` |
| Install a module into a local::lib | `bead lib install -l ~/perl5 Plack` |
| Run each dist's `make install`, as cpanm does | `bead lib install --use-install-command Plack` |
| Install exactly as cpanm does | `bead cpanm Plack` |
| Put a CPAN command on your PATH | `bead tool install App::Ack` |

`--frozen` leaves the snapshot unchanged and fails if it's missing or can't
satisfy the cpanfile. The error says what to do: usually to install without
`--frozen`, which updates the snapshot, and to change the requirement when the
snapshot pins a release it rules out and CPAN has no release that satisfies it. `--cached` uses only `vendor/cache` for CPAN archives
and still allows snapshot updates. Combine them to install the recorded
versions without CPAN access.

### Package indexes

bead finds a module's release in package indexes: CPAN-style mirrors with a
`modules/02packages.details.txt.gz`. The default index is public CPAN. With
none configured, bead asks cpanmetadb and MetaCPAN and reads 02packages from
cpan.metacpan.org (`bead lib install` and the other commands outside a
project: www.cpan.org), downloading from cpan.metacpan.org then www.cpan.org,
as it always has; nothing below about index errors, owners or cached builds
applies until an index is configured. A
project can add its own, asked before the default, in its cpanfile (each
top-level `mirror` line, in order):

```perl
mirror 'https://pan.corp.example/';
requires 'Corp::Util';
requires 'Plack';
```

or in [bead.toml](#share-project-settings-in-beadtoml):

```toml
[[index]]
name = "corp"
url = "https://pan.corp.example/"
```

The first index whose 02packages lists a module owns it, at every version.
When the version you need isn't there, bead fails, naming that index, rather
than taking the module from a later index or CPAN, so a patched copy on the
company's index can't be replaced by CPAN's newer release, and nobody can
shadow a private module by uploading the same name to CPAN:

```
error: no release of Corp::Util on the index corp (https://pan.corp.example) satisfies >= 1.3 (it has 1.2): that index lists Corp::Util, so no later index or CPAN is asked for it
```

An index that lists nothing for a module passes it on to the next. One that
can't be read, or whose line for the module is broken, fails the run, since it
might have listed the module. Indexes keep the order you give them, public
CPAN mirrors too: with `-i https://www.cpan.org -i https://pan.corp.example/`,
CPAN owns what both list.

#### Replace public CPAN

A default index replaces public CPAN and every service bead would ask about
CPAN releases: www.cpan.org's 02packages and archives, cpanmetadb, MetaCPAN
and the authors' CHECKSUMS files. Point it at a company proxy of all of CPAN:

```toml
[[index]]
name = "cpan-proxy"
url = "https://cpan.corp.example/"
default = true
```

Under it there's no release history to search, so a range the index's own
release doesn't satisfy fails, naming the index (a snapshot's pinned version
still installs, and `dist => 'AUTHOR/Foo-1.0.tar.gz'` pins an exact archive).
Developer releases aren't looked for. The cooldown treats its releases as a
DarkPAN's: they have no known date, so they aren't held back.

Three things still go to their own services: the security advisories
(`bead audit` and the checks after an install, whose feeds send no package
names), `bead perl install`, and `git` and `url` requirements.

With an index of your own ahead of public CPAN, a module the index doesn't
list is looked up on cpanmetadb and MetaCPAN, so its name leaves the
machine. To keep private names private, make the company index the default.

#### On the command line and in CI

`-i URL` (`--index`, repeatable) adds an index ahead of the default, and
`--default-index URL` replaces public CPAN, for `bead install`, `add`, `update`,
`remove`, `list`, `audit`, `test-deps`, `package`, `diff`, `bead lib install`
and `bead tool install` (a directory whose name starts with `-` goes as `-i=DIR`):

```sh
bead lib install -i https://pan.corp.example/ Corp::Util                  # pan.corp, then CPAN
bead lib install --default-index https://cpan.corp.example/ Corp::Util    # cpan.corp only
bead add -i https://pan.corp.example/ Corp::Util
```

`bead add -i` also writes the index to bead.toml as an `[[index]]` named after
its host, ahead of bead.toml's other indexes, and takes it back with the
cpanfile if the add fails. A cpanfile's `mirror` lines come before bead.toml's
indexes, so where both list a module, the cpanfile's wins.

The environment has them too, for several commands at once:

```sh
export BEAD_DEFAULT_INDEX=https://cpan.corp.example/
bead install --frozen
bead tool install Perl::Critic
bead lib install -L extlib Devel::Cover
```

`BEAD_INDEX` is a comma-separated list. Indexes from the command line, the
environment and the project make one list, in that order; the default is the
nearest one's. So developers can resolve against public CPAN and commit the
snapshot, and CI can take the same pinned versions through a proxy with
`--default-index`. `--frozen` resolves nothing, so it fetches only archives
from the default, never its 02packages: a proxy that serves just `authors/id`
is enough.

#### Downloads

With an index configured, a release found on an index you list, or one a module is pinned to, downloads
from that index only, even when it's a public CPAN host. One found on the default, public CPAN, downloads from
www.cpan.org, then cpan.metacpan.org, then BackPAN, so a release purged from
CPAN still installs. A snapshot's release,
whose index isn't recorded, is tried on the indexes in order, the default last.
With any index besides the default, `--frozen` needs a
[`cpanfile.snapshot.sha256`](#check-archive-integrity) with every archive's
hash, and fails without one: two indexes may serve different files at the
same path, and only the hash says which one the snapshot was made with. An
archive without its hash is refused as it's downloaded, before any of its code
runs, and so is a build of it that bead made earlier. An index is told apart by
its URL: a pin to the default's URL is the default. Without `--frozen`, or with
the default index alone, the hashes are checked when the install has resolved,
as with no index configured.

The download cache keeps each index's archives apart, under their PAUSE path
(`A/AU/AUTHOR/Foo-1.0.tar.gz`). An index that changes the file at a path it
has served isn't fetched again, so give a rebuilt release a new version.

#### One module from one index

A module can be pinned to one index, which is then the only one asked for it.
In the cpanfile:

```perl
requires 'Corp::Util', mirror => 'https://pan.corp.example/';
```

or in bead.toml, where `explicit = true` keeps the index for the modules
pinned to it:

```toml
[[index]]
name = "corp"
url = "https://pan.corp.example/"
explicit = true

[sources]
"Corp::Util" = { index = "corp" }
```

The pinned index has the module's release, and `bead update` takes its newer
one, even when the pinned package has no version of its own: another package
of that release that has one, from the same index, says which is newer.

#### Checks

bead.toml's indexes are checked before anything runs, and each error names the
file and line: two entries with one name, more than one default, a `[sources]`
entry naming no `[[index]]`, and a url with a login, a query or a fragment.
bead.toml is shared, so its logins go in `~/.netrc` (below). A login on the
command line or in the environment is used and never written to a file.

`BEAD_MIRROR`, `BEAD_MIRROR_ONLY`, bead.toml's `install.mirror-only` and
`bead lib install --mirror` are gone; set, each is an error naming what
replaces it. The front ends keep their own options: `bead cpanm --mirror`,
`--mirror-only` and `-M`, `bead cpm --mirror` and `--resolver`,
`PERL_CARTON_MIRROR` for `bead carton` (that mirror, then CPAN's 02packages and
BackPAN), and Carmel's first cpanfile `mirror`. They don't read `BEAD_INDEX`,
`BEAD_DEFAULT_INDEX` or bead.toml.

### What bead contacts

| Service | Default | A default index | `--cached` |
|---|---|---|---|
| The project's indexes | yes | yes | no (`vendor/cache` or the download cache) |
| CPAN's index and archives | yes | no (the default index's) | no |
| cpanmetadb, MetaCPAN | yes | no | no |
| Advisory feeds (`bead audit`) | yes | yes | cached copy only |
| GitHub (perl downloads) | yes | yes | no |

Under a cooldown or a `requires 'perl'`, bead also asks MetaCPAN for release
dates and the perl version each release needs, for public CPAN's releases.
This holds for `install`, `add`, `update`, `list --outdated` and `diff`.
`bead install --cached` and `bead package --cached` contact nothing at all.

An index that wants a login can have it in its url
(`https://user:password@darkpan.example.com/`) on the command line or in the
environment, or in `~/.netrc` (or the file `NETRC` names), as curl reads it, so
the password stays out of the cpanfile and bead.toml:

```
machine darkpan.example.com
  login alice
  password s3cret
```

bead sends the first `machine` entry for the index's host as Basic auth, when
the url has no password of its own (with a user in the url, that user's
entry). Unlike curl, it never uses a `default` entry, which would send that
password to CPAN, cpanmetadb, MetaCPAN and GitHub too. A `.netrc` that others
can read (any group or other permission bit) isn't used, as ftp and Python's
netrc skip one, and bead says so. Over plain http the password is sent too
(a DarkPAN on a private network), and bead says so once per host. A redirect
keeps the login only to the same host over https. The password isn't written
to build.log or shown in any message.

### Check archive integrity

Commit `cpanfile.snapshot.sha256` alongside the snapshot. bead rejects a
download or a previously built distribution if its archive checksum disagrees
with the recorded value. Keeping checksums separate lets Carton and Carmel
read the snapshot as usual.

If the checksum file is missing, `bead install` writes it. A frozen install
warns and proceeds without those checks. To disable both reading and writing
checksums, set `BEAD_NO_INTEGRITY=1`.

### Select optional features

For example, put the MySQL driver in an optional section of the cpanfile.

```perl
feature 'mysql', 'MySQL support' => sub {
    requires 'DBD::mysql';
};
```

```sh
bead install --feature mysql
bead install --all-features
```

The first command makes `DBD::mysql` available to the app. Repeat `--feature`
to select several features. The second command selects them all.
The snapshot covers every feature, even those you don't select. Plain
`bead install` selects none, or what [bead.toml](#share-project-settings-in-beadtoml)
selects. `bead install --no-features` selects none either way. `bead add` and
`bead update` keep the selection you made last with `--feature`, `--all-features` or
`--no-features`; a selection that came from bead.toml follows bead.toml when it changes.

Because the snapshot covers every feature, a feature's requirement must merge with
the rest of the cpanfile. If a feature asks for `Foo >= 2` and the cpanfile asks for
`Foo == 1.00`, `bead install` fails and names both requirements and where each comes
from. Requirements that only narrow the range, such as `>= 1` with `< 3`, merge. A
conflict between phases (runtime and test, for example) fails the same way, and so
does a version that isn't one, such as `1.x`. A CPAN dist whose own requirements
conflict across its phases fails to install, and so does anything that depends on it.

### Several cpanfiles

Features cover optional modules within one snapshot. For a separate set of
versions, such as a worker with its own dependencies, keep a second cpanfile and
name it with `--cpanfile` on any project command.

```sh
bead install --cpanfile cpanfile.worker
bead exec --cpanfile cpanfile.worker -- perl worker.pl
bead add --cpanfile cpanfile.worker Minion
```

Each cpanfile has its own snapshot (`cpanfile.worker.snapshot`), so it has to be a
file, not a pipe. Each also has its own install,
so switching between them reinstalls nothing, and `bead exec` never runs with the
other file's modules. Builds are shared. `PERL_CARMEL_CPANFILE` names the file
too. A project has one `local/`: `bead install --local` for one cpanfile refuses
a `local/` made from another, until you remove it.

### Share project settings in bead.toml

Commit a `bead.toml` next to the cpanfile to give everyone working on the
project, and CI, the same defaults for the main CLI's settings:

```toml
[install]
cooldown = "3d"                    # as --cooldown 3d
cooldown-exempt = ["My::Internal"] # as --cooldown-exempt My::Internal (a module or dist)
features = ["postgres"]            # as --feature postgres
test = true                        # as --test
distroprefs = ["etc/prefs"]        # more distroprefs after vendor/prefs
disable = ["make-j"]               # turn off build shortcuts
show-logs = true                   # as --show-logs
configure-timeout = 300            # seconds a configure step may go without output
build-timeout = 3600               # the same for the build (0: no limit)
test-timeout = 1800                # and for the tests
retries = 2                        # tries again after a 5xx, a timeout or a reset
pure-perl = true                   # as --pure-perl: no compiled XS where a dist can

[[index]]                          # a package index asked before public CPAN
name = "corp"
url = "https://pan.corp.example/"
# default = true                   # replaces public CPAN instead
# explicit = true                  # only for the modules [sources] pins to it

[sources]                          # a module from one index alone
"Corp::Util" = { index = "corp" }

[perl]
download = false                   # never download a missing perl

[exec]
keep-perl5lib = true               # bead exec and bead run keep the shell's PERL5LIB

[[audit.ignore]]                   # acknowledge one security advisory
id = "CPANSA-Foo-2024-01"
reason = "patched in our Foo 1.201"
until = "2027-06-30"               # optional: reported again from this date on
```

These keys are all it takes. Any other key is an error that names the file
and line, so a typo can't switch a setting off. bead.toml can't turn off integrity
checks or the security audit, force failed tests to install, or run commands;
[`[[audit.ignore]]`](#acknowledge-an-advisory) acknowledges one advisory at a time,
and has no environment variable or command-line option. The
cpanfile keeps the requirements (and can list indexes as `mirror` lines),
`.perl-version` the perl. See [Package indexes](#package-indexes).
`distroprefs` paths are relative to the bead.toml's directory.

Each key has an environment variable, and the command-line option, where there
is one, wins over it:

| bead.toml | Environment | Command line |
|---|---|---|
| `install.cooldown` | `BEAD_COOLDOWN` | `--cooldown` |
| `install.cooldown-exempt` | `BEAD_COOLDOWN_EXEMPT` | `--cooldown-exempt` |
| `install.features` | `BEAD_FEATURES` | `--feature`, `--all-features`, `--no-features` |
| `install.test` | `BEAD_TEST` | `--test`, `--no-test` |
| `[[index]]` | `BEAD_INDEX`, `BEAD_DEFAULT_INDEX` | `-i`/`--index`, `--default-index` |
| `install.distroprefs` | `BEAD_DISTROPREFS` | |
| `install.disable` | `BEAD_DISABLE` | |
| `install.show-logs` | `BEAD_SHOW_LOGS` | `--show-logs`, `--no-show-logs` |
| `install.configure-timeout` | `BEAD_CONFIGURE_TIMEOUT` | |
| `install.build-timeout` | `BEAD_BUILD_TIMEOUT` | |
| `install.test-timeout` | `BEAD_TEST_TIMEOUT` | |
| `install.retries` | `BEAD_RETRIES` | |
| `install.pure-perl` | `BEAD_PURE_PERL` (then `PUREPERL_ONLY=1` in `PERL_MM_OPT`) | `--pure-perl`, `--no-pure-perl` |
| `perl.download` | `BEAD_NO_PERL_DOWNLOAD` (`1` is `download = false`) | |
| `exec.keep-perl5lib` | `BEAD_KEEP_PERL5LIB` | |

Command-line options win over the environment, which wins over bead.toml, as
npm's flags win over its environment and a project's `.npmrc`. Each setting is
taken on its own from the highest level that sets it, so `cooldown = "3d"` in
bead.toml with `--cooldown-exempt Foo` on the command line gives a three-day
cooldown that skips Foo, and `BEAD_COOLDOWN=7d` keeps bead.toml's
`cooldown-exempt`. A list replaces the lower levels' list rather than adding to
it, and an empty one clears it: `BEAD_FEATURES=` (empty) selects no features
whatever bead.toml says. A switch set to `0` in the environment turns bead.toml's
off, so `BEAD_SHOW_LOGS=0` overrides `show-logs = true`. Indexes are the
exception: the command line's, the environment's and bead.toml's join one
list, in that order (see [Package indexes](#package-indexes)). On `bead install`,
`--feature`, `--all-features` and `--no-features` replace bead.toml's features.
`--test` and `--no-test` override its `test` on `bead install`, `update`, `remove`
and `run` (for the install a run makes first); `bead add` takes `--no-test`, since
its `--test` writes in the test section. A CI that wants no project exemptions
sets `BEAD_COOLDOWN_EXEMPT=` (empty). `BEAD_TRACE=1` prints each setting and where
it came from.

bead reads only the bead.toml next to the project's cpanfile (or the one next to
`--cpanfile FILE`), never a parent directory's, and a bead.toml alone doesn't make
a directory a project. Only the main CLI's project commands read it: `bead cpanm`,
`bead cpm`, `bead carton` and `bead carmel` ignore it, as do script environments,
`bead lib` and `bead tool`. They also ignore `BEAD_FEATURES`, `BEAD_TEST`,
and `BEAD_PURE_PERL`; the
other variables apply to them as before. `bead init` doesn't write one.

## Everyday tasks

Run `bead help COMMAND` for options and examples. Project commands look for
the nearest cpanfile in the current directory or its parents, stopping at the
Git root. You can run a script from a subdirectory and keep the snapshot at
the project root.

### Add or remove a requirement

```sh
bead add DBI DBD::SQLite
bead add 'Plack>=1.0,<2'
bead add Try::Tiny@0.30
bead add --test Test::Fatal
bead add --develop Perl::Tidy
bead remove DBD::SQLite
```

Use `@VERSION` for an exact version and quote ranges containing `<` or `>`.
`bead add` writes a runtime requirement by default. `--test` and `--develop`
(`--dev`) choose sections such as `on 'test' => sub { ... }`. Adding a module
again replaces its requirement in that section, and bead says how:
`Changing Plack's requirement: any -> >= 1.0, < 2`.

`--phase NAME` selects a section by name. Project installs use only runtime,
test and develop. Requirements added with `--build` or `--configure` go in
the cpanfile only. A requirement inside a `feature` or an `if` block doesn't
count as the section's: `bead add` writes the section's own requirement and
never puts one inside such a block.

`bead remove` drops the module's `requires`, `recommends` and `suggests`
statements from all sections. Another dependency may keep it in the
snapshot. Both commands run `bead install` and restore the original cpanfile
if installation fails or is interrupted (Ctrl-C). `bead add` checks its
arguments before it changes anything, and looks each module up: a name no
index has fails with nothing written (`error: Plak::Requst isn't on CPAN`).
Both change only a line that holds one
plain statement such as `requires 'Foo', '1.0';` (a comment may follow). For a
module declared in a loop, with `if` after it, or over several lines, they name
the line and leave the cpanfile for you to change by hand. They also read the
cpanfile before and after the edit, and refuse if the requirements wouldn't
change exactly as asked. Paths to local dists are read from the directory you
run `bead add` in.

### See what's installed and why

```sh
bead list               # Every distribution, by main module, and its version
bead show Plack         # Version and build directory
bead tree               # All dependencies
bead tree Plack         # What does Plack need?
bead tree --invert URI  # What needs URI?
```

`bead list` includes the tools needed only to build, such as Module::Build.
`bead tree` starts with the cpanfile's requirements and shows each distribution
once, under the first one that needs it. A distribution needed only to
configure, build or test the one above it is marked `[configure]`, `[build]`
or `[test]`. `--invert` follows each chain of requirements back to the
cpanfile; there, `(*)` marks a distribution already shown.

### Update and review changes

```sh
bead list --outdated
bead update Plack
bead diff
```

`bead list --outdated` shows newer CPAN releases and explains what might
prevent an update, such as another module's version requirement. It exits
with status 1 if any distribution is out of date.

`bead list --outdated --dev` also shows each dependency's newest developer
(TRIAL) release on MetaCPAN, when it's newer than both the pinned version and
the newest stable release, with the `bead update Foo@VERSION` that takes it.
A dependency whose stable release is current shows only with `--dev`. A
developer release doesn't change the exit status, so CI doesn't fail because
a TRIAL is out. The cooldown doesn't hide one, but one within it says so.
Under a default index that replaces public CPAN, `--dev` says it can't check,
as MetaCPAN isn't asked.

`bead update Plack` installs the newest Plack the cpanfile allows and updates
the snapshot. It moves the whole distribution, even for a module with no
version of its own, and says so when it's already at the newest release. Run
`bead update` to update everything. A requirement your
perl's own copy satisfies stays with it, even when CPAN has a newer release;
name it (`bead update Time::Local`) to take the CPAN release, and give your
perl's version (`bead update Time::Local@1.30`) to go back to it, which drops the
pin. `bead update Foo@1.33` takes that exact version even when it's only a
developer (TRIAL) release, as cpanm does, and says so when it pins it; so do
`bead add Foo@1.33` (which writes `== 1.33`) and `bead install`. To change a limit in
the cpanfile, use `bead add 'Plack>=1.0050'`. Both `bead update` and
`bead list --outdated` report [security advisories](#check-for-security-advisories).

`bead diff` compares the snapshot with the last Git commit. It lists changes,
security advisories fixed or introduced and new changelog entries.
A changed dist shows as `M URI (5.30 -> 5.40)`; a dist from Git that moved to
another commit as `M Try-Tiny (0.32: 3f2a9c1 -> 8b0e7d2)`, or
`M Try-Tiny (0.32 -> 0.33, 3f2a9c1 -> 8b0e7d2)` with a new version. For a
downgrade, the changelog part lists the entries the change drops, under
`Try-Tiny 0.32 -> 0.30, dropping (Changes):`. Comparing two files needs no
project.

```sh
bead diff v1.0                       # Compare with a Git tag or commit
bead diff old.snapshot new.snapshot  # Compare two files
bead diff --no-changes               # Skip changelogs
bead diff --code                     # Compare the source of updated releases
bead diff --code=Plack,URI           # Limit the source comparison
```

### Check for security advisories

```sh
bead audit
bead audit --fix
```

`bead audit` checks the snapshot against the CPAN Security Group's advisories.
It reports affected versions, CVEs and fixes when available. bead caches the
data and downloads it again only when it has changed. Use `--offline` to read
the cache or `--json` for a JSON report. `--fix` ignores both options.

`bead update` and `bead list --outdated` also check the advisories, and
`bead diff` uses the cached data if there is any. Installs don't check them.
Set `BEAD_NO_AUDIT=1` to turn off these checks; `bead audit` still runs.
Their reports name each affected dist that a newer release fixes. Dists with
no fixed release yet share one line; `bead audit` lists them.

`--fix` installs available fixes within the cpanfile's limits. Review any
remaining issues. If the cpanfile alone blocks a fix, `bead audit --fix --force`
can **change the cpanfile** to allow it. A requirement from another distribution
or a [release cooldown](#wait-before-taking-new-releases) can still block the
update. The command exits with status 1 if any advisories remain open.

#### Acknowledge an advisory

When an advisory doesn't apply to the project (the dist is patched on your own
repository, or the project doesn't use the affected code), acknowledge it in
[bead.toml](#share-project-settings-in-beadtoml), one entry per advisory id:

```toml
[[audit.ignore]]
id = "CPANSA-Foo-2024-01"
reason = "patched in our Foo 1.201"
until = "2027-06-30"
```

`bead audit`, `bead audit --fix`, and the checks in `bead update`,
`bead list --outdated` and `bead diff` then leave that advisory out, for whichever
dist it's on; other advisories for the same dist still show. An acknowledged
advisory doesn't make `bead audit` exit 1, and `--fix` doesn't update for it.
`bead audit` says how many it left out (`1 advisory acknowledged in bead.toml: ...`),
and `--json` lists them under `acknowledged`, with their reason and `until`.

`reason` is required. `until` is optional, a date (UTC): from the start of that
day the advisory is reported again, with a note that its acknowledgement
expired. An entry whose id affects nothing in the snapshot gets a warning, so
stale entries can be removed.

### Wait before taking new releases

```sh
bead update --cooldown 3d
bead update --cooldown 3d --cooldown-exempt Plack Plack
```

A cooldown tells bead to skip recent uploads when choosing a new version.
The first command considers only releases at least three days old. In the
second, the first `Plack` exempts it from that limit and the second names the
module to update.

Use days, hours, minutes or seconds (`7d`, `12h`, `30m` or `90s`). A bare
number means days. The maximum is seven days. bead checks release dates
on MetaCPAN and caches them. When MetaCPAN has no date for a CPAN release (it
never indexed it, or it can't be reached), bead reads the upload day from the
author's `CHECKSUMS` file on www.cpan.org and counts the release as uploaded at
the end of that day (UTC). PAUSE lists every upload there the moment it's made,
so a release missing from that file isn't new (it was deleted from CPAN) and
isn't held back. A CPAN release whose date can't be checked at all (neither
MetaCPAN nor www.cpan.org answers) counts as too new: a fresh upload reaches
the mirrors before MetaCPAN lists it. bead takes the newest
older release with a known date instead, and says so, or fails naming the
cooldown when there's none. Releases from a DarkPAN, or from a default index
that replaces public CPAN, aren't dated, so bead uses them as they are; the
limit only skips one with a known date.
Only a fixed list of hosts counts as public CPAN: www.cpan.org, cpan.org,
cpan.perl.org, backpan.perl.org, cpan.cpantesters.org and the metacpan.org
hosts. A regional CPAN mirror, or any other mirror, is treated like a DarkPAN
for unknown upload dates, so an upload whose date isn't known yet passes the
cooldown there; one with a known date is still held back. The
limit leaves existing snapshot versions, exact requests such as `== 0.30`, and
modules from a `dist`, `url` or `git` source alone.

A bad `--cooldown`, `BEAD_COOLDOWN` or bead.toml `cooldown` stops the command
before it starts, but only the one in effect counts: `--cooldown 1d` runs with
a broken `BEAD_COOLDOWN`. `BEAD_COOLDOWN=` (empty) is the same as unset, so
bead.toml's cooldown still applies; `BEAD_COOLDOWN=0` or `--cooldown 0` turns it
off.

An exemption names a module or the distribution that provides it:
`--cooldown-exempt Plack` covers Plack::Request too, since it comes from the
Plack distribution, and `--cooldown-exempt Plack-Middleware-Foo` exempts every
module in that distribution. Names match exactly, with no prefixes or wildcards:
`Plack` doesn't cover the Plack-Middleware-Foo distribution. In bead.toml, give
one name per array element: `["Foo", "Bar"]`. An entry with a comma or a space,
such as `["Foo,Bar"]` or `[" Foo "]`, is an error that names the file, the key and
the entry; on the command line and in `BEAD_COOLDOWN_EXEMPT`, names are separated
by commas, and a name with a space in it is an error.

Both `--cooldown` and `--cooldown-exempt` work with `bead install`, `add`,
`remove`, `update`, `list --outdated`, `audit --fix` and `test-deps`. They also work
when `bead cpm`, `bead cpanm`, `bead carmel` or `bead carton` choose versions.
Set `BEAD_COOLDOWN` to use the same limit across commands, or set it for the
project in [bead.toml](#share-project-settings-in-beadtoml).
`BEAD_COOLDOWN_EXEMPT` lists exemptions the same way. `--cooldown-exempt` replaces
that list rather than adding to it (earlier versions of bead merged the two), and
`--cooldown-exempt ''` or `BEAD_COOLDOWN_EXEMPT=` (empty) exempts nothing.

### Test the project or its dependencies

```sh
bead exec -- prove -lr t           # Your project's tests
bead install -t                    # Tests for distributions built this time
bead test-deps                     # Dependencies' own suites, including reused builds
bead test-deps -j 2 --timeout 300 Plack URI
```

By default `bead install` skips tests; `test = true` in
[bead.toml](#share-project-settings-in-beadtoml) runs them, and `--no-test` skips them again
(on `bead add`, `update`, `remove`, `audit --fix` and `run` too). `bead test-deps` runs suites against the
project's versions. The last example runs up to two suites at once and allows
each five minutes. Check the snapshot afterwards. bead records extra modules
the suites need so later runs can use the same versions. A full `bead update`
drops those extra entries.

## Run a script with its own modules

```sh
bead run --with Try::Tiny script.pl
bead run --with Plack -e 'use Plack; print "$Plack::VERSION\n"'
```

Use `--with` to try a module without editing a cpanfile. Repeat it to include
more modules. It takes the same forms as `bead add`: `Foo`, `Foo@1.0` for
exactly that version, or a range such as `'Foo>=1.0,<2'`. For a script you share, put the requirements in POD so perl
skips them and bead can read them.

```perl
#!/usr/bin/env -S bead run --script
use strict;
use warnings;

=for cpanfile
Try::Tiny>=0.30
JSON::PP>=4.0

=cut

use Try::Tiny;
use JSON::PP;
my $json = try { JSON::PP->new->encode({ ok => 1 }) } catch { "failed: $_" };
print "$json\n";
```

Save this as `report.pl` and run `bead run report.pl`. With the first line
above you can also make it executable and run `./report.pl` where `env -S`
is available. Put bead options, `-q` and `-v` included, before the filename.
Later arguments go to the script. Relative `url => 'file:...'` paths in the
block are read from the script's directory.

A blank line ends the `=for cpanfile` paragraph. Use `=begin cpanfile` and
`=end cpanfile` for longer blocks. You can write several names on a line,
include `perl>=5.036` or use cpanfile syntax such as `requires 'DBI', '1.643';`.

With a block or `--script`, bead gives the script its own modules even inside
a project, and `--with` adds to them. Include everything it needs. bead keeps the
selected versions under `~/.bead/scripts/`, one environment per perl, and
installs again when one of its builds is gone. Run `bead run --refresh report.pl`
to check for newer versions. To share exact versions with teammates, use a
project and commit its snapshot.

Inside a project, `--with` on its own adds modules to the project's:

```sh
bead run --with Data::Printer script.pl
```

The project's modules keep the versions `cpanfile.snapshot` pins. The extra
modules, and anything they need that the project doesn't have, are added in an
environment of their own under `~/.bead/scripts/`, built with the project's perl.
Nothing is written into the cpanfile or the snapshot. If an extra needs a
version of a module that the snapshot rules out, the run stops and names both
versions. To let the project's versions change, add the module with `bead add`.
A change to the cpanfile, the snapshot, the selected features or the perl gives
another environment; `--refresh` resolves the extras again.

Without any of these options or a block, a script uses the project's modules.
Outside a project it starts with perl's core modules.

## Install modules outside a project

`bead install` installs a project. To `use` a module from a perl itself, outside
any project, install it into that perl's site library or into a local::lib:

```sh
bead lib install Perl::Tidy              # into the site library of the perl on PATH
bead lib install -l ~/perl5 Plack        # into the local::lib ~/perl5
bead lib install -L extlib Plack         # into extlib, with every non-core dependency
bead lib install --perl 5.44 Plack       # into a perl bead downloaded
bead lib list                            # what's installed there
bead lib uninstall --dry-run Plack       # what uninstalling would remove
bead lib uninstall Plack
```

Builds come from the artifact repository, as for projects, so a module a project
already built isn't built again. bead copies them into the destination with
ExtUtils::Install, as `cpm install` does, so a distribution's own `make install`
target, with any custom install steps, doesn't run. `--use-install-command` runs
each distribution's `make install` or `./Build install` instead, one at a time,
dependencies first, from its build in the artifact repository, as cpanm does
(`INSTALL_BASE` for `-l` and `-L`). A distribution that installs statically has
no install command, and is copied. Modules already in the destination satisfy
dependencies. `-l` also counts the perl's site library; `-L` counts only perl's
core modules. Either way bead only adds to the directory. Installing a module
again upgrades it to the newest release (within the [cooldown](#wait-before-taking-new-releases)),
which can change what other programs using that perl or lib load. `--reinstall`
rebuilds it. When a module fails, bead installs none of what only it needed: cpanm
installs the dependencies that built before the failure, bead keeps them in the
artifact repository, so the next run after the fix copies them without building
again. A version asked for covers the distribution's other modules too:
`bead lib install -L extlib Test::Deep@1.130 Test::Deep::NoTest` installs only
Test-Deep-1.130, since it has Test::Deep::NoTest; the newest release is used for a
module that one lacks. Scripts go into the destination's `bin`. For a perl managed by plenv,
run `plenv rehash` afterwards. For a local::lib, bead prints the `PERL5LIB` and
`PATH` lines to use it.

The perl is `--perl`, then `BEAD_PERL`, then the perl on `PATH`, never the
project's `.perl-version`. A plenv shim on `PATH` still follows plenv's rules,
which read `.perl-version` too, so the summary names the destination and the
perl's version, as in `Installed 3 dists into ~/perl5 (perl 5.40.0)`. With
nothing to install, bead prints only that the module is up to date. `-v` prints
the destination and the perl's path before building. bead ignores the shell's `PERL5LIB`, `PERL_MM_OPT`,
`PERL_MB_OPT` and `PERL_LOCAL_LIB_ROOT`: an active local::lib is used only when
you name it with `-l`.

If the site library isn't writable, as with a system perl, bead refuses and
suggests `-l ~/perl5` or a perl of your own. It never runs sudo. It also refuses
a directory made by `bead install --local` or `carmel rollout`, because the project's
next install there replaces it.

`bead lib uninstall` removes the files the distribution's `.packlist` lists,
the `.packlist` and its install record. It leaves dependencies installed,
and a file another distribution's `.packlist` also lists.

## Install commands on your PATH

To run a CPAN command such as `ack`, `perltidy` or `dzil` from anywhere, install it as a
tool. Each tool gets an environment of its own, so tools never conflict with each
other, with a project, or with the perl's site library:

```sh
bead tool install App::Ack                     # ack
bead tool install Perl::Tidy                   # perltidy
bead tool install --perl 5.44 Dist::Zilla      # dzil, on a perl bead downloaded
bead tool install App::Sqitch --with DBD::Pg   # sqitch, with a database driver
bead tool list                                 # tools, their commands and perls
bead tool upgrade --all                        # newer releases for every tool
bead tool uninstall ack                        # a module, distribution or command name
```

Name the module whose distribution has the command (`App::Ack` for `ack`). Only that
distribution's commands are installed, not its dependencies'. bead puts a small
launcher for each in `~/.local/bin`, which should be on your `PATH`.
`BEAD_TOOL_BIN_DIR` names another directory. Without it, the directory is
`$BEAD_HOME/bin` when `BEAD_HOME` is set, else `$XDG_BIN_HOME` when that is set. The launcher runs the tool
on the perl it was installed with, with only the tool's modules: not the shell's
`PERL5LIB`, nor a project's modules inside `bead exec`. The tool itself lives in
`~/.bead/tools/<Dist>/`, built from the artifact repository like a project.

The perl is `--perl`, then `BEAD_PERL`, then the perl on `PATH`, never a project's
`.perl-version`. A tool stays on that perl: `bead tool upgrade --perl 5.44 TOOL` moves it.
If the perl is removed, `bead tool list` flags the tools that used it. An upgrade builds
the new environment first, so a failed one leaves the tool as it was.

bead never replaces or removes a file in the bin directory that it didn't write for
that tool, unless you pass `--force`. A module without commands is refused: use
`bead add` in a project, `bead run --with` for a script, or `bead lib install`. To run
a command once without installing it, use `bead run --with Perl::Tidy perltidy`.

## Manage perls

```sh
bead perl list                # Installed perls, including plenv and perlbrew
bead perl list --available    # Also show available downloads
bead perl install 5.44        # Does nothing if a 5.44 is installed
bead perl pin 5.44            # Write .perl-version, downloading perl if needed
bead perl find                # Print the path to the pinned perl
bead install                  # Build the project for that perl
```

`bead perl pin` records the full version in `.perl-version` at the project
root, or in the current directory outside a project. It won't pin a perl that
the cpanfile's `requires 'perl'` rules out, and checks a version before
downloading it. Use `bead perl pin system`
for the perl on `PATH`. plenv reads the same file. If only bead has the pinned
version, running plain `perl` through plenv fails here. Use `bead run` or
`bead exec`, or install that version in plenv too (`plenv install 5.44.0`). bead
doesn't add its own perls to plenv.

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

`bead perl find` without a version checks `BEAD_PERL`, then the nearest
`.perl-version`. It fails if neither is set. You can also ask for a version
directly with `bead perl find 5.44`. `find` never downloads: for a version
that isn't installed it fails and says to run `bead perl install VERSION`.

The downloads have four-part versions, such as `5.44.0.1`: perl 5.44.0, and
the fourth number is the relocatable-perl build of it (a rebuild of the same
perl gets the next one). `bead perl install 5.44` downloads the newest build of
the newest 5.44 release when bead has no 5.44 yet (with one, there's nothing
to do; `-f` downloads again), and `bead perl install 5.44.0.0` a build by its
full version. bead installs it in `~/.bead/perls/5.44.0.1`, and a pin records
it as `5.44.0`: a perl named that (a plenv or perlbrew `5.44.0`) if there is
one, else the newest build of 5.44.0 bead has.

`bead perl list` shows the version of the perl on `PATH` (`system`), and marks
a perl bead refuses because it's older than 5.12, and a release candidate,
which bead uses only when a pin names it in full.

`bead perl install 5.44` does nothing when bead already has a 5.44 perl, and
doesn't need the network for it. When the list of downloads can't be fetched,
bead uses the last list it fetched, however old, and says so.

`bead perl uninstall VERSION` removes a perl that bead installed, and
names the [tools](#install-commands-on-your-path) that ran on it.

For a new project, `bead init --perl 5.44` creates the cpanfile and pins the
perl in one step. Plain `bead init` doesn't pin a perl. Neither overwrites an
existing `.perl-version`.

### Which perl runs my project?

1. `BEAD_PERL` overrides the project's choice for this run.
2. Otherwise bead looks for `.perl-version` starting at the project root and
   working up. `bead install` downloads a missing version. `bead exec` and
   `bead run` don't: they fail and say how to install it, rather than run
   another perl.
3. Without either setting, bead uses the perl on `PATH`. If that perl doesn't
   meet the cpanfile's `requires 'perl'` (the `--cpanfile` file's, when you name
   one), bead looks for an installed perl that
   does, then tries a matching download. If no perl can meet it, the command
   fails before installing anything, and names the perls it considered.
   Release candidates (5.36.0-RC2) and development perls (5.37.x) aren't picked
   this way. A pin picks one only by its full name.

A perl chosen by `BEAD_PERL`, `.perl-version` or `--perl` must meet the
cpanfile's `requires 'perl'` too. If it doesn't, `bead install`, `bead exec`,
`bead run` and the other project commands fail, naming the requirement and
where the perl was chosen. bead doesn't pick another perl over your choice.

`BEAD_PERL` and `.perl-version` take a version, `system`, the name of an
installed perl, or a path to a perl. bead refuses anything else, such as
`abc` or `/bin/sh`, and names the bad value. `bead perl COMMAND --help` (or
`bead help perl COMMAND`) only prints that command's help.

`bead cpm`, `bead carmel` and `bead carton` also use the pinned perl for builds
and can download it. `bead lib` and `bead cpm install -g` don't: they use
`--perl`, `BEAD_PERL` or the perl on `PATH`. `bead cpanm` normally uses the perl on `PATH`. Its
`--perl` option takes a path or an already installed version.

bead downloads [ready-to-use perls](https://github.com/skaji/relocatable-perl)
into `~/.bead/perls/` and checks GitHub's SHA-256 checksum. If there's no
published checksum, as for releases before 5.42, bead records the first
download's checksum and refuses a different one later.

### One snapshot for several perls and platforms

Declare the oldest perl you support in the cpanfile.

```perl
requires 'perl', '5.036';
```

This means perl 5.36 or later. bead compares perl versions as CPAN::Meta does,
as decimal numbers: `5.36` is 5.360, not 5.36.0. So `>= 5.36, < 5.38` matches no
5.36.x perl. Write `>= 5.036, < 5.038` or `>= v5.36.0, < v5.38.0`.

| `requires 'perl', ...` | Means |
|---|---|
| `'5.036'`, `'v5.36.0'` or `'5.36.0'` | perl 5.36.0 or later |
| `'>= 5.036, < 5.040'` | perl 5.36.x or 5.38.x |
| `'== 5.036001'` or `'== v5.36.1'` | perl 5.36.1 only |
| `'5.36'` | perl 5.360 or later, which no perl is |

When the perl that would run doesn't meet it, bead picks another, as
[Which perl runs my project?](#which-perl-runs-my-project) says. If none does,
the command fails and names the perls it considered.

Suppose you build on 5.40 and a module in core
is too old on 5.36. bead records a CPAN version in the snapshot so both perls
use it. bead checks the stable perls known to Module::CoreList from your
minimum version up. Without a minimum it uses the current perl's core.

If the newest release of a distribution requires a newer perl than your
minimum, bead uses the newest release that runs on it instead, and says which
release it skipped. It reads the requirement from the release's META before
building it, and asks MetaCPAN about older releases, so the skipped release
isn't built. The same goes for a release already built for another project:
bead takes the newest one that runs on your minimum. If the cpanfile asks for a
range that only releases needing a newer perl meet, bead stops before building
any of them, and says which perl the oldest of them needs. If it pins a
release that needs a newer perl (a `dist` or `url` pin, or `== 3.24`), bead
stops before writing the snapshot. It suggests a cpanfile requirement to keep
an older release.

### Develop on a Mac, deploy to Linux

One `cpanfile.snapshot` serves every platform. It pins source releases, not
builds: each machine builds its own copy of an XS module, and gets the same
version. Most dependencies are the same everywhere, so a snapshot written on
a Mac installs on a Linux server as it is:

```sh
# on the Mac
bead add Plack
git add cpanfile cpanfile.snapshot cpanfile.snapshot.sha256
git commit -m 'Add Plack'

# on the server, or in its Dockerfile
bead install --frozen
```

`cpanfile.snapshot.sha256` was written on the Mac, and the server checks the
archives it downloads against it.

Some dependencies vary by OS: a cpanfile condition on `$^O`, or a distribution
whose `Makefile.PL` adds a prerequisite only on some systems. A Mac resolves
only what the Mac needs, so the snapshot has no pin yet for a module only
Linux needs:

```perl
requires 'Plack';
if ($^O eq 'linux')  { requires 'Linux::Inotify2' }
if ($^O eq 'darwin') { requires 'Mac::FSEvents' }
```

`bead install --frozen` on Linux then stops and says what's missing:

```
error: Linux::Inotify2 (required by the cpanfile) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Run `bead install` without --frozen to add it, and commit the snapshot
```

Run `bead install` once on Linux, with the same cpanfile, and commit what it
adds. That can be a CI job, a VM, or a container from an image with perl and
bead, such as the one you deploy with:

```sh
# on Linux: adds Linux::Inotify2 and what it needs, and keeps the Mac's pins
bead install
git commit -am 'Pin the Linux dependencies'
```

From then on the snapshot covers both. Updates on the Mac keep the Linux
pins, and `bead install` on the Mac leaves Linux::Inotify2 out, as Linux
leaves out Mac::FSEvents:

```sh
# on the Mac
bead update
git commit -am 'Update dependencies'

# on Linux: the versions the Mac tested, Linux::Inotify2 included
bead install --frozen
```

bead keeps an entry another platform needs as long as that platform's
requirement still asks for it: it reads `$^O` conditions in the cpanfile as
Linux, macOS and Windows would. Run `bead install` on Linux again when you
add an OS-specific requirement, or when an update brings a release that needs
something new there; `bead install --frozen` tells you when. Windows works
the same way, with one run on Windows.

`bead package` collects the archives of every platform's pins, so
`vendor/cache` made on the Mac serves the server too.

## Override or patch a dependency

```sh
bead add 'Try::Tiny==0.30'
```

You can choose a version even when only another module requires it. For
example, if you use Test::Fatal, this also makes Test::Fatal use Try::Tiny
0.30. The version has to meet every requirement. If there's a conflict,
bead lists who asked for each version, and says when a module needs it only
to configure or build (`required by Foo-1.0 to build`).

To choose the source, use **one** of these alternatives. The first names a
specific CPAN release by the author's PAUSE ID (`ETHER`) and the archive name.

```sh
bead add ETHER/Try-Tiny-0.29.tar.gz
bead add ./patches/Try-Tiny-0.32-patched.tar.gz
bead add Try::Tiny=./my-fork
bead add https://github.com/me/Try-Tiny.git@fix-x
```

bead looks for the main module in a local distribution's metadata or guesses
it from the name. Use `Module::Name=SOURCE` to supply it yourself. Choose the
main module so the other packages in that distribution come from the same
build. Other projects can still use the regular CPAN release.

Here's how those choices look in a cpanfile. Pick one line for Try::Tiny.

```perl
requires 'Try::Tiny', dist => 'ETHER/Try-Tiny-0.29.tar.gz';
requires 'Try::Tiny', url => 'file:patches/Try-Tiny-0.32-patched.tar.gz';
requires 'Try::Tiny', url => 'file:my-fork';
requires 'Try::Tiny', git => 'https://github.com/me/Try-Tiny.git', ref => 'fix-x';
```

* **Patched archive.** Unpack the distribution, edit it, repack it with
  `tar czf` and commit the new archive under `patches/`. bead reads
  `file:patches/...` relative to the cpanfile (to the file it links to, when
  the cpanfile is a symlink). A `file:` URL is percent-encoded, as in URI.pm:
  `file:patches/My%20Dist-1.0.tar.gz` names `My Dist-1.0.tar.gz`, and
  `bead add` writes it that way. An HTTPS archive URL also works.
  When the file's contents change, the next `bead install` builds it again,
  even at the same version. An HTTPS archive that's already built isn't
  downloaded again, so give a changed one a new URL.
  A URL under a mirror's `authors/id/` names a CPAN release: bead uses the
  release's build whichever mirror it came from, and locks its checksum.
* **Local directory.** `url => 'file:my-fork'` builds the distribution in that
  directory, where it leaves `blib/` and a `Makefile` as `perl Makefile.PL &&
  make` does. `bead install` builds it again when a file in the directory has
  changed: a new, removed or resized file, or a newer modification time. To
  force a rebuild, `touch` any file in it, such as `Makefile.PL`. With
  `--frozen`, the directory has to build the version the snapshot pins.
* **Git fork.** Use `@ref` or `--ref REF` to choose a branch, tag or commit.
  The checkout needs to be buildable with `Makefile.PL` or `Build.PL`.
  Its submodules are checked out too, recursively, at the commits the ref
  pins; Git's own settings apply to them (a submodule at a local path needs
  `protocol.file.allow`). When stdin isn't a terminal (CI, a script), bead
  runs Git's ssh with `-o BatchMode=yes`, so a key that isn't loaded fails the
  clone at once instead of waiting on a passphrase prompt; `GIT_SSH_COMMAND`,
  `GIT_SSH` or `core.sshCommand`, when set, is used as it is. A Dist::Zilla repository with only `dist.ini` needs a release build first.
  `bead install` records the commit that the ref (or, with no ref, the
  default branch) points to in `cpanfile.snapshot`, in the dist's `pathname`
  line: `git+https://github.com/me/Try-Tiny.git?ref=fix-x#3f2a9c1...`. Carton
  can still read that snapshot. With the snapshot, every machine builds that
  commit, `--frozen` included, even after the branch moves on. A commit that's
  already built isn't fetched again. `bead update Try::Tiny` (or `bead update`
  for everything) asks the repository again, takes the branch's new commit,
  and records it; the summary and `bead diff` show the commits it moved
  between, even when the version stayed the same. Changing `ref` or the URL in the cpanfile takes the new
  ref's commit on the next `bead install`; `--frozen` refuses until then. A
  snapshot from an older bead has no commit: `--frozen` warns and builds what
  the ref points to now, and the next `bead install` records it. `bead carton`
  works the same way. Direct Git targets in `bead cpanm` and `bead cpm` have
  no snapshot, so they check out the ref as it is on each install.
* **Checksums.** A `dist` entry has a CPAN archive and checksum. For a URL
  without a CPAN `authors/id/` path, the snapshot has an empty `pathname` and
  `cpanfile.snapshot.sha256` has no checksum. A Git dist has no checksum
  either: its commit ID identifies it. Keep the source information in the
  cpanfile.

### Build options for one distribution

If a library is in an unusual location, put the flags on the module's
`requires` line. Adjust the paths for your machine.

```perl
requires 'DBD::mysql', '5.0',
    configure_args => 'LIBS="-L/opt/homebrew/lib -lzstd"',
    env => { MYSQL_CONFIG => '/opt/homebrew/opt/mysql@8.4/bin/mysql_config' };
```

`configure_args` adds arguments to `Makefile.PL` or `Build.PL`. `env` sets
environment variables for each build step. bead keeps this build separate
and reuses it only for the same options. The options live in the cpanfile,
so commit it along with the snapshot.

### CPAN.pm distroprefs

bead follows the build recipes CPAN.pm reads from its prefs directory, its
[distroprefs](https://metacpan.org/pod/CPAN#Configuration-for-individual-distributions).
Here's a recipe that patches one release:

```yaml
---
match:
  module: "Data::Match"
  distribution: "^KSTEPHENS/Data-Match-0.06.tar.gz"
patches:
  - Data-Match-0.06-BDFOY-01.patch
```

bead reads every `.yml` file in the project's `vendor/prefs`, in sorted order, so
commit them with the project and everyone gets the same builds. To also use your own
recipes, such as CPAN.pm's `~/.cpan/prefs`, set `BEAD_DISTROPREFS` to a directory or
a colon-separated list; the project's recipes come first. Only the project's own
commands (`bead install`, `update`, `bead carmel`, `bead carton` and the like) read
`vendor/prefs`: `bead lib`, `bead cpanm`, `bead cpm`, scripts and tools read only
`BEAD_DISTROPREFS`, even when run inside the project. The first document whose
`match` fits a release applies. bead looks for a patch at an absolute path, or by
its name in the recipe file's directory, the prefs directory, and the `patches`
directory next to it (`vendor/patches`, `~/.cpan/patches`). A patch that doesn't
apply fails the build: `patch` never stops to ask. bead reads YAML only:
it skips CPAN.pm's `.dd` and `.st` files with a warning. A `.yml` file that
isn't valid YAML stops `bead install`, `add`, `remove` and `update` with an
error naming the file. CPAN.pm skips such a file with a warning, and so do
`bead lib`, `bead cpanm`, `bead cpm` and `bead carton`.

* **`match`**: `distribution` (a regex for `AUTHOR/Dist-1.0.tar.gz`), `module`,
  `perl`, `perlconfig`, `env`, and their `not_` forms. `module` matches the
  distribution's main module, such as `Data::Match` for Data-Match.
* **Supported**: `pl`, `make`, `test` and `install` with `args` and `env`;
  `disabled`; `patches`, including `.gz` patches; `depends`; and
  `test: {commandline: "echo skip"}` to skip the tests. bead prints `comment` and
  `reminder`.
* **Ignored with a warning**: `expect`, `eexpect`, other `commandline` values,
  `cpanconfig`, `goto` and `features`.

bead prints `Applying distroprefs FILE.yml[N] to Dist-1.0` when a recipe changes a
build. A build made with a recipe is stored separately, like one with cpanfile
options, so bead never mixes it up with the plain build. If the cpanfile sets
`configure_args` or `env` for the same distribution, the cpanfile wins.

Recipes aren't recorded in `cpanfile.snapshot`. Those in `vendor/prefs` travel with
the project; those you add through `BEAD_DISTROPREFS` stay on your machine, so your
teammates and CI don't get them. To turn recipes off for one run, use
`BEAD_DISABLE=distroprefs`.

## Use bead with cpanm, cpm, Carton or Carmel

### Install modules without a project

```sh
bead cpanm -nL mylib Plack
bead cpm install -L mylib Plack
bead cpm install -g Plack
```

[`bead lib install`](#install-modules-outside-a-project) is the main CLI's command
for this. These take cpanm's and cpm's options instead. The first two install
into `mylib/`. `bead cpanm` runs the distribution's install step and `-n` skips
tests. `bead cpm` reuses builds across projects and skips tests by default. Use
`-g` for the perl's site library, or, as cpm does, for an active local::lib's
install base (`INSTALL_BASE=` in `PERL_MM_OPT`, `--install_base` in
`PERL_MB_OPT`). An unwritable site library is an error before anything builds,
with no `~/perl5` fallback (that's cpanm's). `bead cpm install -g` uses the perl on `PATH` (or
`--perl`, `BEAD_PERL`), not a project's pinned one.

### Keep existing commands

```sh
bead carton install
bead carton exec -- prove -lr t
bead carmel install
bead carmel exec -- prove -lr t
```

You can also symlink `cpanm`, `cpm`, `carton` or `carmel` to the bead executable.
Running it under that name selects the corresponding commands and options.

* A bare word is a module name even when a file of that name is in the
  current directory, in every command (cpanm and cpm take the file). Name a
  local archive as a path (`./foo`) or by its archive name (`Foo-1.0.tar.gz`).
* `bead cpanm` reads its targets from stdin when none are given and stdin isn't
  a terminal, as cpanm does: `cpan-outdated -p | bead cpanm`.
* `bead cpanm` writes its build log (`~/.cpanm/build.log`, or under
  `PERL_CPANM_HOME`) the way cpanm-reporter reads cpanm's: each distribution's
  lines together, in one block, even when they build in parallel, and
  `latest-build/Foo-1.0/` has its `MYMETA.json`. The log's first line names bead,
  not cpanm (`bead (bead) 0.1.0 on perl 5.040000 built for ...`), and
  cpanm-reporter 0.22 stops there, so it can't send reports for a `bead cpanm`
  run until it learns that line.
* `bead cpanm -U` also removes the module's install record (`.meta/<dist>`),
  so `bead lib list` stops listing it, and removes files through sudo with `-S`.
  When a file can't be removed, it fails and keeps the `.packlist`, so you can
  run it again.
* `bead cpm` supports `cpm install` and common options. `--target-perl`
  checks core modules and perl requirements for the given version. It
  doesn't switch interpreters. Custom plugins and `--sudo` aren't supported.
* `bead cpm install` reads `cpm.yml` as cpm does: `--cpmfile FILE`, or
  `./cpm.yml` ahead of `./cpanfile` when no modules are given.
* `bead cpm install -` reads the modules from stdin, as cpm does. `--reinstall`
  installs the targets again from the builds bead has, as cpm does from its
  prebuilt ones; `bead lib install --reinstall` builds them again.
  `--experimental-config FILE` is read, but its `distribution_custom` settings are
  ignored with a warning: use [distroprefs](#cpanpm-distroprefs) instead.
* `bead cpm install --cpanfile <(curl -sL URL)` and `bead cpanm --installdeps
  --cpanfile <(...) .` read a cpanfile from a pipe, as cpm and cpanm do. Its local
  `file:` urls are relative to the working directory. A project command can't
  take one, since the snapshot goes next to the cpanfile.
* `bead carton install` and `bead install --local` copy builds into `local/`.
  They write cpanm's install records (`.meta/<dist>/install.json`), which
  Carton builds its snapshot from, so `carton install` can take over that
  `local/`. They skip `.packlist` files (the lists of installed files used by
  uninstallers) and custom `make install` steps. For example, XML::SAX writes its parser list,
  `ParserDetails.ini`, during installation. Use `bead cpanm` to run that step.
* An option a command doesn't know is an error (exit 1 for `bead cpanm`, 255
  for `bead carton`). cpanm and Carton warn and carry on; cpanm's maintainers
  agreed that failing is better (cpanm #361, #604).
* `bead carton install` and `bead carmel install` write
  `cpanfile.snapshot.sha256` beside the snapshot, as `bead install` does.
  Commit it along with the snapshot.
* `bead carton install` doesn't fill `local/cache`, which Carton's
  `carton bundle` copies archives from. Real `carton bundle` over that
  `local/` writes a `vendor/cache` with no archives (and exits 0). Use
  `bead carton bundle` or `bead package`, which download what they need.
* `bead cpm` also copies builds and writes `.packlist` files. When two modules
  need each other only at run time, cpm refuses to install them because of
  the circular dependency. `bead cpm` installs both.

### Move between bead, Carton and Carmel

Run `bead install` in your existing checkout. Keep the cpanfile and snapshot.
Commit the new `cpanfile.snapshot.sha256` and ignore `.bead/` and `local/`.
The first install may rebuild distributions already in `~/.carmel`.
bead keeps its own builds in `~/.bead/builds/`.

Use `--local` to get Carton's `local/` directory; it replaces the one Carton
made. You can leave
it off if you run the project with `bead exec` or `bead run`.

| Familiar command | With bead |
|---|---|
| `cpanm -nL mylib Plack` | `bead cpanm -nL mylib Plack` |
| `cpm install -L mylib Plack` | `bead cpm install -L mylib Plack` |
| `cpm install --feature mysql` | `bead install --feature mysql --local` |
| `carmel install` | `bead install` |
| `carton install` or `carmel rollout` | `bead install --local` |
| `carton install --deployment` | `bead install --frozen --local` |
| `carton install --cached` | `bead install --cached --local` |
| `carton exec -- CMD` or `carmel exec -- CMD` | `bead exec -- CMD` |
| `carton update Plack` or `carmel update Plack` | `bead update Plack` |
| `carton bundle` or `carmel package` | `bead package` |

To switch back, run `carton install` or `carmel install` with the same project
files. Teammates can do this independently. If another tool updates the
snapshot, run `bead install` and commit any checksum changes.

A few differences matter when sharing a project.

* Use `--all-features` to include every cpanfile feature as Carton does.
* `bead install --local` copies only the runtime requirements. Carton's
  `local/` and `carmel rollout` also have the test and develop ones: add
  `--with-test --with-develop` to get the same.
* `bead install --local` leaves out Carmel's `local/.carmel` marker.
  Use `bead carmel rollout` if Carmel needs to recognize that copy.
* If the app uses `Carmel::Setup`, see [how to use Bead::Setup](#can-i-use-plain-perl)
  with the same perl.
* For projects that use forks, local paths or custom build flags, check that
  every installer honors those cpanfile options. The shared snapshot format
  alone can't describe them.
* Coming from cpm with only a cpanfile? `bead install` creates the snapshot
  and checksum file. `bead cpm install` keeps cpm's workflow.
* `bead carmel` and `bead carton` skip a release that needs a newer perl than
  the one running them and use the newest release that does run, printing
  which release they skipped. Carmel and Carton pick the newest release and
  fail when it can't build. When no release in the cpanfile's range runs on
  that perl, the install fails before building anything.

## How bead works

### Where are my modules?

```sh
bead show Plack
```

One built distribution is an **artifact**. The **artifact repository** is the
directory where projects share these builds, `~/.bead/builds/` by default.
It sits inside bead's home directory, `~/.bead`. Different perl versions and
architectures get separate directories. Projects that use the same build
can run it directly without making their own copies.

bead downloads and builds several distributions at once. A build can start
while modules needed only at run time are still installing. bead normally
runs `perl Makefile.PL` and `make`, or `perl Build.PL` and `./Build`.
It can use `make -j` and retry with plain `make` if that fails. When a
distribution declares `x_static_install: 1` in `META.json` or `META.yml`, it gives
installers permission to copy files directly and skip the build scripts.

### What goes on `@INC`?

`bead install` records the library and script directories in the project's
`.bead/`. For project commands, `bead exec` and `bead run` put exactly the
snapshot versions you need at run time on `@INC`. These include your selected
features and the cpanfile's test and development requirements. Tools needed
only to build dependencies stay off `@INC`. So do unrelated builds from
other projects.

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
The shell's `PERL5LIB`, such as a `~/perl5` local::lib, is left out for the
same reason; set `BEAD_KEEP_PERL5LIB=1` to keep it after the project's
modules. Programs the command starts, such as `prove` running tests, see the
project's modules too. If you made
a `local/` copy with bead, the commands use that copy.

Two distributions sometimes ship the same file: an `Alt::` distribution such
as Alt-Crypt-RSA-BigInt replaces `Crypt/RSA.pm`, which Crypt-RSA also
installs. bead installs both, as cpanm and Carton do, and warns once per
file, naming both and the copy that's used:

```
! Crypt/RSA.pm is installed by both Alt-Crypt-RSA-BigInt-0.06 and Crypt-RSA-1.99; using Alt-Crypt-RSA-BigInt-0.06's
```

The copy used is the first distribution's in the order bead walks the
cpanfile's requirements, so `bead exec` and `local/` load the same one.
`bead lib install` and `bead cpm` go by the order of the targets.
`bead cpanm` installs each distribution as it's built, as cpanm does, so the
last one installed wins.

`bead exec` and `bead run` replace themselves with the command. A process
supervisor sees the command's own PID, signals and exit status.

### Can I use plain perl?

```sh
perl -I.bead -MBead::Setup app.pl
```

Use the same perl you installed the project with. `bead install` generates
`.bead/Bead/Setup.pm` on this machine (for another cpanfile, such as
`cpanfile.worker`, use `-I.bead/projects/cpanfile.worker`). It sets up `@INC` without running bead.
You can also put `use Bead::Setup;` in the script and run `perl -I.bead app.pl`.
Use `bead exec` if you also need the distributions' scripts on `PATH`.

## Speed

Installing Dist::Zilla and its dependencies from scratch took **4.2 seconds**
with `bead install`: 15 times faster than `cpanm -L` and about 3 times faster
than cpm. These measurements used an Apple M5 Max (18 CPUs), perl 5.44.0 for
every tool, and tests off. Each time is the median of three runs.

| Seconds | bead install | cpanm -L | cpm | carmel |
|---|---:|---:|---:|---:|
| Nothing downloaded or built | 4.2 | 65.3 | 14.0 | 64.9 |
| Fresh checkout, already built | < 0.1 | | 2.9 | 1.6 |

cpanm doesn't reuse builds, so a fresh checkout builds everything again (62.4
seconds). Times are rounded to 0.1 seconds.

## Troubleshooting and environment

### A distribution builds with cpanm but fails with bead

```sh
bead install --show-logs
BEAD_DISABLE=all bead install -j 1 -v
```

The first command prints the end of the failed build's log. The second
disables build shortcuts, runs one build at a time and prints the output.

To narrow down the cause, set `BEAD_DISABLE` to one name or a comma-separated
list. For example, `BEAD_DISABLE=static,make-j` disables direct file copies
and parallel make. Here are the other shortcuts you can turn off.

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
| `distroprefs` | Apply your [CPAN.pm distroprefs](#cpanpm-distroprefs). cpanm doesn't read them. |
| `plenv-shim` | Have `bead run` and `bead exec` run the perl a plenv shim on `PATH` would pick, without the shim. |

### Environment variables

| Variable | Effect |
|---|---|
| `BEAD_HOME` | bead's home directory for builds, perls, script environments and caches. Defaults to `~/.bead`. A relative path is taken against the directory bead starts in; empty is unset. |
| `BEAD_CACHE_DIR` | Downloads and indexes. Defaults to `$BEAD_HOME/cache`. Relative and empty as for `BEAD_HOME`. |
| `BEAD_INDEX` | Package indexes to ask before the default, comma-separated URLs or directories, after `-i` and before the project's. Empty is the same as unset. The main CLI only. See [Package indexes](#package-indexes). bead.toml: `[[index]]`. |
| `BEAD_DEFAULT_INDEX` | The index that replaces public CPAN, a URL or a directory, unless `--default-index` names one. With it, no package or release name goes to www.cpan.org, cpanmetadb or MetaCPAN. The main CLI only. bead.toml: `[[index]]` with `default = true`. |
| `BEAD_PERL` | Choose a perl by version or path. |
| `BEAD_NO_PERL_DOWNLOAD` | Set to `1` to never download a perl automatically: a missing perl, or a `requires 'perl'` no installed perl meets, is an error instead, and bead doesn't contact GitHub for the list of perls. `bead perl install` still works. `0` overrides bead.toml. bead.toml: `perl.download = false`. |
| `https_proxy` / `http_proxy` / `all_proxy` | The proxy for https:// urls, for http:// ones, and for both when the first two are unset, as `http://[user:password@]host:port` or `host:port`, or a SOCKS proxy: `socks5://[user:password@]host:port` (`socks5h://` and `socks://` are the same; the proxy looks the host name up), `socks4://` (bead looks the host up) or `socks4a://`. The SOCKS port defaults to 1080. Upper case (`HTTPS_PROXY`) works too; lower case takes precedence. Git uses its own settings, which read the same variables. |
| `no_proxy` | Comma-separated hosts reached without the proxy: a name also covers its subdomains (`example.com`, `.example.com`), an IP or CIDR block (`10.0.0.0/8`) the addresses in it, `host:port` that port only, and `*` every host. |
| `NETRC` | The `.netrc` file to read index and mirror logins from, in place of `~/.netrc`. See [What bead contacts](#what-bead-contacts). |
| `SSL_CERT_FILE` | A PEM file of CA certificates (a company's, a TLS-inspecting proxy's) to trust besides bead's built-in roots. With it (or `SSL_CERT_DIR`) set, bead doesn't read the system's certificate store. A file bead can't read is reported and ignored. |
| `SSL_CERT_DIR` | Directories of PEM files of CA certificates, colon-separated (an OpenSSL `-CApath` directory works), trusted as `SSL_CERT_FILE`'s are. |
| `BEAD_GITHUB_TOKEN` | A GitHub token for GitHub's API, which bead queries for the list of prebuilt perls. Useful when CI hits GitHub's rate limit for unauthenticated requests (in GitHub Actions: `BEAD_GITHUB_TOKEN: ${{ github.token }}`). bead sends it only to api.github.com, and never sends `GITHUB_TOKEN` or `GH_TOKEN` from the environment. Environment only. |
| `BEAD_COOLDOWN` | Set the minimum age for new releases, up to `7d`. `0` turns bead.toml's cooldown off; set but empty is the same as unset. bead.toml: `install.cooldown`. |
| `BEAD_COOLDOWN_EXEMPT` | Exempt comma-separated module or distribution names from the cooldown. It replaces bead.toml's `cooldown-exempt`, and `--cooldown-exempt` replaces it. Set it empty to exempt nothing. bead.toml: `install.cooldown-exempt`. |
| `BEAD_FEATURES` | The project's features, comma-separated, as bead.toml's `install.features` (which it replaces; set but empty selects none). `--feature`, `--all-features` and `--no-features` override it. Main CLI project commands only. |
| `BEAD_TEST` | Set to `1` to run the tests of what bead builds, `0` not to, as bead.toml's `install.test`. `--test` and `--no-test` override it. Main CLI project commands only. |
| `BEAD_PURE_PERL` | Set to `1` to build pure-Perl only (no compiled XS), `0` not to, as bead.toml's `install.pure-perl`. `--pure-perl` and `--no-pure-perl` override it, and it overrides `PUREPERL_ONLY=1` in `PERL_MM_OPT` (or `--pureperl-only` in `PERL_MB_OPT`), which turns pure-Perl on when it's unset. Main CLI project commands only. See [Deploy without a compiler](#deploy-without-a-compiler-pure-perl-installs). |
| `BEAD_NO_INTEGRITY` | Set to `1` to skip archive checksum checks and updates. Environment only: bead.toml can't turn the checks off. |
| `BEAD_NO_AUDIT` | Set to `1` to skip the security advisory checks in `bead update`, `bead list --outdated` and `bead diff`. `bead audit` still runs. Environment only, as for `BEAD_NO_INTEGRITY`. |
| `BEAD_DISTROPREFS` | Also read [distroprefs](#cpanpm-distroprefs) from this directory, or a colon-separated list (such as `~/.cpan/prefs`), after the project's `vendor/prefs`. It replaces bead.toml's `install.distroprefs`. |
| `BEAD_DISABLE` | Turn off build shortcuts listed above. Use comma-separated names or `all`; set but empty clears bead.toml's `install.disable`. |
| `BEAD_SHOW_LOGS` | Set to `1` to show the end of a failed build's log or `0` to hide it, as `--show-logs` and `--no-show-logs` do. By default bead shows it when stderr isn't a terminal, and for the main CLI on a terminal. `bead cpanm` shows it only when this is `1`, and otherwise prints where build.log is, as cpanm does. bead.toml: `install.show-logs`. |
| `BEAD_CONFIGURE_TIMEOUT` / `BEAD_BUILD_TIMEOUT` / `BEAD_TEST_TIMEOUT` | How many seconds a configure, build or test step may go without printing anything before bead stops it; `0` means no limit. The defaults are 300, 3600 and 1800; the cpanm, cpm, Carton and Carmel front ends use cpanm's 60 for configure. A step that keeps printing runs for up to three times as long, and at least an hour, so a hang that keeps printing still ends. They apply to every command, the cpanm, cpm, Carton and Carmel front ends included; there, `--configure-timeout`, `--build-timeout` and `--test-timeout` override them. bead.toml: `install.configure-timeout` and the others. |
| `BEAD_RETRIES` | How many more times bead tries a download or index fetch that failed in a way that can pass: a 5xx or 429 answer, a timeout, a dropped or refused connection, a body cut short. It waits 1s, 3s, 9s, 27s and then 30s between tries. The default is `2`; `0` never tries again, so a dead mirror fails at once and the next mirror is tried. A 404 or other 4xx is never tried again, nor is a proxy that refuses the connection. It applies to every command, the front ends included. bead.toml: `install.retries`. |
| `PERL_CARMEL_CPANFILE` | The cpanfile project commands use, as `--cpanfile` names it. A relative path is from the current directory. |
| `PERL_CARTON_CPANFILE` | `bead carton` only: the cpanfile, as its `--cpanfile` names it. |
| `PERL_CARTON_PATH` | `bead carton` only: where `install` puts the modules, as its `--path` names it. Defaults to `local/` next to the cpanfile. |
| `PERL_CARTON_MIRROR` | `bead carton` only: the mirror to install from, a URL or a directory. CPAN's 02packages and BackPAN are the fallback; cpanmetadb and MetaCPAN aren't asked. |
| `BEAD_KEEP_PERL5LIB` | Set to `1` for `bead exec` and `bead run` to keep the shell's `PERL5LIB` after the project's modules. By default they leave it out; `0` overrides bead.toml. bead.toml: `exec.keep-perl5lib`. |
| `BEAD_TOOL_BIN_DIR` | Where `bead tool install` puts launchers. Defaults to `$BEAD_HOME/bin` when `BEAD_HOME` is set, else `$XDG_BIN_HOME`, else `~/.local/bin`. |
| `BEAD_TRACE` | Set to `1` to print a timeline of each build on stderr: when it was downloaded, unpacked, ready to configure and build, waiting for a free build slot (with the estimated time of the chain waiting on it), and done; also each time the thread budget (`BEAD_MAX_THREADS`) was full, and the most threads used. It also prints each [bead.toml setting](#share-project-settings-in-beadtoml) in effect and where it came from (the command line, the environment, bead.toml's line, or the default). |
| `BEAD_EVENTS` | Set to `json` to print bead's progress as one JSON object per line instead of the usual output, or `json:FILE` to also append it to FILE. For scripts and tests. |

## Working on bead

See [Install bead](#install-bead) for build instructions and
[the design notes](docs/DESIGN.md) for implementation details.

```sh
cargo test                      # Unit tests
tests/bin/prove carmel -- -r t  # Compatibility tests for Carmel
tests/bin/prove bead -- -r t    # bead's own integration tests
```

The other compatibility suites are `cpanm`, `carton` and `cpm`; `tests/bin/prove` with no
suite runs all five. See [tests/README.md](tests/README.md). Benchmarks are in `bench/`.

## License

Licensed under either of the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option. The test suites
adapted from cpanm, Carton, Carmel and cpm keep those distributions' terms, the
same as Perl itself: see [tests/LICENSE.md](tests/LICENSE.md).
