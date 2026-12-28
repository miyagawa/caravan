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

1. Set `version` in `Cargo.toml`, and run `cargo build` so that `Cargo.lock` has the new version too. The release builds use `--locked`, which fails when `Cargo.lock` is stale. In `CHANGELOG.md`, rename the "Unreleased" heading to the version and today's date, such as `## 1.0.0 - 2027-01-05`, and start a new "Unreleased" section above it. Commit all three files.
2. Tag the commit and push the tag:

   ```sh
   git tag v1.0.0
   git push origin v1.0.0
   ```

   The Release workflow (`.github/workflows/release.yml`) checks that the tag matches `Cargo.toml` and that `CHANGELOG.md` has the release's section, with its date. It builds the four archives and creates a **draft** release, with the section as its notes. The draft has the archives, their `.sha256` files, `SHA256SUMS` and `caravan.rb`.
3. Look over the draft and publish it.
4. Copy `caravan.rb` from the release to `Formula/caravan.rb` in `miyagawa/homebrew-tap`, then commit and push it.
5. Publish the crate with `cargo publish`. The crate is `caravan-perl`, because the name `caravan` belongs to another project. Its binary is still `caravan`.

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
