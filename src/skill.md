---
name: caravan
description: Manage Perl projects (cpanfile, cpanfile.snapshot, caravan.toml) and install CPAN modules, CPAN commands and perls with Caravan, and run Perl scripts and Perl tests with a project's modules. Replaces cpanm, Carton, Carmel and cpm.
---

# Caravan

Caravan ({version}) installs CPAN modules and manages Perl projects and perl versions. One
`caravan` binary handles the common jobs of cpanm, Carton, Carmel, cpm and plenv.

This text comes from the installed `caravan`, so it matches that version. `caravan COMMAND --help`
prints a command's options in full.

## Is this a Caravan project?

A project is a directory with a `cpanfile`. Caravan records the exact versions in
`cpanfile.snapshot`, and the checksums of the CPAN archives in `cpanfile.snapshot.sha256`. It may
also have `caravan.toml` (settings) and `.perl-version` (the perl to use). Carton and Carmel write
the same snapshot, so if a project has a `cpanfile.snapshot`, Caravan can install it too.

Caravan looks for the `cpanfile` in the current directory and its parents, up to the Git root.
If `--cpanfile FILE` or `CARAVAN_CPANFILE` names one, Caravan uses that instead: check before you
change requirements.

## Rules

- Change requirements with `caravan add` and `caravan remove`. If you edit the `cpanfile` by
  hand, run `caravan install` after. Never edit `cpanfile.snapshot` or
  `cpanfile.snapshot.sha256` by hand.
- Run code with `caravan exec --` or `caravan run`. Don't set `PERL5LIB`, and don't point perl
  at `local/lib/perl5` yourself. `caravan exec` never installs anything or changes a file. In a
  project, `caravan run` first installs the project if it has changed, which can update
  `cpanfile.snapshot`.
- Don't run `caravan look` or `caravan lib look`: they open an interactive shell. In a project,
  `caravan info --path MODULE` prints the build directory of a module. Don't change files there:
  other projects share those builds.
- Don't install into a perl's own library unless the user asks. Without `-l` or `-L`,
  `caravan lib install` installs into the site library of the perl it runs with (the perl on
  PATH, unless `--perl` or `CARAVAN_PERL` names another). Outside a project, use
  `caravan run --with` for one script. For a command on PATH, use `caravan tool install`.
- If the project commits `cpanfile.snapshot`, use `caravan install --frozen` in CI and in
  checks. It fails if the snapshot doesn't meet the `cpanfile`, and never changes the snapshot.
  Some CPAN module repositories don't commit a snapshot: then use `caravan install`.
- Progress goes to stderr. The commands that install (install, add, remove, update, prune,
  test-deps, run, lib install) take `-q` to leave out the progress. `caravan info`,
  `caravan lib info` and `caravan audit` take `--json`. `caravan list --outdated` and
  `caravan audit` exit with status 1 when they find something.
- On a terminal, `caravan help COMMAND` opens the man page if it's installed. Run
  `caravan COMMAND --help` instead.
- If a build fails, the error names the distribution's build log. Read it before you try
  again.
- On Windows, support isn't finished. Caravan can't download a perl or install a tool there:
  use the perl on PATH (such as Strawberry Perl) with a project or `caravan lib install`.

## Common tasks

Set up a project after a checkout, then run its tests:

```sh
caravan install
caravan exec -- prove -lr t
```

Add a module, or one with a version range, and record it in the snapshot:

```sh
caravan add Plack
caravan add 'Moo>=2.005'
caravan add --test Test2::V0
```

Update modules within the ranges the `cpanfile` allows:

```sh
caravan update Plack
caravan update
```

See what the project has, and why:

```sh
caravan list
caravan list --outdated
caravan tree --invert URI
caravan info --json Plack
```

Check the snapshot for known security issues:

```sh
caravan audit
```

Run a script or a one-liner that needs a module, without a project:

```sh
caravan run --with Text::Table::Tiny report.pl
caravan run --with JSON::MaybeXS -MJSON::MaybeXS -e 'print encode_json([1, 2])'
```

Start a project with a pinned perl:

```sh
caravan init --perl 5.44
caravan add Plack
```

List and install perls:

```sh
caravan perl list
caravan perl install 5.44
```

Pin the project to a perl (this changes `.perl-version`):

```sh
caravan perl pin 5.44
```

If the project commits its snapshot, commit `cpanfile`, `cpanfile.snapshot` and
`cpanfile.snapshot.sha256` together, and `.perl-version` and `caravan.toml` if they're there.
`local/` and `.caravan/` stay out of Git.

## Commands

{commands}

## More

- `caravan COMMAND --help`: a command's options and examples.
- `caravan help env | cat` and `caravan help toml | cat`: the settings (`CARAVAN_` variables
  and `caravan.toml`), as text.
- https://caravan.cpanmin.us/commands/: the same reference on the web.
