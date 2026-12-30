# Changelog

Changes to Caravan by release. The newest release is first.

## Unreleased

Changes not yet released are in [changes/](changes/), one file per change. They move here when Caravan is released.

## 1.0.3 - 2026-12-29

- Added `caravan help env` and `caravan help toml`. They show the environment variables and the `caravan.toml` keys, as `man caravan-env` and `man caravan-toml` do.
- Added the list of build shortcuts that `CARAVAN_DISABLE` and `install.disable` take, each with what it does, to `caravan help env`, `caravan help toml`, the man pages and the website's command reference.
- Improved install speed when a distribution takes a long time to compile, such as DBD-SQLite. Caravan now estimates a C build's time from the size of its C sources. If they come to 3 MB or more, the build no longer waits for configure steps. On a Mac with efficiency cores, Caravan also runs its other steps at a lower priority while that build runs, so that the build keeps the faster cores. On an Apple M4, MojoMojo installs about 14% faster (#8).
  - To turn both off, set `CARAVAN_DISABLE=long-first`. To turn off only the lower priority on Macs, set `CARAVAN_DISABLE=efficiency-cores`.
- Improved build speed for distributions with a `Makefile.PL`. Caravan now tells ExtUtils::MakeMaker which perl is running it, so MakeMaker doesn't start that perl again to check it. On an Apple M5 Max, configure steps take about 15% less time, and Dist::Zilla installs about 5% faster. On machines where starting a process is slow, such as Macs with endpoint security software, the gain is larger (#7).
  - To turn it off, set `CARAVAN_DISABLE=mm-perl`.
- Fixed a bug where `caravan install --frozen` showed a wrong error when a module in `cpanfile.snapshot` failed to install. It could say that a newer release failed to build, though Caravan never tried it, or that the cooldown blocked the release in the snapshot. The error now names the release in the snapshot and says why it failed (#10, #11).
- Added a warning when `CARAVAN_DISABLE` or `install.disable` names a build shortcut that Caravan doesn't know, such as a typo. Caravan ignores the name and goes on with the others.

## 1.0.2 - 2026-12-29

- Fixed a bug where installing a distribution that uses Module::Install's `auto_install` ran CPAN.pm during the build. CPAN.pm could then install the distribution's dependencies a second time, into the perl's own library instead of the `-L` directory, and the install got much slower (#1).
- Fixed a bug where `caravan install --frozen` could refuse a snapshot that installs fine with an empty cache. It happened when the cache had a build made with a newer configure dependency than the snapshot pins, such as ExtUtils::MakeMaker::CPANfile. It now gives the same result whatever builds are in the cache (#2, #6).
  - `cpanfile.snapshot` now records the version of a configure dependency that the distribution asks for, not the version that was installed when it was built.
- Added a line to `caravan install` that names the modules it skips because the cpanfile only `recommends` or `suggests` them, and says how to install them. With `-q`, Caravan doesn't print it.
- Improved the error for `caravan cpanm --installdeps . --with-recommends` (and `--with-suggests`): it now gives the same advice.

## 1.0.1 - 2026-12-28

- Fixed a bug where Caravan tried to download a perl even when the perl on `PATH` matched `.perl-version` (or `CARAVAN_PERL`) exactly, such as `5.42.3`. The download failed when relocatable-perl had no build of that version, as with actions-setup-perl's perls in CI and Docker images' perls. Caravan now uses the perl on `PATH`.
- Improved the error when relocatable-perl has no build of a pinned version: it now names the nearest build and suggests `caravan perl pin` with it or `CARAVAN_PERL=system`.
- Fixed a bug on Windows where lookups of a built module's files didn't match, because the build's manifest named files with `\`. It now uses `/` (`Foo/Util.pm`, as in `%INC`).
- Fixed a bug on Windows where `caravan cpanm file:///srv/x.tar.gz` passed the path on as `.//srv/x.tar.gz`. It now passes the rooted path as it is.

## 1.0.0 - 2026-12-28

The first release. Caravan is a CPAN installer and Perl project manager written in Rust, in one binary that needs no CPAN modules to run. It replaces cpanm, cpm, Carton and Carmel.

- **Projects:** `caravan init`, `add`, `remove`, `install`, `update`, `list`, `tree`, `diff`, `info`, `look`, `package`, `exec` and `run`. They work with `cpanfile` and `cpanfile.snapshot` in the formats Carton and Carmel use, plus SHA-256 checksums for every archive in `cpanfile.snapshot.sha256`. `caravan install --frozen --local` deploys the snapshot's versions into `local/`.
- **Speed:** Caravan builds distributions in parallel and builds each release once per perl. Every project on that perl reuses the build. Installing Dist::Zilla from scratch is about 16 times faster than `cpanm -L` and about 5 times faster than `cpm`.
- **Scripts:** `caravan run` runs a script that lists its own modules in POD.
- **Tools:** `caravan tool install` installs CPAN commands such as `ack` and `perltidy`, each in an environment of its own, with a launcher in `~/.local/bin`.
- **Perls:** `caravan perl install`, `pin`, `list`, `find` and `uninstall` download and manage prebuilt relocatable perls and `.perl-version` pins.
- **Modules outside a project:** `caravan lib install`, `list`, `info`, `look` and `uninstall` work on a perl's site library or a `local::lib` directory.
- **Security:** `caravan audit` checks the snapshot against the CPAN Security Group's advisories. A release cooldown holds back releases newer than a set age.
- **Dependencies' tests:** projects don't run dependencies' tests at install. `caravan test-deps` runs them on demand.
- **Aliases:** `caravan cpanm`, `caravan cpm`, `caravan carton` and `caravan carmel` run those tools' common commands as Caravan's. Symlink a tool's name to `caravan` to keep existing scripts working.
- **Settings:** `caravan.toml` holds a project's shared settings, and `CARAVAN_*` environment variables set them for one run. Private indexes, mirrors, `.netrc` logins, proxies, custom CA certificates and Git, URL and local sources are supported.
- `caravan version` prints the version, the same as `caravan --version`.
- **Platforms:** prebuilt binaries for macOS (Apple silicon and Intel) and Linux (x86_64 and aarch64, statically linked). Install them with `install.sh`, Homebrew or `cargo install caravan-perl`.
