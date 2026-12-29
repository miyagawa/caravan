# Changelog

Changes to Caravan by release. The newest release is first. Changes not yet released are under "Unreleased".

## Unreleased

- Before Caravan first records a public CPAN archive's checksum in `cpanfile.snapshot.sha256`, it checks the archive against the author's `CHECKSUMS` file and PAUSE's signature on it, with PAUSE's keys built in. A forged archive is refused before any of its code runs. If a release was deleted from CPAN, it isn't in `CHECKSUMS`; Caravan compares it with MetaCPAN's checksum and warns. `CARAVAN_NO_SIGNATURES=1` turns the check off.
- `caravan audit` checks the checksums in `cpanfile.snapshot.sha256` against PAUSE's signed `CHECKSUMS` too. It lists the archives PAUSE no longer signs for, and exits 1 if a checksum is wrong. `--json` has them under `archives`.

## 1.0.1 - 2026-12-28

- When `.perl-version` (or `CARAVAN_PERL`) matches the version of the perl on `PATH` exactly, such as `5.42.3`, Caravan uses that perl, even when Caravan, plenv and perlbrew don't have the matching version. Before, it tried to download one, which failed when relocatable-perl had no build of that version (as with actions-setup-perl's perls in CI and Docker images' perls).
- When relocatable-perl has no build of a pinned version, the error names the nearest build and suggests `caravan perl pin` with it or `CARAVAN_PERL=system`.
- Windows: a build's manifest names its files with `/` (`Foo/Util.pm`, as in `%INC`), so lookups of a built module's files match. Before, it used `\`.
- Windows: `caravan cpanm file:///srv/x.tar.gz` passes the rooted path on as it is, not as `.//srv/x.tar.gz`.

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
