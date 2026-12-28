# Changelog

Changes to Caravan by release. The newest release is first. Changes not yet released are under "Unreleased".

## Unreleased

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
