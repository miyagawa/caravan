# Plan: `caravan info` and `caravan lib info`

Status: decided (PER-248). Written against master at 2cc1b35; section 8 records the answers to the questions the proposal left open.

## Decision

- **`caravan info MODULE`** describes a module as the project has it: the dist that provides it, the pin and where the pin came from, the release's metadata from the build's MYMETA, its requirements with the versions the snapshot pins for them, what in the project requires it, where it's built and copied, and whether it's core. It reads only local files, and that includes a `latest` line taken from the index copy Caravan already has. `--outdated` is the one flag that goes to the network.
- **`caravan lib info TARGET`** describes the release that `caravan lib install TARGET` would pick, with the same flags (`--perl`, `-l`/`-L`, `-i`, `--default-index`, `--dev`, `--cooldown`), and says what's installed in that perl or local::lib. A target is a module with an optional version: `Foo`, `Foo@1.0`, `'Foo>=1.0,<2'`. It takes no sources. It never downloads an archive: the abstract, license, repository and requirements come from a build of the release in `~/.caravan/builds/` when there is one. `--offline` keeps it to the cached index.
- **`caravan show` goes into `caravan info`.** `caravan show` is removed: running it exits 2 with an error that names `caravan info`. `caravan info --path MODULE` prints only the build directory, which is the part of `show` that scripts use. `carton show`, `carmel show` and `carmel info` run `caravan info`.
- Both take `--json` and `--all`. By default the requirements listed are the runtime ones, each with the version in use.

## 1. Research

Run on this machine (2026-12-28) where the tool was installed: npm 11.20.0, yarn 1.22.4, pip and uv 0.11.30 (in a scratch venv), cargo 1.101.0, gem and Bundler 4.0.16, brew, go, cpanm, cpan, Carton, Carmel. pnpm and Composer aren't installed here; for those I used their documentation.

### What each one shows

