# Testing in GitHub Actions

Install your project's exact versions in CI and run its tests, with Caravan's builds cached between runs.

## A workflow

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

`caravan install --frozen` installs exactly the snapshot's versions and leaves the snapshot as it is. It fails if the snapshot is missing or can't satisfy the cpanfile. If `cpanfile.snapshot.sha256` is missing, it warns and installs without checking the archives.

`caravan install` doesn't run your dependencies' tests. To run them too, add `caravan test-deps --frozen`, with `lock-test-deps = true` in `caravan.toml` so that the snapshot pins what those tests need. See [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps).

## Choose the perl

- **`perl-version: system`:** Caravan uses the perl on `PATH`, here the one actions-setup-perl installed, whatever `.perl-version` says.
- **A version, such as `perl-version: "5.42"`:** The action downloads that perl with `caravan perl install`, and you can drop actions-setup-perl.
- **Left out:** Caravan picks the perl itself: `CARAVAN_PERL`, then `.perl-version`, then the perl on `PATH`. If you commit `.perl-version`, Caravan uses the perl on `PATH` when its version is exactly the pinned one. See [`caravan perl`](https://caravan.cpanmin.us/commands/perl).

## In a perl container

If the job runs in a perl image, Caravan uses the image's perl. With a `.perl-version` of `5.42.3`, the `perl:5.42.3` image matches it exactly:

```yaml
jobs:
  perl:
    runs-on: ubuntu-latest
    container:
      image: perl:5.42.3
    steps:
      - uses: actions/checkout@v5
      - uses: miyagawa/setup-caravan@v1
      - run: caravan install --frozen
      - run: caravan exec prove -lr t
```

If the versions differ, such as an image with 5.42.2 for a 5.42.3 pin, set `CARAVAN_PERL: system` in the job's `env:` to use the image's perl anyway. The perl still has to meet the cpanfile's `requires 'perl'`.

## Pin the Caravan release

By default, the action installs the latest release and checks its SHA-256 against the release's `SHA256SUMS`. To pin a release and its checksum, as you pin your modules, give `version` and `checksum`: the SHA-256 of the runner's release archive, from its `.sha256` file on the [releases page](https://github.com/miyagawa/caravan/releases).

```yaml
      - uses: miyagawa/setup-caravan@v1
        with:
          version: 1.0.1
          checksum: 65696887529a778b8fbb39afc0acc432989a4ebabdffa7865149c75c06d80e9e
```

## The cache

The action caches `~/.caravan/builds` and `~/.caravan/cache`, keyed on `cpanfile.snapshot`, the perl and the OS. When the snapshot changes and you run `caravan install`, Caravan reuses the builds that still match. To turn the cache off, set `cache: false`.

If you don't commit `cpanfile.snapshot`, as in a CPAN module's repository, set `cache-dependency-path: cpanfile`: the cache key comes from `cpanfile.snapshot` by default.

## Build logs

Caravan writes each run's build logs to `~/.caravan/work/`. If a build fails, the error names that distribution's log. To keep the logs as artifacts, set `CARAVAN_LOG_DIR` and upload that directory. A relative path is from the directory Caravan starts in:

```yaml
      - run: caravan install --frozen
        env:
          CARAVAN_LOG_DIR: caravan-logs
      - uses: actions/upload-artifact@v4
        if: failure()
        with:
          name: caravan-logs
          path: caravan-logs
```

## Windows

Windows isn't supported yet: Caravan doesn't publish a Windows release.

See the [action's README](https://github.com/miyagawa/setup-caravan#readme) for every input and output.
