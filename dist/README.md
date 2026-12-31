# Releasing Caravan

The files here build and ship the prebuilt binaries:

- `build-release TARGET [OUTDIR]` builds one target and packs it into `caravan-TARGET.tar.gz`, with a `.sha256` file beside it. `OUTDIR` defaults to `target/dist` and is relative to the checkout.
- `install.sh` is the install script served at https://caravan.cpanmin.us/install.sh: the Site workflow publishes it with `site/` to GitHub Pages. It downloads the archive for the machine from the GitHub release, checks it against the `.sha256` file, and installs the binary into `~/.local/bin`.
- `release-notes VERSION` prints `CHANGELOG.md`'s section for the version, which becomes the release's notes.
- `homebrew-formula VERSION DIR` prints the formula for `miyagawa/homebrew-tap`, filled in from the `.sha256` files in `DIR`.

The targets:

| Target | Built on | Notes |
|---|---|---|
| `aarch64-apple-darwin` | macOS | |
| `x86_64-apple-darwin` | macOS | Cross-built from Apple silicon |
| `x86_64-unknown-linux-musl` | Linux or macOS | Static, through `cargo zigbuild` |
| `aarch64-unknown-linux-musl` | Linux or macOS | Static, through `cargo zigbuild` |

The archive names carry no version, so `releases/latest/download/caravan-TARGET.tar.gz` always names the newest release. `install.sh` relies on that.

## Making a release

1. Set `version` in `Cargo.toml`, and run `cargo build` so that `Cargo.lock` has the new version too. The release builds use `--locked`, which fails when `Cargo.lock` is stale. Move the entries in `changes/` into a new section of `CHANGELOG.md`, as [changes/README.md](../changes/README.md#at-release-time) describes, such as `## 1.0.0 - 2027-01-05`. Commit `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md` and the deleted files.
2. Tag the commit and push the tag:

   ```sh
   git tag v1.0.0
   git push origin v1.0.0
   ```

   The Release workflow (`.github/workflows/release.yml`) checks that the tag matches `Cargo.toml` and that `CHANGELOG.md` has the release's section, with its date. It builds the four archives and creates a **draft** release, with the section as its notes. The draft has the archives, their `.sha256` files, `SHA256SUMS` and `caravan.rb`.
3. Look over the draft and publish it.
4. Copy `caravan.rb` from the release to `Formula/caravan.rb` in `miyagawa/homebrew-tap`, then commit and push it.
5. Publish the crate from a fresh clone of the tag, so that it holds exactly the tagged commit and none of a working tree's local changes. The crate is `caravan-perl`, because the name `caravan` belongs to another project. Its binary is still `caravan`.

   ```sh
   git clone --branch v1.0.0 --depth 1 https://github.com/miyagawa/caravan.git caravan-v1.0.0
   cd caravan-v1.0.0
   cargo publish --dry-run --locked
   cargo publish --locked
   ```

6. Update the guides that pin a Caravan release, `docs/guides/docker.md` and `docs/guides/github-actions.md`, to the new version and its `x86_64-unknown-linux-musl` checksum. Then commit them to master and push. Run this in your master checkout, not in the tag clone from step 5:

   ```sh
   v=1.0.0
   sum=$(curl -fsSL https://github.com/miyagawa/caravan/releases/download/v$v/caravan-x86_64-unknown-linux-musl.tar.gz.sha256 | cut -d' ' -f1)
   if echo "$sum" | grep -qxE '[0-9a-f]{64}'; then
     perl -pi -e "s/^ARG CARAVAN_VERSION=.*/ARG CARAVAN_VERSION=$v/; s/^ARG CARAVAN_SHA256=.*/ARG CARAVAN_SHA256=$sum/" docs/guides/docker.md
     perl -pi -e "s/^(\s+version: )[0-9.]+\$/\${1}$v/; s/^(\s+checksum: )[0-9a-f]{64}\$/\${1}$sum/" docs/guides/github-actions.md
     git diff docs/guides
   else
     echo "no checksum for v$v"
   fi
   ```

   The checksum is known only once the Release workflow has built the archives, so this commit comes after the tag. The site's pages at the root take the guides from the release's tag, so they show the new version from the next release on. `/dev` and GitHub show it at once.

After each step, check that the new version is what people get:

- The release: `https://github.com/miyagawa/caravan/releases/latest/download/caravan-x86_64-unknown-linux-musl.tar.gz` redirects to the new tag, and `curl -fsSL https://caravan.cpanmin.us/install.sh | sh -s -- --dir /tmp/caravan-check` installs the new version.
- The tap: its Test workflow, which runs on each push, passes `brew install` and `brew test` on macOS and Linux.
- The crate: `cargo install caravan-perl --root /tmp/caravan-check` builds the new version.

The [setup-caravan](https://github.com/miyagawa/setup-caravan) action needs no change: its `version` input defaults to `latest`.

## Building locally

The macOS targets need only `rustup target add`. The Linux targets also need [zig](https://ziglang.org/download/) 0.14 on `PATH` and `cargo install cargo-zigbuild`.

```sh
for t in aarch64-apple-darwin x86_64-apple-darwin x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
    dist/build-release $t
done
```

To try `install.sh` against those archives:

```sh
sh dist/install.sh --from file://$PWD/target/dist --dir /tmp/caravan-bin
```
