# Refactoring review: Codex GPT Astra (high), 2026-12-24

Raw output at 2513001+231e832, not edited. Prompt: 2026-12-24-prompt.md. Verification notes are in the PER-46 comment.

# Caravan refactoring review

I’d make 12 changes, ranked by payoff relative to effort. The strongest opportunities are around failure handling and the places where two parts of Caravan make independent decisions about the same input.

I would keep the staging lib, the current `Options` structure and the scheduler’s overall design. I also wouldn’t start a resolver rewrite. There are smaller changes that address specific disagreements between the resolvers.

This is a read-only review of the current source and tests. I haven't run the suites or benchmarks. The failure cases below are findings from tracing the code, with proposed regression tests to confirm them. No files were modified.

## Ranked recommendations

| # | Change | Main payoff | Risk | Effort |
|---|---|---|---|---|
| 1 | Make cpanfile edits recoverable | Prevent losing a user's cpanfile | S | S |
| 2 | Centralize safe rollout replacement | Prevent deleting unrelated files | M | S |
| 3 | Load and validate the integrity lock once | Prevent silently bypassing archive verification | M | S |
| 4 | Represent static-install eligibility as a boolean | Prevent skipping a required build | S | S |
| 5 | Use one target-perl requirement check | Fix incorrect cpm acceptance and rejection | S | S |
| 6 | Give captured command output an explicit lifetime | Remove a potential two-second wait per verbose step | S | S |
| 7 | Finish the in-memory snapshot conversion for cpm | Remove temporary files and preserve resolver order | S | S |
| 8 | Match artifacts by source and provided version | Prevent selecting the wrong store build | M | M |
| 9 | Share configured metadata between builds and reuse | Prevent dependencies disappearing from warm installs | M | M |
| 10 | Preserve lookup provenance through cooldown | Make frozen and cached installs reliable | M | M |
| 11 | Package the snapshot directly | Include test pins and select the correct archives | M | M |
| 12 | Give native commands an explicit project context | Fix path selection and make commands independently testable | M | M |

All source references below are under `src/`.

---

## 1. Make cpanfile edits recoverable

**Risk S · Effort S**

**Now.** `carmel.rs:841–906`, `App::cmd_add`, reads the original file with:

```rust
let old = std::fs::read_to_string(&path).ok();
let mut text = old.clone().unwrap_or_default();
```

An existing cpanfile containing invalid UTF-8 is treated as an absent file. If it's writable, `edit_and_install` at `987–998` overwrites it. On installation failure, the `None` rollback branch deletes it.

There's a second hole. After writing the edit, `cmd_install` can reach `App::perl` at `415–423`, which calls `process::exit(1)`. That bypasses rollback entirely. `cooldown::secs` at `cooldown.rs:46–54` can similarly exit on invalid environment configuration.

`cmd_remove` already handles read errors more carefully.

**Change.** Introduce a small `CpanfileEdit` that owns the path and original contents.

- Only `ErrorKind::NotFound` means there was no original file.
- Write the replacement through a sibling temporary file and rename it, preserving permissions.
- Restore the original on installation errors.
- Resolve fallible invocation settings before editing, or propagate their errors through `Result` instead of exiting inside the command.

Keep Perl evaluation and the existing text editor. This change is independent of how declarations are rewritten.

**Payoff.** Prevents destructive edits on read errors and makes the documented rollback guarantee hold for failures beyond dependency resolution.

**Order.** Extend `xt/carmel/t/add.t` with an existing non-UTF-8 cpanfile, a missing pinned perl and a failed install. First fix the read handling, then the write and rollback paths.

## 2. Centralize safe rollout replacement

**Risk M · Effort S**

**Now.** `carmel.rs:2425–2431`, `check_rollout_target`, protects an explicitly supplied native `-L` or Carmel `--path` directory. However:

- `App::cmd_rollout` at `1845–1850` goes straight to `rollout_into` for the default `local/`.
- Carton's `App::update_dependencies` branch at `1099–1107` also goes straight to `rollout_into`.
- `check_rollout_target` treats every `read_dir` error as an empty directory.
- `rollout_into` at `1890–1897` renames the old directory away, renames the new directory into place, then recursively removes the old one.

That means a Carton `--path` pointing at an unrelated populated directory can replace it wholesale. A failed second rename also leaves the original directory displaced.

The store already has an atomic directory exchange implementation in `store.rs:512–556`, `import` and `swap`.

**Change.** Put the replacement policy at the point that replaces the directory.

```rust
fn replace_directory(prepared: &Path, destination: &Path) -> Result<()>
```

