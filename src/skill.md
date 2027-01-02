---
name: caravan
description: Install CPAN modules, manage Perl projects (cpanfile, cpanfile.snapshot) and perl versions with Caravan, and run Perl scripts and tests with a project's modules. Use when a directory has a cpanfile, cpanfile.snapshot or caravan.toml, or when asked to add a CPAN module, run a Perl script or test suite, or install a perl or a CPAN command.
---

# Caravan

Caravan ({version}) installs CPAN modules and manages Perl projects and perl versions. One
`caravan` binary does what cpanm, Carton, Carmel, cpm and plenv do.

This text comes from the installed `caravan`, so it matches that version. `caravan help COMMAND`
prints any command's options in full.

## Is this a Caravan project?

A project is a directory with a `cpanfile`. Caravan records the exact versions in
`cpanfile.snapshot`, and each archive's checksum in `cpanfile.snapshot.sha256`. It may also have
`caravan.toml` (settings) and `.perl-version` (the perl to use). Carton and Carmel write the same
snapshot, so if a project has a `cpanfile.snapshot`, Caravan can install it too.

Caravan looks for the `cpanfile` in the current directory and its parents, up to the Git root.

## Rules

- Change requirements with `caravan add` and `caravan remove`. If you edit the `cpanfile` by
  hand, run `caravan install` after. Never edit `cpanfile.snapshot` or
  `cpanfile.snapshot.sha256` by hand.
- Run code with `caravan run` or `caravan exec --`. Don't set `PERL5LIB`, and don't point perl
  at `local/lib/perl5` yourself.
- Don't run `caravan look` or `caravan lib look`: they open an interactive shell. To find a
  module's build directory, run `caravan info --path MODULE`.
- Don't install into a perl's own library unless the user asks. Without `-l` or `-L`,
  `caravan lib install` installs into the site library of the perl it runs with (the perl on
  PATH, unless `--perl` or `CARAVAN_PERL` names another). For one script, use
  `caravan run --with`. For a command on PATH, use `caravan tool install`.
- In CI and in checks, use `caravan install --frozen`. If the snapshot doesn't meet the
  `cpanfile`, it fails and leaves the snapshot as it is.
- Progress goes to stderr, and the output you asked for goes to stdout. The commands that
  install (install, add, remove, update, prune, test-deps, run, lib install) take `-q` to print
  only errors. `caravan info`, `caravan lib info` and `caravan audit` take
  `--json`.
- If a build fails, the error names the distribution's build log. Read it before you try
  again.
- On Windows, `caravan tool install` and `caravan perl install` aren't supported yet. Use the
  perl on PATH (such as Strawberry Perl) with a project or `caravan lib install`.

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
caravan perl pin 5.44
```

Commit `cpanfile`, `cpanfile.snapshot` and `cpanfile.snapshot.sha256` together, and
`.perl-version` if there is one. `local/` and `.caravan/` stay out of Git.

## Commands

{commands}

## More

- `caravan help COMMAND`: a command's options and examples.
- `caravan help env` and `caravan help toml`: the settings (`CARAVAN_` variables and
  `caravan.toml`).
- https://caravan.cpanmin.us/commands/: the same reference on the web.
