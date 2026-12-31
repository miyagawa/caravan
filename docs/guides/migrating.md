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

## Switch a Carmel app that deploys with Docker

If your app runs `carmel exec` in a Docker image, change these:

- **Dockerfile:** Install the Caravan release binary, with its SHA-256 checked, in place of `cpanm Carmel`. Copy `cpanfile.snapshot.sha256` and `.perl-version` with the cpanfile and the snapshot. Run `caravan install --frozen` in place of `carmel install`, and start the server with `caravan exec starman …` in place of `carmel exec starman …`. See [Deploying with Docker](https://caravan.cpanmin.us/guides/docker).
- **CI:** Set up Caravan with the setup-caravan action, in place of installing cpanm and Carmel. Run `caravan install --frozen` and `caravan exec prove -lr t`. See [Testing in GitHub Actions](https://caravan.cpanmin.us/guides/github-actions).
- **Deploy config:** If it sets `PERL_CARMEL_REPO`, such as in Kamal's `config/deploy.yml`, remove it. Caravan needs no variable for its builds.
- **Cron jobs and other commands:** Run them under `caravan exec` in place of `carmel exec`.
- **`.dockerignore`:** List `local`, `.caravan` and `.carmel`, so your machine's installs stay out of the image.
- **Contributor docs:** Change `carmel exec` to `caravan exec` in the commands that run the tests.

If the image's perl, such as `perl:5.42.3`, matches the version in `.perl-version`, Caravan uses it and downloads no perl.

## Familiar commands

| Familiar command | With Caravan |
|---|---|
| `cpanm -nL mylib Plack` | `caravan lib install -L mylib Plack` |
| `cpm install -L mylib Plack` | `caravan lib install -L mylib Plack` |
| `cpm install --feature mysql` | `caravan install --feature mysql --local` |
| `carmel install` | `caravan install` |
| `carton install` | `caravan install --local` |
| `carmel rollout` | `caravan install --frozen --local --with-test --with-develop` |
| `carton install --deployment` | `caravan install --frozen --local` |
| `carton install --cached` | `caravan install --cached --local` |
| `carton exec -- CMD` or `carmel exec -- CMD` | `caravan exec -- CMD` |
| `carton update Plack` or `carmel update Plack` | `caravan update Plack` |
| `carton bundle` or `carmel package` | `caravan package` |

The command reference has each tool's full list, with every option the alias takes: [`caravan cpanm`](https://caravan.cpanmin.us/commands/cpanm), [`caravan cpm`](https://caravan.cpanmin.us/commands/cpm), [`caravan carton`](https://caravan.cpanmin.us/commands/carton), and [`caravan carmel`](https://caravan.cpanmin.us/commands/carmel).

## What works differently

- **Features:** Carton installs every feature of the cpanfile. To do the same, pass `--all-features`.
- **`local/`:** `caravan install --local` copies the runtime modules only. To include the test and develop modules, as Carton and `carmel rollout` do, add `--with-test --with-develop`. `carmel rollout` also copied the modules your dependencies need to configure and build. Caravan leaves those out.
- **Taking over `local/`:** `caravan install --local` takes over a `local/` that Carton or `cpanm -L` filled. If `carmel rollout` filled `local/`, even a plain `caravan install` takes it over and keeps it up to date. When Caravan takes over `local/`, it replaces `local/lib/perl5`, `local/bin` and `local/man`, so move any files you added there by hand first. From then on, when the modules change, Caravan replaces `local/lib/perl5` as a whole.
- **`--cached`:** If `vendor/cache` lacks an archive, Carton falls back to CPAN. `caravan install --cached --local` takes the CPAN archives from `vendor/cache` only, and never downloads one from CPAN.
- **Updates:** Caravan writes `cpanfile.snapshot` by its own rules. That's why the aliases refuse `carton update` and `carmel update`: run `caravan update` or `caravan update MODULE` yourself.
- **`carton check`:** Caravan has no check that installs nothing. `caravan install --frozen` installs, and fails if the snapshot doesn't satisfy the cpanfile.
- **Dependencies' tests:** `caravan install` doesn't run them. To run them, use [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps).
- **`recommends` and `suggests`:** Like Carmel and cpanm's defaults, Caravan skips them, and names the modules it skipped after the install.

## Use the aliases

If scripts or habits use the old commands, `caravan cpanm`, `caravan cpm`, `caravan carton`, and `caravan carmel` take those tools' common commands and run Caravan's command for each. You can also symlink `cpanm`, `cpm`, `carton`, or `carmel` to the `caravan` binary. The output, the exit status and the settings are Caravan's. If an alias doesn't take an option, it refuses it (exit 2) and names what to use instead.

`PERL_CPANM_OPT`, `PERL_CARTON_CPANFILE` and `PERL_CARMEL_CPANFILE` work with their alias. The rest of Caravan doesn't read them.

## cpanm outside a project

- **Into a directory:** `cpanm -nL extlib Plack` is `caravan lib install -L extlib Plack`. If you pass `-l DIR`, Caravan also counts the modules in the perl's site library as installed, as cpanm does.
- **Tests:** `cpanm Plack` runs the tests; `caravan lib install` runs them only with `-t`.
- **Commands such as `ack`:** In place of `cpanm App::Ack`, run `caravan tool install App::Ack`. Each tool gets modules of its own, so tools never change each other's or a project's versions.
- **A script's modules:** In place of installing them into the system perl, run `caravan run --with Text::Table::Tiny report.pl`.
- **`sudo`:** If the perl's site library isn't writable, Caravan refuses instead of running `sudo`. Use `-l ~/perl5`, or a perl of your own (`caravan perl install`).