Have rollout validate ownership before calling it. Accept missing, empty or recognized rollout directories. Handle legacy Carton installations explicitly where compatibility requires it. Distinguish missing directories from inspection errors.

Reuse `swap` where supported. In the fallback, restore the old directory if publishing the new one fails. Print the completion message after publication succeeds.

**Payoff.** One implementation of the destructive operation, with an enforceable safety condition and a recoverable fallback.

**Order.** Add sentinel-file tests for native `-L`, Carmel's default and explicit rollout, and Carton's default and custom paths. Extract and test the replacement primitive, then migrate the callers individually.

## 3. Load and validate the integrity lock once

**Risk M · Effort S**

**Now.** The same sidecar goes through several independent reads:

- `carmel.rs:101–107`, `read_integrity`, treats every read error as an empty lock and silently drops malformed lines.
- `App::build`, `708–710`, supplies one copy to the engine.
- `App::install`, `1154–1161`, calls `locked_hashes`.
- `check_integrity_only`, `1355–1359`, or `check_and_save_integrity_keeping`, `1419–1439`, performs more checks and reads.

Meanwhile, `engine.rs:1428–1440`, `Engine::fetch_module`, logs a failure to calculate an archive's hash and proceeds to unpack it.

An unreadable lock and an absent lock have very different meanings. At present both can lead to an unchecked installation.

**Change.** Add an `IntegrityLock` with a fallible loader, archive verification, artifact verification and sorted serialization. Load it once for the installation and pass the same instance to the engine and snapshot writer.

- Treat a missing sidecar as the existing unlocked-project case.
- Report malformed hashes, conflicting duplicate entries and other read errors.
- Refuse to unpack a locked archive whose hash couldn't be calculated.
- Return the verified hash map from installation and extend it with retained test pins when saving.
- Write the sidecar through a unique sibling temporary file.

Keep the existing format, legacy artifact fallback and `CARAVAN_NO_INTEGRITY` behavior.

**Payoff.** Removes repeated verification and closes specific paths that currently turn an I/O error into permission to proceed.

**Order.** Add parser unit tests and extend `xt/carmel/t/integrity.t` with malformed and unreadable sidecars. Switch download verification first, then artifact verification and serialization. Retain the assertions that frozen installs leave both files unchanged.

## 4. Represent static-install eligibility as a boolean

**Risk S · Effort S**

**Now.** `meta.rs:263–268`, `Meta::from_value`, converts `x_static_install` to an `Option<i64>` using:

```rust
if f == 1.0 { 1 } else { f as i64 }
```

`static_install.rs:11–13`, `opts_in`, then checks `== Some(1)`.

Consequently, both `1.5` and `"1.5"` opt into static installation. The floating-point conversion truncates them to `1`. `Engine::build_stuff` at `engine.rs:1789–1808` can consequently bypass the distribution's configure and build scripts.

The existing `x_static_install_is_eq_1` test at `meta.rs:476` checks `2`, but misses fractional values.

**Change.** Normalize the field once to a boolean indicating whether the value equals one under the intended Perl rules. Preserve support for `true`, `1`, `1.0` and `"1.0"`. Remove the integer conversion and expose a single eligibility predicate.

**Payoff.** Fixes a concrete departure from the static-install opt-in rule. The type also prevents future callers from inventing their own interpretation of that field.

**Order.** Add tests for `1.1`, `1.5`, `"1.5"`, `0.9` and the existing accepted representations. Check the static-install differential fixtures and `xt/cpanm/t/static_install.t` and `xt/cpm/t/25_static_install.t`.

## 5. Use one target-perl requirement check

**Risk S · Effort S**

**Now.** The engine already has the right abstraction in `engine.rs:1577–1584`, `check_perl_version` and `perl_version`. It selects the target CoreList version when `--target-perl` is specified.

Two other paths bypass that decision.

- `main.rs:696–701`, `install_with`, checks a top-level cpanfile requirement against `engine.perl().version`, the build interpreter's version.
- `cpm.rs:221–232`, `install`, removes `perl` from the targets and returns success immediately if no other requirements remain.

For example, a cpanfile requiring Perl 5.20 can pass its initial check on a 5.40 host when installing for 5.16. A cpanfile containing only an impossible Perl requirement never reaches the check.

**Change.** Expose the engine's effective target version or a fallible `check_perl_requirement` method. Use it for the cpanfile preflight and dependency checks. Move the empty-target success case after validation whenever a Perl requirement exists.

**Payoff.** Makes top-level and transitive requirements agree, including for projects that have no non-core dependencies.

