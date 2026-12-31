# How Caravan works

Caravan works like Carmel: it builds each distribution once, keeps the build, and puts the builds a project needs on `@INC`. On top of that, it schedules the builds so that as many run at once as your CPUs allow. [docs/DESIGN.md](https://github.com/miyagawa/caravan/blob/master/docs/DESIGN.md) has the details.

## Builds

Caravan builds each release once and keeps the build in a directory of its own under `~/.caravan/builds/`:

```
~/.caravan/builds/5.42.3-darwin-2level/
  MIYAGAWA/Plack-1.0057/blib/...
  MIYAGAWA/Plack-1.0058/blib/...
  OALDERS/URI-5.40/blib/...
```

Every project on that perl uses the same builds. Caravan keeps a separate directory for each perl version and architecture, and another one, ending in `-pp`, for pure-Perl builds. If a distribution has build options or distroprefs (per-distribution build rules), Caravan keeps that build apart from the plain one. Several versions of a distribution can sit side by side.

Caravan builds a distribution in a work directory, against the builds of its dependencies: it puts their `blib` directories on `PERL5LIB`. It doesn't install anything into a library while it builds, so builds that run at the same time never write to the same place. When a build is done, Caravan moves it into `~/.caravan/builds/` in one rename.

## The steps of one distribution

For each distribution, Caravan:

1. Finds the release in the index, or takes the one `cpanfile.snapshot` pins.
2. Downloads and unpacks the archive.
3. Builds its configure requirements, which it reads from `META.json` or `META.yml`.
4. Runs `Makefile.PL` or `Build.PL`.
5. Reads the MYMETA file that step 4 wrote. From here on, Caravan goes by MYMETA's requirements, not META's.
6. Builds its build and runtime requirements. If its tests are going to run, Caravan builds its test requirements too.
7. Runs `make` or `./Build`, and the tests if they're on.
8. Moves the build into `~/.caravan/builds/`.

Caravan always runs `Makefile.PL` or `Build.PL`, unless META says `x_static_install: 1`. Then it skips steps 4, 5 and 7, goes by META's requirements, and copies the files into `blib` itself.

When you install a project, Caravan builds the test and develop requirements in your `cpanfile`, but it doesn't run your dependencies' tests, so it doesn't build their test requirements. If you want to run those tests, use [`caravan test-deps`](https://caravan.cpanmin.us/commands/test-deps): it builds the modules the tests need, against the project's versions, and runs each suite.

If a release is already in `~/.caravan/builds/`, Caravan doesn't download or build it again, and uses that build.

## What makes it fast

Caravan runs as many configure and build steps at once as it has build slots: one for each CPU, unless you pass `-j`. It downloads and unpacks alongside them. It also starts each step as early as it safely can:

- **Lookahead.** When a distribution is unpacked, Caravan reads the requirements in its META file and starts downloading and unpacking those too, and theirs. It doesn't configure or build anything on that guess.
- **Early start.** If META says `dynamic_config: 0`, `Makefile.PL` or `Build.PL` can't change the requirements. Caravan then starts on the build and runtime requirements right after unpacking, without waiting for steps 3 to 5.
- **Runtime requirements in parallel.** Once a distribution is configured, Caravan starts its build as soon as its build requirements are built, and builds the requirements it needs only at run time alongside it. Caravan saves the build only once those are done too, and if one of them fails, the distribution fails. If the build fails, Caravan builds it again once its runtime requirements are there, in case it needed one of them after all.
- **Priorities.** When more steps are ready than there are build slots, Caravan picks them in this order:
  1. modules that another distribution needs before it can configure
  2. `Makefile.PL` and `Build.PL` steps, which find the rest of the tree
  3. builds that compile C, which take longest
  4. everything else

  Within each group, Caravan picks the step with the longest chain of steps waiting on it, by estimated time. If a C build is very large, such as DBD::SQLite's, Caravan puts it in the second group.

Caravan starts early and builds runtime requirements in parallel only when tests are off and `-j` is more than 1. When tests are on, Caravan still builds distributions in parallel, but it waits for all of a distribution's requirements before it builds that distribution. If you pass `-j 1`, Caravan builds one distribution at a time, in cpanm's order, with no lookahead.

## Running from the builds

When an install finishes, Caravan writes `cpanfile.snapshot`, which pins the release of every distribution, so another machine gets the same ones. Caravan also writes `.caravan/env.json` with the builds the project uses. When you run `caravan exec` or `caravan run`, Caravan puts those builds' `blib` directories on `@INC` and takes the site and vendor libraries off it, so your program sees the project's modules and perl's core modules, and nothing else. Caravan copies nothing, and builds that only other projects use stay off `@INC`.

`caravan exec` never installs anything or goes online. `caravan run` installs first if the `cpanfile`, the snapshot or the perl changed.

## local/

If you run `caravan install --local`, Caravan copies the project's runtime modules into `local/`, so you can run the app without Caravan. It copies only once all the builds are done, and only the runtime requirements and their dependencies: modules needed only to configure, build, test or develop stay in `~/.caravan/builds/`. Caravan copies one distribution at a time. If two distributions install the same file, Caravan warns, and `local/` gets the copy that `caravan exec` would load: the one that comes first in the resolver's walk order. Caravan builds the new `lib/perl5`, `bin` and `man` next to `local/` and then swaps them in. If the install fails or is interrupted, `local/` stays as it was. Once you've used `--local`, later `caravan install` runs keep `local/` in sync.

## Seeing it

- `caravan tree` shows the project's dependency tree, and `caravan tree --invert` shows why a module is there.
- When Caravan builds, it writes `build.log`, with every step of the run in order, and a log for each distribution it builds, such as `Plack-1.0058.log`. They're in `~/.caravan/work/<run>/`, which Caravan removes after 7 days. If you want to keep them, set `CARAVAN_LOG_DIR`.
- If you set `CARAVAN_TRACE=1`, Caravan prints a timeline on stderr: each download, unpack, lookahead, configure and build, in milliseconds.
