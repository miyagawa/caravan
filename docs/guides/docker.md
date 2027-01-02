# Deploying with Docker

Build an image that has your app's modules, and deploy it with Kamal or any other tool that runs images. There are two ways to run the app in the image: with `caravan exec`, or with plain perl and a `local/` copy of the modules.

## Install Caravan in the image

Caravan is one binary. Download the Linux release for the image's architecture, check its SHA-256, and put it on `PATH`. Each release archive has a `.sha256` file next to it on the [GitHub releases page](https://github.com/miyagawa/caravan/releases):

```dockerfile
FROM perl:5.42.3
WORKDIR /app

ARG CARAVAN_VERSION=1.1.1
ARG CARAVAN_SHA256=25a2e34bf1c3bc6d976ea605fff6e0cd5b93ba414eb08ea85f08b49dab12f52e
RUN wget -q https://github.com/miyagawa/caravan/releases/download/v${CARAVAN_VERSION}/caravan-x86_64-unknown-linux-musl.tar.gz \
    -O /tmp/caravan.tar.gz \
    && echo "${CARAVAN_SHA256}  /tmp/caravan.tar.gz" | sha256sum -c - \
    && tar xzf /tmp/caravan.tar.gz -C /tmp \
    && install -m 755 /tmp/caravan-x86_64-unknown-linux-musl/caravan /usr/local/bin/caravan \
    && rm -rf /tmp/caravan.tar.gz /tmp/caravan-x86_64-unknown-linux-musl
```

This example is for amd64 images. For arm64, download `caravan-aarch64-unknown-linux-musl.tar.gz` and use its checksum. The Linux binaries are statically linked, so they run on any distribution. The image also needs `make`, and a C compiler for XS modules; the official perl images have both.

## Run the app with `caravan exec`

Install the snapshot's versions, then start the app under `caravan exec`:

```dockerfile
COPY cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 .perl-version ./
RUN caravan install --frozen

COPY . .

CMD ["caravan", "exec", "starman", "--port", "5000", "app.psgi"]
```

Here Starman serves the app, so the cpanfile has `requires 'Starman';`.

While Docker builds the image, `caravan install --frozen` downloads the snapshot's versions from CPAN and builds them into `~/.caravan/builds` in the image. It never changes the snapshot, and it fails if `cpanfile.snapshot` is missing or can't satisfy the cpanfile.

When the container starts, `caravan exec` runs the command with the project's perl and those builds. It installs nothing and doesn't go online, so the container needs no CPAN access. Run other commands in the container, such as a cron job, the same way: `cd /app && caravan exec perl -Ilib bin/crawl.pl`.

Copy the dependency files before the rest of the app, as above. Then Docker runs the install step again only when the dependency files change. If the project has a `caravan.toml`, distroprefs in `vendor/prefs`, or patches or local sources that the cpanfile names, copy them before the install too. If it has no `.perl-version`, leave that file out of the `COPY` line.

## Or run it with plain perl

To run the app without Caravan, install into `local/` instead. Do it on a machine with the same OS, architecture, and perl as the host. In a Dockerfile, that machine is the image itself:

```dockerfile
ENV CARAVAN_PERL=system
COPY cpanfile cpanfile.snapshot cpanfile.snapshot.sha256 ./
RUN caravan install --frozen --local
COPY . .
CMD ["perl", "-Ilocal/lib/perl5", "local/bin/plackup", "app.psgi"]
```

`CARAVAN_PERL=system` makes Caravan build with the image's perl, the one the `CMD` runs. If that perl doesn't meet the cpanfile's `requires 'perl'`, the build fails, rather than building the modules for another perl. `--local` copies the runtime modules into `local/`. To copy the test or develop modules too, add `--with-test` or `--with-develop`.

When the set of modules changes, Caravan replaces `local/lib/perl5` as a whole, so files you add there by hand are lost. Files next to `local/lib`, `local/bin` and `local/man` are kept. Once Caravan has filled `local/`, files you add in `local/bin` or `local/man` are kept too. If replacing it fails, Caravan puts the old copy back.

## Keep the build cache between builds

When `cpanfile` or `cpanfile.snapshot` changes, Docker runs the install step again in a fresh layer, without Caravan's build cache, so Caravan builds every module again. With `--local`, you can keep the cache between image builds: mount it with BuildKit, in place of the `RUN` line above:

```dockerfile
RUN --mount=type=cache,target=/root/.caravan/builds \
    --mount=type=cache,target=/root/.caravan/cache \
    caravan install --frozen --local
```

Then Caravan builds only the modules that changed and copies the rest into `local/` from the cache. `local/` holds copies, not links, so the image runs without the cache.

Mount only `builds` and `cache`, not all of `~/.caravan`. If Caravan downloads a perl, it goes in `~/.caravan/perls`, which must stay in the image. If the image runs as another user, use that user's home directory in `target`.

If you run the app with `caravan exec`, don't mount `~/.caravan/builds`: `caravan exec` loads the modules from there, so the builds must stay in the image.

## `.dockerignore`

Keep your machine's installs out of the image:

```
local
.caravan
```

If the project used Carmel before, add `.carmel` too.

## The image's perl

If you commit `.perl-version`, Caravan uses the image's perl when its version is exactly the pinned one, such as `perl:5.42.3` for a `5.42.3` pin. If the versions differ, such as an image with 5.42.2 for a 5.42.3 pin, tell Caravan to use the image's perl anyway:

```dockerfile
ENV CARAVAN_PERL=system
```

The perl still has to meet the cpanfile's `requires 'perl'`. Without `.perl-version` or `CARAVAN_PERL`, Caravan uses the perl on `PATH`. If that perl doesn't meet `requires 'perl'`, Caravan downloads one that does, into `~/.caravan/perls`.

On Alpine and other musl-based images, Caravan can't download a perl, because the prebuilt perls need glibc. Install perl from Alpine's packages with `RUN apk add --no-cache perl`, or use an official perl image, which is Debian-based. If the project pins a version in `.perl-version`, also set `CARAVAN_PERL=system`.

## Deploy with Kamal

Kamal builds and runs the image as it is, so it needs no Caravan settings. Point `config/deploy.yml` at the image and the app's port as usual. If another role, such as a cron role, runs a command in the same image, run it under `caravan exec` too.

If you used Carmel before, remove `PERL_CARMEL_REPO` from the `env:` section: Caravan keeps its builds in `~/.caravan` in the image, and needs no variable for that.

## Build without CPAN access

If the image build can't reach CPAN, collect the archives first, on a machine that can:

```sh
caravan install
caravan package
```

`caravan package` copies the CPAN archives, build dependencies included, and an index into `vendor/cache`. Copy `vendor/cache` into the image with the project, and supply local, URL and Git sources separately. Then install from those archives only:

```dockerfile
RUN caravan install --frozen --cached
```

## Build on Linux from a Mac

One `cpanfile.snapshot` works on macOS and Linux. If your cpanfile has requirements for one OS only (`if ($^O eq 'linux')`), run `caravan install` on Linux too and commit the pins it adds. Installs and updates on macOS keep them. When new Linux-only requirements appear, run it on Linux again. Otherwise, `--frozen` in the image fails because the snapshot doesn't have those pins.

The same goes for a module that a dependency requires only on some systems, such as Mozilla::CA, which IO::Socket::SSL requires on macOS. Once you have run `caravan install` on Linux, installs and updates on the Mac keep the Linux pins, even when a dependency moves to a new release. Caravan can't tell such a pin from one that nothing needs any more. To drop the stale ones, run `caravan prune`, then `caravan install` on Linux, and commit the snapshot.