**Order.** Extend `xt/cpm/t/11_target_perl.t` and `14_perl_req.t` with both cases. Change the preflight first, then the early return. Keep the existing policy for unknown CoreList versions.

## 6. Give captured command output an explicit lifetime

**Risk S · Effort S**

**Now.** `runner.rs:125–171`, `run`, creates a pipe only when output is captured. It creates the output channel unconditionally.

When verbose mode skips the pipe, `out_tx` stays alive in the calling function with no reader thread to send anything. At `225–239`, the function nevertheless waits on `out_rx.recv_timeout(Duration::from_secs(2))`.

The same path is possible if pipe creation fails. The two-second timeout was intended for processes that leave descendants holding a pipe open.

**Change.** Construct the channel inside the captured-output branch and return an optional capture handle.

```rust
let capture = reader.map(|reader| {
    // Spawn reader and return its receiver.
});
```

Only wait for a receiver that actually exists. Keep the bounded wait for inherited pipe descriptors. Remove the unused `tmp_dir` argument at `90,128` and its call-site plumbing.

**Payoff.** Eliminates an unnecessary wait in verbose cpanm and cpm builds. It also makes the distinction between inherited and captured output explicit.

**Measurement plan.** Measure an immediate-success subprocess through `runner::run` in both modes, then compare ten runs of a tiny local MakeMaker distribution with and without `-v`. Time the entire call, since the existing trace at `215–223` is emitted before the receiver wait. This is a code-derived prediction, not a measured speedup.

**Order.** Add the subprocess regression test, implement optional capture, then exercise timeout and build-log tests.

## 7. Finish the in-memory snapshot conversion for cpm

**Risk S · Effort S**

**Now.** Phase C fixed the project build path. Two cpm paths still manufacture index text.

- `carmel.rs:2381–2390`, `snapshot_index`, emits 02packages text and immediately reparses it.
- `cpm.rs:99–107,173–188,248–251`, `install`, turns `--resolver snapshot` into a temporary file named `cpm-snapshot-PID.txt`, adds an `02packages,FILE` resolver, then removes it.

The second path also loses ordering. A boolean remembers the snapshot resolver, and the generated resolver is appended after all the others regardless of where the user specified it.

`index.rs:61–67`, `PackagesIndex::from_entries`, already provides the necessary construction primitive.

**Change.** Give `Snapshot` an index conversion with an explicit duplicate-provider policy. Use first-provider semantics for cpm and retain the existing last-provider semantics for Carmel's build index.

Represent an explicit snapshot resolver as an in-memory `Lookup` variant in its original position. Preserve the separate implicit snapshot-first behavior for dependency-file installs. Filter empty pathnames consistently with the old text parser.

Delete the temporary-file machinery and `snapshot_packages_text` once unused.

**Payoff.** Removes roughly 25 lines of temporary-file and conversion code, eliminates leaked files on early returns, and fixes resolver ordering.

**Order.** Replace the temporary-filename assertion in `xt/cpm/t/21_resolver_option.t:226` with a check of the selected version. Add competing-resolver and duplicate-provider cases. Convert implicit snapshots first, then explicit resolvers.

---

## 8. Match artifacts by source and provided version

**Risk M · Effort M**

**Now.** There are three independent weaknesses in the store match.

- `carmel.rs:526–549`, `App::resolver`, reduces a `dist` pin to its `Dist-Version`, discarding the PAUSE author and path.
- `Pin::matches` at `2661–2666` compares only that name. `Resolver::recurse` at `2748–2765` checks `accepts_all` for ordinary unpinned matches, but skips it for the explicit-source branch.
- `store.rs:456–474`, `Repository::find_dist`, can return a same-named artifact without verifying that it provides the requested package. `Resolver::recurse` uses that as a fallback after `find_dist_where` fails.

Two authors can publish the same distribution name and version. A local tarball can also provide a version below the cpanfile's minimum. Those are distinct cases that the current matching paths can accept incorrectly.

**Change.** Give the resolver one candidate predicate, covering:

1. The requested package and actual provided version.
2. The normalized full PAUSE pathname, URL or git/ref identity.
3. The requested build key.
4. The engine's allowed artifact set, where present.
5. The accumulated requirements on the candidate's other provided packages.

Apply it to both indexed and fallback searches. Remove the unchecked `find_dist` fallback. Preserve any intentional legacy metadata exceptions as explicit, tested cases.

In `engine.rs:198–204,851–859`, use the corresponding source identity for deduplication where two distributions have the same `distvname`.

**Payoff.** Makes the advertised override semantics hold for same-name releases, and prevents a source override from silently defeating a version constraint.

