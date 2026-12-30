# Migrating from Carton, Carmel, cpanm and cpm

Caravan reads and writes the same `cpanfile` and `cpanfile.snapshot` as Carton and Carmel, so most projects switch without changing a file. This guide covers moving a project over, working with teammates who keep the old tools, and the commands you already know.

## Switch a Carton or Carmel project

In an existing checkout, run:

```sh
caravan install
```

Caravan keeps the versions in `cpanfile.snapshot` that still meet the cpanfile's requirements. If the project has only a cpanfile, Caravan creates the snapshot.

Caravan also writes `cpanfile.snapshot.sha256`, with the SHA-256 checksum of each CPAN archive. Commit it. Caravan checks downloaded archives, and the builds it reuses, against it. The checksums are in a file of their own so that Carton and Carmel can still read `cpanfile.snapshot`.

Add `.caravan/` and `local/` to `.gitignore`. Then run your app or your tests with Caravan:

```sh
caravan exec -- prove -lr t
caravan run app.pl
```

The first install may rebuild distributions you have in `~/.carmel`: Caravan keeps its own builds in `~/.caravan/builds/`. If your project uses forks, local sources or custom build options, check that each installer supports those cpanfile settings.

## Keep teammates on Carton, Carmel or cpm

Teammates can keep using Carton, Carmel or cpm on the same snapshot. `cpm install` reads both files too, and installs the versions the snapshot pins.

When one of them changes the snapshot, run `caravan install` and commit the updated `cpanfile.snapshot.sha256`.

## Example: a Carmel app deployed with Kamal

[bulknews](https://github.com/miyagawa/bulknews) is a PSGI app that Kamal deploys as a Docker image. It moved from Carmel to Caravan in [one commit](https://github.com/miyagawa/bulknews/commit/03ddde60921a91b4ecdcb13c06a0bf896e0e6364):

- **Dockerfile:** It installs the Caravan release binary, with its SHA-256 checked, in place of `cpanm --dev Carmel`. It copies `cpanfile.snapshot.sha256` and `.perl-version` with the cpanfile and the snapshot, runs `caravan install --frozen` in place of `carmel install`, and starts the server with `caravan exec starman …` in place of `carmel exec starman …`. See [Deploying with Docker and Kamal](https://caravan.cpanmin.us/guides/docker).
- **CI:** The workflow sets up Caravan with the setup-caravan action, in place of installing cpanm and Carmel. It runs `caravan install --frozen` and `caravan exec prove -lbr t`. See [Testing in GitHub Actions](https://caravan.cpanmin.us/guides/github-actions).
- **Kamal:** `config/deploy.yml` no longer sets `PERL_CARMEL_REPO`. Caravan needs no variable for its builds.
- **Cron:** The crawler's cron job runs under `caravan exec` in place of `carmel exec`.
- **`.dockerignore`:** It now lists `local`, `.caravan` and `.carmel`, so the machine's installs stay out of the image.
- **Contributor docs:** The commands to run tests changed from `carmel exec` to `caravan exec`.

The image's perl, from `perl:5.42.3`, matches the `5.42.3` in `.perl-version`, so Caravan uses it and downloads no perl.

## Familiar commands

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

The command reference has each tool's full list, with every option the alias takes: [`caravan cpanm`](https://caravan.cpanmin.us/commands/cpanm), [`caravan cpm`](https://caravan.cpanmin.us/commands/cpm), [`caravan carton`](https://caravan.cpanmin.us/commands/carton), and [`caravan carmel`](https://caravan.cpanmin.us/commands/carmel).

## What works differently

- **Features:** Carton installs every feature of the cpanfile. To do the same, pass `--all-features`.
- **`local/`:** `caravan install --local` copies the runtime modules only. To include the test and develop modules, as Carton and `carmel rollout` do, add `--with-test --with-develop`. `carmel rollout` also copied the modules your dependencies need to configure and build. Caravan leaves those out.
- **Taking over `local/`:** `caravan install --local` takes over a `local/` that Carton or `cpanm -L` filled. From then on, when the modules change, Caravan replaces `local/lib/perl5` as a whole, so don't add files there by hand.
- **`--cached`:** If `vendor/cache` lacks an archive, Carton falls back to CPAN. `caravan install --cached --local` installs from `vendor/cache` only, offline.
- **Updates:** Caravan writes `cpanfile.snapshot` by its own rules. That's why the aliases refuse `carton update` and `carmel update`: run `caravan update` or `caravan update MODULE` yourself.
- **`carton check`:** Caravan has no check that installs nothing. `caravan install --frozen` installs, and fails if the snapshot doesn't satisfy the cpanfile.
- **Dependencies' tests:** `caravan install` doesn't run them. To run them, use [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps).
- **`recommends` and `suggests`:** Like Carmel and cpanm's defaults, Caravan skips them, and names the modules it skipped after the install.

## Use the aliases

If scripts or habits use the old commands, `caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` take those tools' common commands and run Caravan's command for each. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `caravan` binary. The output, the exit status and the settings are Caravan's. If an alias doesn't take an option, it refuses it (exit 2) and names what to use instead.

`PERL_CPANM_OPT`, `PERL_CARTON_CPANFILE` and `PERL_CARMEL_CPANFILE` work with their alias. The rest of Caravan doesn't read them.

## cpanm outside a project

- **Into a directory:** `cpanm -nL extlib Plack` is `caravan lib install -L extlib Plack`. With `-l DIR`, the perl's site library counts as installed too, as with cpanm.
- **Tests:** `cpanm Plack` runs the tests; `caravan lib install` runs them only with `-t`.
- **Commands such as `ack`:** In place of `cpanm App::Ack`, run `caravan tool install App::Ack`. Each tool gets modules of its own, so tools never change each other's or a project's versions.
- **A script's modules:** In place of installing them into the system perl, run `caravan run --with Text::Table::Tiny report.pl`.
- **`sudo`:** If the perl's site library isn't writable, Caravan refuses instead of running `sudo`. Use `-l ~/perl5`, or a perl of your own (`caravan perl install`).
