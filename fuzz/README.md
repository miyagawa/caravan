# Fuzzing Caravan's parsers

libFuzzer harnesses ([cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz)) for the parsers
that read bytes Caravan didn't write.

| target | what it reads | code |
| --- | --- | --- |
| `cpanfile` | a cpanfile's text (the scanner behind `caravan add`/`remove` and script blocks), and the perl shim's JSON report of one | `src/cpanfile_edit.rs`, `src/cpanfile.rs` |
| `snapshot` | cpanfile.snapshot; what parses is written and read back the same | `src/snapshot.rs` |
| `meta_json`, `meta_yaml` | META.json / META.yml and their MYMETA forms, with the YAML reader | `src/meta.rs` |
| `version` | version strings and requirement ranges, one per line; the ordering is checked for consistency, and a requirement has to print as one that reads back the same | `src/version.rs`, `src/requirements.rs` |
| `index` | 02packages.details.txt; the sorted lookup table has to answer as the parsed index does, and to survive records that are the input's bytes | `src/index.rs` |
| `distname` | a distribution's file name or PAUSE path | `src/dist.rs` |
| `unpack_tar`, `unpack_zip` | an archive, unpacked into a directory; nothing outside it may change, and no symlink in it may point out of it | `src/unpack.rs` |
| `distroprefs` | a distroprefs YAML file | `src/distroprefs.rs` |
| `checksums` | a CPAN author directory's CHECKSUMS, and the cooldown's dates and durations | `src/cooldown.rs` |
| `netrc` | a .netrc | `src/netrc.rs` |
| `pmfile` | a .pm file's `$VERSION`, read without perl | `src/pmfile.rs` |
| `caravan_toml` | caravan.toml | `src/caravan_toml.rs` |

## Layout

Caravan is a binary crate, so this crate builds `../src/main.rs` as a library named `caravan`,
under the `--cfg fuzzing` cargo-fuzz sets. That turns on `src/fuzz.rs`, which has one
function per target; `fuzz_targets/NAME.rs` only calls `caravan::fuzz::NAME`. Nothing here is
part of the main crate's build: `fuzz/` is its own workspace, with its own `Cargo.lock`.

`Cargo.toml` repeats the main crate's `[dependencies]`: copy a change there to here.

- `seeds/NAME/`: the starting inputs, from test fixtures and a few CPAN files. Committed.
- `corpus/NAME/`: what a run adds. Not committed.
- `artifacts/NAME/`: the inputs that crashed, hung or ran out of memory. Not committed.

## Running

```sh
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz

fuzz/run version            # ten minutes
fuzz/run unpack_tar 3600    # an hour
fuzz/run index 600 -jobs=4 -workers=4
```

`fuzz/run TARGET [SECONDS] [libFuzzer options]` is `cargo +nightly fuzz run` with the two
corpus directories, a 10 second timeout per input and a 2 GB memory limit.

The `index`, `unpack_*` and `distroprefs` targets write under
`$TMPDIR/caravan-fuzz-PID/`; remove those directories after a run.

## A finding

```sh
cargo +nightly fuzz tmin TARGET fuzz/artifacts/TARGET/crash-...    # a smaller input
cargo +nightly fuzz run TARGET fuzz/artifacts/TARGET/minimized-from-...   # run it again
```

Fix it in `src/`, and add a unit test with the minimized input to the parser's module.