**Order.** Start with synthetic repository fixtures containing two authors, one missing provider, and an incompatible URL build. Consolidate store matching first. Then update engine deduplication. Run `native_override.t`, `native_build_options.t`, `bad_provides.t`, `global_merge.t` and `frozen.t`.

## 9. Share configured metadata between builds and reuse

**Risk M · Effort M**

**Now.** `engine.rs:1760–2069`, `Engine::build_stuff`, is 310 lines. A particularly useful extraction is its post-configure metadata handling.

- `find_prereqs` at `2219–2248` supports MYMETA.json, MYMETA.yml and the appropriate static META fallback.
- `build_stuff` reads metadata again at `1885` and calls `find_prereqs` again at `1918` to partition build and runtime requirements.
- `save_meta` at `2202–2207` copies only MYMETA.json.
- `install_prebuilt` at `947–952` and `Artifact::meta` at `store.rs:185–193` read only JSON.

A distribution that produces only MYMETA.yml can have its dependencies correctly recognized during the build and then lose them during store resolution or rollout.

There's another discrepancy. `install_prebuilt` uses `effective_prereqs(&[])` even for a target with selected features. The fresh-build path uses `features_for`.

**Change.** Introduce a `ConfiguredMetadata` result immediately after configuration. It should retain the selected metadata source, parsed `Meta`, and effective prerequisites.

Derive the full dependency list and build-phase membership from that result. Preserve the `Module::Install` workaround and feature selection. Have the artifact writer retain the selected metadata, and give fresh and prebuilt paths a shared way to read it.

Maintain `Meta::load_first`'s existing first-file semantics, including the behavior for a malformed first file.

**Payoff.** Removes repeated metadata selection from the longest engine function and makes cold versus warm dependency equivalence directly testable.

**Order.** Add a YAML-only fixture with a runtime dependency and a feature-enabled target installed twice into separate libraries. Extract metadata selection, fix storage and reuse, then simplify `build_stuff`. Run `xt/meta-diff`, the cpanm MYMETA tests and cpm's prebuilt and feature tests.

## 10. Preserve lookup provenance through cooldown

**Risk M · Effort M**

**Now.** `engine.rs:1219–1283`, `search_module`, returns a `Dist` regardless of which lookup succeeded. `resolve_name` at `1106–1107` then applies cooldown indiscriminately.

A snapshot hit from `Lookup::Pins` at `1223–1229` therefore loses the fact that it was pinned. The cooldown exemption at `1112–1115` recognizes exact requirement strings, but snapshot versions are not necessarily passed as exact requirements.

The warm-store case hides this because it doesn't need the engine.

Separately, `carmel.rs:732–745`, `App::search_module`, can fall back to CPAN or MetaDB even when the project is using `--cached`. `explain_missing` guards one fallback at `784` but can still ask MetaCPAN for release dates at `793–795`.

**Change.** Return the lookup origin alongside the candidate, for example:

```rust
enum Origin {
    Snapshot,
    Explicit,
    Index,
    History,
}
```

Use that information to decide whether cooldown applies. Consolidate the release-age decision currently duplicated between `Engine::cooldown` and `App::search_module` into `cooldown.rs`.

For cached installations, construct a lookup policy that excludes network lookups, including diagnostic lookups and cooldown history. Keep cpanm's normal lookup ordering intact.

**Payoff.** Prevents a cold installation from reconsidering an existing snapshot pin. Makes offline behavior enforceable across the whole lookup path.

**Order.** Extend `native_cooldown.t` with a fresh store and an existing recent pin. Extend `native_package.t` with cooldown enabled, a missing package and a ranged requirement. Test with a network-denying transport or local fixture server. Then consolidate cooldown decisions.

## 11. Package the snapshot directly

**Risk M · Effort M**

**Now.** `carmel.rs:1902–1969`, `index_packages` and `cmd_package`, resolve the cpanfile against the store again, derive a package map from those artifacts, then find the first matching archive under any download-cache namespace.

That differs from the snapshot in two important ways.

- `cmd_test_deps` at `2485–2519` adds test-only distributions to the snapshot. `keep_test_pins` at `1382–1417` deliberately retains them. Ordinary `resolve` doesn't traverse those test edges, so packaging can omit them.
- The download cache is namespaced per mirror by `engine.rs:2650–2660`, `cache_namespace`. Packaging ignores that distinction and takes the first matching pathname without checking its locked digest.

A third edge case comes from non-CPAN builds. An empty `pathname` becomes a failed archive lookup.

**Change.** Build a `PackagePlan` from the snapshot's distributions.