**npm view / npm info** ([docs](https://docs.npmjs.com/cli/commands/npm-view)). Registry only. It never looks at `node_modules`.

```
express@5.3.0 | MIT | deps: 28 | versions: 290
Fast, unopinionated, minimalist web framework
https://expressjs.com/

keywords: express, framework, sinatra, web, http, rest, restful, router, app, api

dist
.tarball: https://registry.npmjs.org/express/-/express-5.3.0.tgz
.shasum: ab72dace89c50c8417bd3f865dad0b4fd1ca1c73
.integrity: sha512-qCqy1xSo...
.unpackedSize: 76.6 kB

dependencies:
qs: ^6.16.0, depd: ^2.0.0, etag: ^1.8.1, ... (...and 4 more.)

maintainers:
- wesleytodd <wes@wesleytodd.com>
...
dist-tags:
latest: 5.3.0
latest-4: 4.22.3

published 2 months ago by GitHub Actions <npm-oidc-no-reply@github.com>
```

The first line packs name@version, license, the number of dependencies and the number of versions. `npm view express@4 version` gives one line per matching version, and a field argument (`dist.tarball`) prints just that field. `--json` prints the whole packument. An unknown name is E404. For what's installed and why, npm has separate commands: `npm ls` and `npm explain`.

**pnpm view** ([docs](https://pnpm.io/cli/view)), with the aliases `info`, `show` and `v`. It's npm's model: registry only, `name@spec`, field selection, `--json` and `--registry`.

**yarn info** (yarn 1, [docs](https://classic.yarnpkg.com/en/docs/cli/info); Yarn 2+ has `yarn npm info`). It prints the raw registry object (`name`, `dist-tags`, the full `versions` array, ...) as a JS literal, which is long and hard to read. Yarn 2+ adds `--json` and `-f FIELD`.

**pip show** ([docs](https://pip.pypa.io/en/stable/cli/pip_show/)). Installed packages only:

```
Name: requests
Version: 2.34.2
Summary: Python HTTP for Humans.
Home-page:
Author:
Author-email: Kenneth Reitz <me@kennethreitz.org>
License: Apache-2.0
Location: .../.venv/lib/python3.13/site-packages
Requires: certifi, charset_normalizer, idna, urllib3
Required-by:
```

`-v` adds classifiers, entry points and project URLs, and `-f` adds the file list. There's no JSON. A package that isn't installed prints `WARNING: Package(s) not found` and exits 1. For registry versions there's a separate command, `pip index versions`, which is marked experimental.

**uv pip show** ([docs](https://docs.astral.sh/uv/reference/cli/#uv-pip-show)). It gives a shorter version of pip's output: Name, Version, Location, Requires and Required-by (`--files` adds the files). It's local only, with no JSON, and a package that isn't installed prints a warning and exits 1. **uv tree** ([docs](https://docs.astral.sh/uv/reference/cli/#uv-tree)) has the project view: `--invert --package idna` gives the reverse chain, and `--outdated` marks newer releases. Beyond that, uv has no per-package info command for a project.

**cargo info** (new in [Cargo 1.82](https://blog.rust-lang.org/2024/10/17/Rust-1.82.0.html), [docs](https://doc.rust-lang.org/cargo/commands/cargo-info.html)). This is the closest model for Caravan:

```
serde #serde #serialization #no_std
A generic serialization/deserialization framework
version: 1.0.100 (latest 1.0.230)
license: MIT OR Apache-2.0
rust-version: unknown
documentation: https://docs.serde.rs/serde/
homepage: https://serde.rs
repository: https://github.com/serde-rs/serde
crates.io: https://crates.io/crates/serde/1.0.100
features:
 +default      = [std]
  std          = []
  derive       = [serde_derive]
...
```

Inside a workspace it picks the version in `Cargo.lock`. Run in this repo, `cargo info ureq` showed 2.12.1, the locked version, and ended with `note: to see how you depend on ureq, run cargo tree --invert ureq@2.12.1`. `-v` adds the dependency list, where `+` marks the dependencies that are enabled. `name@version` picks a release, and outside a lock, a version that fits the MSRV is preferred. `--registry` and `--index` pick the registry, and `--offline` works from the local index copy. It downloads the `.crate` to read Cargo.toml, so the manifest in the archive is the authority. There's no JSON. Reverse dependencies are left to `cargo tree -i`.

**gem info / gem specification** ([docs](https://guides.rubygems.org/command-reference/#gem-info)). `gem info rake` is local and lists every installed version with its install directory:

```
rake (13.4.2, 13.3.1, 13.3.0, ...)
    Authors: Hiroshi SHIBATA, Eric Hodel, Jim Weirich
    Homepage: https://github.com/ruby/rake
    License: MIT
    Installed at (13.4.2): ~/.rbenv/versions/3.3.9/lib/ruby/gems/3.3.0
                 (13.3.1): ...
    Rake is a Make-like program implemented in Ruby
```

`-r` asks the remote instead, and `-a` lists all versions. A gem that isn't installed prints nothing and exits 0, which is a bad way to handle it. `gem specification NAME [--yaml|--ruby]` dumps the full gemspec (dependencies, files, required_ruby_version, metadata); there's no JSON. Reverse dependencies come from `gem dependency -R`.

**bundle info** ([docs](https://bundler.io/man/bundle-info.1.html); source `bundler/cli/info.rb`). This is the project view:

```
  * rake (13.4.2)
	Summary: Rake is a Make-like program implemented in Ruby
	Homepage: https://github.com/ruby/rake
	Documentation: https://ruby.github.io/rake
	Source Code: https://github.com/ruby/rake
	Changelog: https://github.com/ruby/rake/releases
	Bug Tracker: https://github.com/ruby/rake/issues
	Path: .../gems/rake-13.4.2
```

It also prints `Default Gem: yes` for a gem that ships with Ruby, and `Reverse Dependencies:` with `X (1.0) depends on rake (>= 12)` lines for the gems in the bundle that require it. For a git source the version carries the revision. When the lock names a gem that isn't installed, it says "The gem rake is missing. Gemspec information is still available though:" and prints what the lock knows. `--path` prints only the path, and `--version` only the version. An unknown gem prints `Could not find gem 'nope'.` and exits 7. There's no JSON.

**brew info** ([docs](https://docs.brew.sh/Manpage#info-abv-options-formulacask-)). It covers the local install and the registry in one view:

```
==> uv: 0.11.30 → stable 0.14.0 (bottled), HEAD (Formula)
Extremely fast Python package installer and resolver, written in Rust
https://docs.astral.sh/uv/
Installed (on request)
From: https://github.com/Homebrew/homebrew-core/blob/HEAD/Formula/u/uv.rb
License: Apache-2.0 OR MIT
==> Installed Versions
uv 0.11.30 → 0.14.0 (17 files, 54.2MB) [Linked]
==> Dependencies
Required (1): oniguruma
==> Analytics
install: 335,885 (30 days), ...
```

It shows "Not installed" when the formula isn't installed. The header shows `installed → available`. Dependencies carry ✔/✘ marks for whether each is installed. `--json=v2` gives a large, stable schema (`versions`, `installed`, `dependencies`, `build_dependencies`, `outdated`, `pinned`, `caveats`, ...). The analytics come from the network. Reverse dependencies come from `brew uses`.

**composer show / info** ([docs](https://getcomposer.org/doc/03-cli.md#show-info)). It shows the installed package by default: name, description, keywords, `versions : * 1.27.1` (`*` marks the installed one), type, license, homepage, source, dist, path, names (what it provides), support, autoload, requires and requires (dev). `--all` or `--available` read the repositories, which covers a package that isn't installed. A second argument picks a version. `--latest` and `--outdated` compare with the registry, `--tree` shows the dependency tree, `--path` prints the path only, `--locked` reads composer.lock, and `--format=json` gives JSON. Reverse dependencies come from `composer depends` (`why`).

**go list -m -json** ([docs](https://go.dev/ref/mod#go-list-m)). Run in a scratch module:

```
{
	"Path": "golang.org/x/text",
	"Version": "v0.20.0",
	"Time": "2024-11-07T21:27:58Z",
	"Indirect": true,
	"Dir": "~/go/pkg/mod/golang.org/x/text@v0.20.0",
	"GoMod": ".../text/@v/v0.20.0.mod",
	"GoVersion": "1.18",
	"Sum": "h1:gK/Kv2ot...",
	"GoModSum": "h1:D4Isuqi..."
}
```

`-u` adds `"Update": {"Version": "v0.45.0", "Time": ...}`, and `-versions` lists the versions. `mod@latest` or `mod@v1.2` works outside the build list, as a query. `Replace` shows a local or forked replacement. The output is JSON first; the text form is one line per module. Reverse dependencies come from `go mod why -m` and `go mod graph`.

**cpanm --info** ([docs](https://metacpan.org/pod/cpanm)). It prints only the resolved dist path, such as `MIYAGAWA/Plack-1.0057.tar.gz`. It takes `Plack@1.0050` and `Plack~">= 1.0"`. There are no fields and no JSON.

**cpan -D** ([docs](https://metacpan.org/pod/cpan)). Its description comes from `03modlist`, which today is usually `(no description)`:

```
Plack
-------------------------------------------------------------------------
	(no description)
	M/MI/MIYAGAWA/Plack-1.0057.tar.gz
	(no installation file)
	Installed: not installed
	CPAN:      1.0057  Not up to date
	Tatsuhiko Miyagawa (MIYAGAWA)
	miyagawa@bulknews.net
```

It puts the installed and CPAN versions side by side, which is good. The descriptions are dead data, and "Not up to date" for a module that isn't installed is confusing.

**Carton show** ([docs](https://metacpan.org/pod/Carton)). It prints the snapshot's dist name for the module, such as `Plack-1.0057`, and errors when the snapshot doesn't have it.

**Carmel show / info** ([docs](https://metacpan.org/pod/Carmel); `Carmel::App`). Both print `Plack (1.0057) in ~/.carmel/.../builds/Plack-1.0057`, since `info` is an alias of `show`. `carmel find Module [REQ]` lists every build in the repository that matches. Caravan's `show` prints the same line.

**cpan-outdated** ([docs](https://metacpan.org/pod/cpan-outdated)). It isn't an info command. It compares what's on `@INC` with 02packages and prints the dist paths of newer releases; `--verbose` prints `module installed latest dist`. It's useful only as precedent for "installed version vs index version" outside a project.

### Comparison

| Tool | Local / registry | Versions shown | Deps | Reverse deps | License, URLs | Install location | JSON | Not installed | Several versions |
|---|---|---|---|---|---|---|---|---|---|
| npm/pnpm view | registry | latest, dist-tags, count | yes (ranges) | no (`npm explain`) | license, homepage | no | `--json` | n/a (registry) | `pkg@range` lists the matches |
| yarn info | registry | all, dist-tags | yes | no | yes | no | `--json` (v2+) | n/a | full list |
| pip show | local | installed | names | Required-by | `-v` | Location | no | warning, exit 1 | no |
| uv pip show / uv tree | local / lock | installed; `tree --outdated` | names; tree | Required-by; `tree -i` | no | Location | no | warning, exit 1 | no |
| cargo info | registry, lock-aware | locked or picked, `(latest X)` | `-v` | no (note → `tree -i`) | license, homepage, repo, docs | no | no | error | `name@ver` |
| gem info | local; `-r` remote | every installed one | no (`gem spec`) | no (`dependency -R`) | license, homepage | per version | no | silent, exit 0 | lists all |
| bundle info | lock + install | locked (+ git rev) | no | yes | many URLs | Path (`--path`) | no | "missing", falls back to lock data | no |
| brew info | both | installed → available | yes, ✔/✘ | no (`brew uses`) | license, homepage, source | installed kegs | `--json=v2` | "Not installed", still shows | installed kegs |
| composer show | local; `--all` registry | `*` installed among versions | yes, by kind | no (`depends`) | license, homepage, support | path | `--format=json` | needs `--all` | second argument |
| go list -m | build list; query | version, `-u` update, `-versions` | no (`mod graph`) | no (`mod why`) | no | Dir | JSON first | queries work | `-versions` |
| cpanm --info | index | resolved path | no | no | no | no | no | n/a | `@ver`, `~range` |
| cpan -D | both | installed vs CPAN | no | no | no (author only) | installed file | no | "not installed" | no |
| carton/carmel show | snapshot / builds | pinned | no | no | no | carmel: build dir | no | error | `carmel find` |

### What works, what doesn't

- **The project tools tie the package to the lock.** cargo info picks the locked version and notes the latest, bundle info shows the gems that require this one, and uv shows Required-by. That's what a project user asks: which version do I have, why is it here, and is there a newer one?
- **cargo info's layout is the best fit.** A name line, the abstract, then short `key: value` lines, and a closing note that points to the command for the next question. brew's `installed → available` in one line is clear too.
- **Registry-only tools ignore the local state** (npm view), and local-only tools can't answer for a package that isn't installed (pip show). Caravan needs both: `caravan info` for the project, `caravan lib info` for anything on an index, which also says what that perl has.
- **Reverse dependencies are usually a separate command.** bundle info and pip's Required-by show the direct ones inline. Caravan already has `caravan tree --invert` for chains, so `info` can show only the direct requirers and point to tree.
- **Long lists drown the output** (yarn's versions array, gem info's installed paths, and npm's dependency lists, which are cut off at "...and 4 more"). A Perl dist can have 70 packages (Plack) and 40 requirements, so the default output should summarize them and leave the full lists to a flag.
- **Silent failure is bad** (gem info's exit 0 with no output). A clear message and exit 1 is right (pip, uv, bundle).
- **JSON matters for scripts**: npm, brew, composer and go have it, and cargo, pip, uv and bundle don't, which people have asked for. Caravan has `audit --json` already, with snake_case keys.
- **Narrow outputs** (`bundle info --path`, `composer show --path`, `npm view pkg field`) are what scripts actually use. That's the job `caravan show` and `carmel show` do today, as one line with the path in it.

## 2. `caravan info MODULE` (in a project)

### What it reads

All of it is local: `cpanfile`, `cpanfile.snapshot`, `cpanfile.snapshot.sha256`, the project's resolved graph (as `tree` and `show` use it), and the build's `MYMETA.json` and `blib/meta/install.json` in `~/.caravan/builds/`. When the dist isn't built yet (a fresh checkout), it shows what the snapshot records (pathname, provides, and the requirements, which the snapshot keeps as one list for configure, build and runtime). It never fetches. The `latest` line comes from the copy of the owning index's 02packages in Caravan's cache, read without asking the server; with no copy there, the line is left out. `--outdated` is the only network access.

### Fields, in order

1. **Header**: `MODULE VERSION`, the module's own version from the dist's provides (`no version` when the package has none), and, when the module isn't the dist's main module, `in DIST-VERSION`. Then the abstract.
2. **pinned**: where the pin came from, as the snapshot and cpanfile say:
   - index: the pathname, plus the index URL when it isn't public CPAN (an `[[index]]`/`mirror` pin or the index that owns the module);
   - `dist:`: the PAUSE path, marked as set in the cpanfile;
   - URL: the URL;
   - local dir or archive: the path relative to the project;
   - git: the URL, the ref and the 12-character commit.
   Next to it, the cpanfile's own requirement on the module when there is one (`cpanfile: >= 1.0048`).
   Then `latest: X`, when the cached index copy lists a newer release of the dist (`--outdated` replaces it with a fresh answer).
3. **Core status**, when it applies:
   - a module pinned from CPAN that the running perl's core also has, when the install substitutes core: `core: perl 5.44.0 has 1.54 (used instead of the pin)`;
   - a module the snapshot leaves to core, with no pin: header `Digest::SHA 6.04`, and `core: perl 5.42.3, not pinned` in place of `pinned:`.
4. **license, author, homepage, repository, bugtracker**, from MYMETA (META before a build). Each line is left out when it's empty. `perl:` gives the dist's runtime `perl` requirement.
5. **requires**: runtime `requires`, one per line: the requirement, then what the project uses for it (the pinned version, `core`, or `not pinned`). Before a build, the snapshot's list stands in, and the heading says so. Below that, one line with the counts of the other phases and relationships, such as `also: configure 2, test 2, develop 2, runtime suggests 8 (--all lists them)`.
6. **required by**: the direct requirers in the project, one line each, with the requirement they state. `cpanfile` is a requirer, and phases other than runtime are marked as in `tree` (`[test]`).
7. **provides**: the number of packages in the dist, and `--all` lists them with versions.
8. **build**: the artifact directory in `~/.caravan/builds/`, or `not built: run caravan install`.
9. **local**: when `local/` (from `caravan install --local`) holds this dist, the path of the module's file there.
10. **sha256**: the first 12 hex characters from `cpanfile.snapshot.sha256`, and `(not recorded)` for a dist from a URL, git or a local source.
11. A **note** line naming the next commands: `caravan tree --invert MODULE`, `caravan look MODULE`, and `caravan info --outdated MODULE` (left out when `--outdated` was given).

### Default vs flags

- Default: everything above, with the runtime requirements and their versions in use, and the other phases and the provided packages as counts.
- `--all`: every phase and relationship (configure, build, test, develop; requires, recommends, suggests), every provided package with its version and file, and feature requirements (`optional_features`).
- `--outdated`: one more line after `pinned`, worded as `caravan list --outdated` words it: ``newer: 1.0058  `caravan update Plack` takes it`` or `newer: 2.1.4  held back by the cpanfile's Amazon::S3 == 0.45`. `--dev` adds a newer developer release, as `list --outdated --dev` does. It uses the same code and the same network rules as `list --outdated`, with `-i`, `--default-index`, `--cooldown` and `--dev`. It doesn't change the exit status, which `list --outdated` uses for CI; info is for reading.
- `--path`: prints only the build directory, for `cd "$(caravan info --path Plack)"`. It exits 1 when the dist isn't built.
- `--json`: see section 5.
- `--cpanfile FILE`.

One module per run, as `show` takes. `Foo/Bar.pm` is read as `Foo::Bar`. `Foo@1.0` and ranges are refused: `caravan info shows the project's pin; caravan lib info Foo@1.0 describes a release`.

### Not in the project

- A module the cpanfile requires but the snapshot doesn't have yet: `Foo is in the cpanfile but not in cpanfile.snapshot: run caravan install`, exit 1.
- A module in neither: `Foo isn't in this project. caravan lib info Foo looks it up on the index.`, exit 1. A name that is close to one in the snapshot gets the "Did you mean" hint that `caravan tool install` gives.

## 3. `caravan lib info TARGET`

### Targets

The target is a module, and optionally a version:

| Written | Means |
|---|---|
| `Moo`, `Moo/Role.pm` | the release `caravan lib install` would pick now |
| `Moo@2.005004` | exactly that version (`== 2.005004`) |
| `'Moo>=2.0,<3'` | the newest release in the range that fits the perl |

This is `target::parse_lib` without the source branches: `module_file`, `equals_hint`, then `module`. Grammar today: what follows `@` is a version only when it starts with a digit (or `v` and a digit). `Moo@>=2` already fails with "isn't a version or a source". For info that message should say `write 'Moo>=2'`. Sources (`./PATH`, `dist:`, URLs, `git+`, and `Foo@SOURCE`) are refused with `caravan lib info takes a module and a version; caravan lib look SOURCE unpacks a source`. Exit 2, as for other usage errors.

### Resolution and what it fetches

It resolves as `caravan lib install` does for the same flags (`Picker` with the lib's `IndexSet`, the cooldown, `--dev`), so the output previews what an install would take. It doesn't check which perl the release needs: only the archive's META says that, and `lib info` downloads no archive. Then:

1. **Index**: the configured indexes' `02packages`, with the usual conditional re-check (`CARAVAN_INDEX_MAX_AGE` applies). With the default public CPAN, cpanmetadb and MetaCPAN are asked as `lib install` asks them, which happens only for a version that isn't the latest.
2. **The release's metadata**: a build of that pathname in `~/.caravan/builds/` for this perl gives it (MYMETA: the abstract, license, author, repository and requirements as configured). With no build, `lib info` shows only what the index has (the module, its version, the dist path) and what the destination has installed, and says that a build would add the rest. It never downloads an archive, and never runs `Makefile.PL`.
3. **MetaCPAN extras**: only when public CPAN owns the module (the source policy's "Release data" row):
   - `released 2023-01-05`, from the cache `list --outdated` already keeps (`release-dates-metacpan`), asked of MetaCPAN when it isn't there;
   - `latest X` when the pick isn't the newest release, with what holds it back when that's the cooldown;
   - with `--dev`, MetaCPAN's newest release, a developer release included, is the pick.
   A DarkPAN or a private default index gets none of these lines, and no name goes to a public service. There's no list of all versions: 02packages has only the latest, so the list would exist only for public CPAN. `caravan lib install --dry-run` and MetaCPAN's site cover that.

`--offline` opts out of all of it: the index comes from Caravan's cached copy with no request to its server, cpanmetadb and MetaCPAN aren't asked, and the release date, the cooldown and `--dev` don't apply. A version or range the cached index's release doesn't fit is an error, since the older releases are only known to the lookup services. With no cached copy of an index it says so and exits 1, as `caravan audit --offline` does for the advisory data.

### Installed state (`--perl`, `-l`, `-L`)

`lib info` takes `caravan lib install`'s destination flags and reports what that destination has, counting the way `lib install` counts:

- site library (default) and `-l DIR`: the module's file on the perl's `@INC` (with `-l`, DIR first), its `$VERSION` (read as `pmfile.rs` reads it, without loading the module), and its install record (Caravan's or cpanm's `.meta/DIST/install.json`, or a `.packlist`): `installed: 2.005004 in ~/.plenv/.../site_perl/5.34.1/Moo.pm (Moo-2.005004, .packlist)`;
- `-L DIR`: DIR and core only;
- core: `core: perl 5.34.1 has 1.52` (plus the installed copy if site_perl has a newer one);
- missing: `installed: no (in perl 5.34.1's site library)`.

With the install state known, and a build to read the requirements from, the requires lines show what this destination has for each requirement (`2.13`, `core 1.52`, `missing`), as brew's ✔/✘ do. That's the dependency question outside a project: what would `lib install` add.

`lib info` has no "required by" section: a site library has no dependency graph to read it from.

Like the rest of `caravan lib`, it ignores `cpanfile` and `caravan.toml`, also inside a project. Inside a project whose `caravan.toml` or cpanfile lists indexes, a note on stderr comes first: the project's indexes don't apply to `caravan lib`, `--default-index URL` keeps names off public services, and `caravan info MODULE` shows the project's pin. That tells someone who typed a private module name in a project directory why it went to public CPAN. Under `--default-index` nothing goes to public services, and the note isn't printed.

## 4. Examples

### `caravan info Plack` (in ~/dev/cpanmetadb-perl, perl 5.42.3)

The data below is real: the snapshot, the build's MYMETA and `caravan tree --invert Plack`.

```
$ caravan info Plack
Plack 1.0057
Perl Superglue for Web frameworks and Web Servers (PSGI toolkit)
pinned:     MIYAGAWA/Plack-1.0057.tar.gz (CPAN)   cpanfile: >= 1.0048
latest:     1.0058 (in caravan's index copy; --outdated checks the index)
license:    perl_5
author:     Tatsuhiko Miyagawa
homepage:   https://github.com/plack/Plack
repository: https://github.com/plack/Plack.git
bugtracker: https://github.com/plack/Plack/issues
perl:       >= 5.012
requires:
  Apache::LogFormat::Compiler >= 0.33    0.36
  Cookie::Baker >= 0.07                  0.14
  Devel::StackTrace >= 1.23              2.05
  Devel::StackTrace::AsHTML >= 0.11      0.15
  File::ShareDir >= 1.00                 1.118
  Filesys::Notify::Simple                0.14
  HTTP::Entity::Parser >= 0.25           0.26
  HTTP::Headers::Fast >= 0.18            0.22
  HTTP::Message >= 5.814                 7.04
  HTTP::Tiny >= 0.034                    core
  Hash::MultiValue >= 0.05               0.16
  Pod::Usage >= 1.36                     core
  Stream::Buffered >= 0.02               0.03
  Test::TCP >= 2.15                      2.24
  Try::Tiny                              0.32
  URI >= 1.59                            5.40
  WWW::Form::UrlEncoded >= 0.23          0.26
  parent                                 core
  also: configure 2, test 2, develop 2, runtime suggests 8, test suggests 12 (--all)
required by:
  cpanfile         Plack >= 1.0048, Plack::Request
  Starman 0.4019   Plack >= 0.9971
provides:   74 packages (--all)
build:      ~/.caravan/builds/5.42.3-darwin-2level/MIYAGAWA/Plack-1.0057
local:      local/lib/perl5/Plack.pm
sha256:     01cfe0362767
```

For a module that isn't the dist's main module, the header and the provides line change:

```
$ caravan info Plack::Request
Plack::Request (no version) in Plack-1.0057
Perl Superglue for Web frameworks and Web Servers (PSGI toolkit)
...
provides:   74 packages, Plack::Request in lib/Plack/Request.pm (--all)
```

A module left to core:

```
$ caravan info Digest::SHA
Digest::SHA 6.04
core:       perl 5.42.3, not pinned   cpanfile: any version
file:       ~/.plenv/versions/5.42.3/lib/perl5/5.42.3/darwin-2level/Digest/SHA.pm
required by:
  cpanfile         Digest::SHA
note: the snapshot leaves Digest::SHA to the perl; caravan lib info Digest::SHA describes CPAN's release
```

A git pin's `pinned` line: `pinned: git+https://github.com/me/Plack.git#my-branch at 3f9c2a1b7d40`.

Before `caravan install` on a fresh checkout: `pinned` and `required by` as above, the snapshot's requirements, then `build: not built: run caravan install (the abstract, license and requirements by phase come from the build)`.

### `caravan lib info Moo` (perl 5.34.1 on PATH, Moo 2.005004 in site_perl)

```
$ caravan lib info Moo
Moo 2.005005
Minimalist Object Orientation (with Moose compatibility)
release:    HAARG/Moo-2.005005.tar.gz (CPAN), released 2023-01-05
installed:  2.005004 in ~/.plenv/versions/5.34.1/lib/perl5/site_perl/5.34.1/Moo.pm (Moo-2.005004, .packlist)
license:    perl_5
author:     mst - Matt S. Trout (cpan:MSTROUT) <mst@shadowcat.co.uk>
repository: https://github.com/moose/Moo.git
bugtracker: https://rt.cpan.org/Public/Dist/Display.html?Name=Moo
perl:       >= 5.006
requires:                                 perl 5.34.1 has
  Carp                                    core 1.52
  Class::Method::Modifiers >= 1.10        2.13
  Exporter                                5.78
  Role::Tiny >= 2.002003                  2.002004
  Scalar::Util >= 1.00                    1.62
  Sub::Defer >= 2.006006                  2.006006
  Sub::Quote >= 2.006006                  2.006006
  recommends: Class::XSAccessor >= 1.18 (missing), Sub::Util (1.62)
  also: configure 1, test 1, develop 6, test recommends 2 (--all)
provides:   12 packages (--all)
note: caravan lib install Moo upgrades 2.005004 to 2.005005
```

`caravan lib info Moo@2.005004` describes that release, and its `release:` line reads `HAARG/Moo-2.005004.tar.gz (CPAN), released ...; latest 2.005005`. With `--default-index https://cpan.corp.example/`, the `released` and `latest` lines are gone and `release:` names the index: `release: HAARG/Moo-2.005005.tar.gz (cpan.corp.example)`.

With no build of Moo-2.005005 in `~/.caravan/builds/`, the output stops after `installed:`, with one line that says the abstract, license and requirements come from a build, which `caravan lib install Moo` makes.

`caravan lib info -L extlib Moo` against an empty `extlib` gives `installed: no (in extlib)`, and each requirement's column says `core 1.52` or `missing`.

## 5. `--json`

One object, snake_case keys as `audit --json` has them. Keys whose value is unknown are `null`, not left out, so scripts can index them. Both commands share the schema. Fields that apply to only one of them are `null` in the other.

```json
{
  "module": "Plack",
  "version": "1.0057",
  "dist": {
    "name": "Plack",
    "version": "1.0057",
    "main_module": "Plack",
    "pathname": "M/MI/MIYAGAWA/Plack-1.0057.tar.gz"
  },
  "source": {
    "type": "index",
    "index": "https://www.cpan.org/",
    "public": true,
    "pathname": "M/MI/MIYAGAWA/Plack-1.0057.tar.gz",
    "url": null,
    "path": null,
    "git": null
  },
  "requirement": ">= 1.0048",
  "abstract": "Perl Superglue for Web frameworks and Web Servers (PSGI toolkit)",
  "license": ["perl_5"],
  "author": ["Tatsuhiko Miyagawa"],
  "resources": {
    "homepage": "https://github.com/plack/Plack",
    "repository": "https://github.com/plack/Plack.git",
    "bugtracker": "https://github.com/plack/Plack/issues"
  },
  "metadata_from": "MYMETA.json",
  "dynamic_config": false,
  "perl": ">= 5.012",
  "requires": [
    {"module": "URI", "phase": "runtime", "relationship": "requires", "requirement": ">= 1.59",
     "feature": null, "have": {"version": "5.40", "dist": "URI-5.40", "core": false}}
  ],
  "required_by": [
    {"by": "cpanfile", "dist": null, "version": null, "module": "Plack", "phase": "runtime", "relationship": "requires", "feature": null, "feature_selected": null, "requirement": ">= 1.0048"},
    {"by": "dist", "dist": "Starman-0.4019", "version": "0.4019", "module": "Plack", "phase": "runtime", "relationship": "requires", "feature": null, "feature_selected": null, "requirement": ">= 0.9971"}
  ],
  "provides": [{"module": "Plack", "version": "1.0057", "file": "lib/Plack.pm"}],
  "core": null,
  "build": "~/.caravan/builds/5.42.3-darwin-2level/MIYAGAWA/Plack-1.0057",
  "local": "local/lib/perl5/Plack.pm",
  "sha256": "01cfe036...",
  "installed": null,
  "release_date": null,
  "latest": null,
  "outdated": null,
  "developer_release": null
}
```

- `source.type` is one of `index`, `dist`, `url`, `path`, `git` or `core`. `git` is `{"url", "ref", "commit"}`.
- `requires` lists every phase and relationship whatever `--all` says. `have` is the snapshot's pin (project), what the destination has (lib), or `null`.
- A requirement of one of the release's optional features has that feature's name in `feature`; the text lists these under `feature NAME:` with `--all`. In `required_by`, a requirement from a cpanfile feature has the feature's name in `feature` and whether the project installs it in `feature_selected`.
- `have` is `null` for a core module whose version in this perl doesn't satisfy the requirement (project).
- `core` is `{"perl": "5.42.3", "version": "6.04", "used": true}`.
- `installed` (lib only) is `{"where": "site" | "local_lib", "root": PATH, "version", "file", "record": "install.json" | "packlist" | null}`, or `null`.
- `release_date` (lib) is `null` unless public CPAN owns the module, and under `--offline`. `latest` is `{"version", "pathname", "held_back_by": TEXT | null}`: in a project, the owning index's release from Caravan's cached copy (`null` with no copy), or the fresh answer with `--outdated`; in lib, the index's latest release.
- `metadata_from` is `MYMETA.json` or `MYMETA.yml` for a build, `cpanfile.snapshot` for a project's dist that isn't built (its requirements then have `"phase": null`), and `null` when there's no build to read (lib).
- `outdated` (project with `--outdated`) is `{"version", "update_takes_it": bool, "held_back_by"}`. Only the requested dist is looked up. The text says `newer: none` only when the index lists the dist at the pinned version or older; for a git, url or path pin, or a dist no index lists, it says `newer: not checked` and why.
- `developer_release` (project with `--outdated --dev`) is `{"version"}` for a TRIAL release on MetaCPAN newer than the stable ones, or `null`.
- Home directories are written out in full in JSON (the `~` above is for this page). Credentials in index URLs are masked, as everywhere else.
- Exit status: 0 when the module was found, 1 when it wasn't, 2 for a usage error.

## 6. `caravan show`, and the aliases

Recommendation: **fold `show` into `info` and remove `caravan show`.**

- `show` answers a subset of `info`'s question: which dist, which version, where it's built. Two commands for one job is what the recent alias removals took out. `info` is the name cargo, brew, bundle, composer and npm use, and the name the issue asks for.
- What scripts use from `show` is the path, so `caravan info --path` gives it on its own (bundle and composer have the same flag). Today's line, `Plack (1.0057) in DIR`, has to be parsed to get at it.
- `caravan show` exits 2 with ``caravan show is now `caravan info` `` and the `--path` form, as `caravan rollout` names what replaced it.
- **Aliases**: `carton show MODULE`, `carmel show MODULE` and `carmel info MODULE` run `caravan info MODULE`. Carton printed only `Plack-1.0057` and Carmel `Plack (1.0057) in DIR`; the aliases don't promise parity, and `info`'s first line still names the module and version. `carmel find` stays refused, as there is no main-CLI form.
- Help, `man caravan-show`, the README's "Inspect dependencies" block and DESIGN's Commands table move to `info`. The README's Carton and Carmel tables change `caravan show` to `caravan info`.

`caravan look` and `caravan lib look` stay as they are. They open a shell, and `info` reads files.

## 7. Implementation notes

- `cmd_show` (`src/project.rs`) becomes `cmd_info`. It uses `artifact_for` and the graph already. The reverse edges come from the graph that `tree --invert` walks. The requirement column comes from the artifact's MYMETA via `meta.rs`, and the pins come from the snapshot.
- `lib info` sits next to `lib look` in `libs.rs`. It asks the `Picker` directly (`newest`), reads a build's MYMETA from the artifact repository, and reads an installed `.pm`'s version with `pmfile.rs`.
- `--outdated` reuses `project/outdated.rs` for one dist.
- Rough size: project info about 250 lines, lib info about 200, the shared renderer and JSON about 150, plus tests: in a fixture project (pinned, git, core, not built, not in project) and against a local index directory for lib info (exact version, range, private default with no MetaCPAN lines, `-L`).

## 8. Questions the proposal left open, as decided

1. **`caravan show` is removed outright**, with no hidden alias: Caravan isn't released yet. Running it exits 2 and names `caravan info`.
2. **`caravan info` shows `latest` by default from the index copy Caravan already has**, with no request. With no copy in the cache the line is left out. `--outdated` asks the index.
3. **`caravan lib info` never downloads an archive**, and has no flag that does. A build of the release in the artifact repository gives the abstract, license, repository and requirements; without one, the output has the index fields and the installed state.
4. **MetaCPAN's release date and `latest ... held back by` are shown in `lib info`** when public CPAN owns the module. `--offline` opts out: cached index only, no MetaCPAN, no network.
5. **Inside a project, `lib info` ignores the project's indexes**, as all of `caravan lib` does, and says so in a stderr note that names `--default-index`.
6. **`requires` lists the runtime requirements with the version in use by default**; the other phases are under `--all`.

## Rules both commands keep

- Neither installs a perl. The perl is chosen as for any command (`--perl`, `CARAVAN_PERL`, `.perl-version`), and one that isn't installed is an error naming `caravan perl install`.
- `caravan lib info` never runs the project's cpanfile. Its note about a project's indexes reads caravan.toml and the cpanfile's `mirror` lines as text, and isn't printed under `--offline`.
- `caravan info` describes only what the snapshot pins. With a snapshot, a module it doesn't pin is an error (exit 1) that says to run `caravan install`, even when the artifact repository has a build of it; a core module counts as left to core only when the perl's version satisfies every requirement on it.
- A pinned dist's build is found by its source: the PAUSE path, the cpanfile's url, or the snapshot's git commit, with the project's build options.
- The commands `caravan lib info` suggests keep `-l`/`-L`, `--perl`, the indexes, `--dev` and the cooldown, quoted for a shell. When an index URL carries credentials, no command is printed.