- Collect unique nonempty archive pathnames independently of the package-to-distribution index.
- Include retained test-only distributions.
- Select cached archives by the expected digest when one exists.
- Handle URL and git entries explicitly, explaining any external sources that still need to be present for an offline installation.
- Generate 02packages from the snapshot's providers using the existing real-format emitter.

Keep the existing missing-cache diagnostic. Preserve Carmel's existing behavior for commands that legitimately operate without a snapshot.

**Payoff.** Packaging reflects what the project actually locked, works independently of unrelated store contents, and avoids producing an archive bundle that fails its own integrity check on another machine.

**Order.** Add a `test-deps → package` fixture, a two-mirror fixture with different archive bytes, and a local-source fixture. Implement the plan as a pure function, then switch native packaging and Carton's bundle command. Run both package suites with `TEST_CLEAN=1`.

## 12. Give native commands an explicit project context

**Risk M · Effort M**

**Now.** The issue with `carmel.rs` isn't simply its size. It has multiple ways to discover which project and Perl a command is operating on.

- `main.rs:539–576`, `find_project` and `enter_project`, find the root, set globals and optionally change the current directory.
- `carmel.rs:111–179` stores native mode, start time, build count, cached mode, rollout destination, project options and root in process globals.
- `App::cpanfile_path` at `448–457` rediscovers the cpanfile.
- `perls.rs:188–189`, `for_cpanfile`, always reads `./cpanfile`.
- `Runner::new_native` at `2928–2942` reads environment data from the root, while `warn_other_perl` and `Runner::env` independently call `pinned_bin`.

There are already observable inconsistencies. A relative `PERL_CARMEL_CPANFILE=sub/cpanfile` can be interpreted again after changing into `sub/`. An unpinned `caravan exec` from a subdirectory can read the root's environment but miss the root cpanfile's Perl requirement. The same cpanfile may also be evaluated repeatedly during one command.

**Change.** Introduce a per-invocation `Project` containing the resolved root, absolute cpanfile path, invocation directory and command settings. Give it a lazily selected Perl and explicit access to the evaluated cpanfile.

Have the native front end call operations on that context directly. Leave Carmel's argument parser and Carton's compatibility settings at their respective entry points.

Move the seven invocation globals into this context as callers migrate. Start with project paths and Perl selection. There's no need to move every method out of `carmel.rs` at once.

Preserve reevaluation when selecting a different interpreter genuinely requires it, since a cpanfile is executable Perl.

**Payoff.** Fixes the path and interpreter discrepancies, removes the need to reset process-global command state in tests, and lets native commands be tested without constructing Carmel command lines.

**Order.** Add native subdirectory tests for relative custom cpanfiles, unpinned Perl selection and relative source arguments. Introduce explicit paths first, migrate the runner next, then native install settings and reporting. Keep running the Carmel and Carton suites throughout.

---

## What I'd leave alone

- **The unique staging lib.** `store::fix_staging_paths` has a concrete need for it. Its existence isn't evidence of unnecessary installation work.
- **The version and requirements implementations.** The repeated parsing is aesthetically unsatisfying, but the differential coverage and Perl-specific normalization rules make a broad representation change expensive. I'd require either a demonstrated correctness benefit or measurements.
- **The parallel scheduler.** The current make permit acquisition order addresses the previous deadlock. A different scheduler would need substantially stronger evidence than function length.
- **The embedded Perl implementations.** The cpanfile shim, Parse::PMFile and ExtUtils::Install integrations each preserve behavior that would be expensive to reproduce faithfully.

## How I'd land the changes

I'd keep each numbered change independently mergeable, with its regression tests in the same change. After each, run the affected fixtures and `cargo test`. Before merging changes to shared resolution, storage or execution, run all four suites through `xt/bin/prove`, which already includes Carton.

For the hot paths, I'd retain the existing cold-store, warm-store and rollout benchmarks. Compare identical Perl versions, mirrors, archive caches and job counts, and check both wall time and `CARAVAN_STATS` counters. None of the architectural changes above depends on an assumed improvement in ordinary cold-install performance.

## The three I'd do first

1. **Recoverable cpanfile edits.** A failed read can destroy the user's original dependency declaration. The fix is small and independent.
2. **Safe rollout replacement.** The current validation depends on which command called the replacement function. Moving the guarantee to the operation itself protects every caller.
3. **One validated integrity lock.** The sidecar is a central reproducibility guarantee. Making its failure modes explicit also simplifies the installation and snapshot-writing paths.

All three address failures that can leave persistent damage after the process exits. They can land before any deeper restructuring of `carmel.rs` or `engine.rs`.
