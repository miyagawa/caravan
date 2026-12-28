# ci/run-remote

`ci/run-remote` runs the checks in `.github/workflows/ci.yml` for one commit on a Linux
host over ssh, in a fresh Docker container per run.

```sh
ci/run-remote HEAD                       # or any commit; log under target/ci/<sha>-<time>/
ci/run-remote -o /some/dir master        # save the log elsewhere
ci/run-remote -r HEAD                    # rebuild the image first (new Rust stable)
CARAVAN_GITHUB_TOKEN=... ci/run-remote HEAD # pass a GitHub token to the tests, as CI does
```

A run sends `git archive <commit>` to the host and runs, in order: `cargo build
--release`, `cargo clippy --release -- -D warnings`, `cargo test --release`,
`tests/bin/build-scratch-perl`, the five suites (`tests/bin/prove <suite> -- -j4 -r t`) on
perl 5.42, then the carmel, cpm and Caravan suites on perl 5.24 with the same build (the
`perls` job; its `latest` perl isn't run). Every step prints `=== PASS <step>` or
`=== FAIL <step>`. A failed build stops the run; any other failure doesn't. The output
directory gets `ci.log`, `summary.txt` (status and seconds per step) and, when something
failed, `build-logs.tar`. The exit status is 0 only when every step passed.

The image comes from `ci/Dockerfile` (Ubuntu 24.04, the perls and cpanm that
actions-setup-perl installs, rustup stable with clippy) and is tagged by the file's hash,
so a change to it rebuilds the image on the next run. Each run gets a new container and
a new `target/`; only the cargo registry (volume `caravan-ci-cargo-registry`) and
`tests/.deps` and the CPAN download cache (volume `caravan-ci-cache`) carry over, as
ci.yml's caches do. Runs on one host take turns (a lock on the host).

## Configuration

- `~/.config/caravan-ci/host`: the host, as `USER@ADDRESS` or `ADDRESS` (user `ci`).
- `~/.ssh/caravan_ci`: the ssh key for that user.

## The host

Any Linux machine with Docker and about 8 GB of memory. The user that runs the
containers needs uid 1000, the image's user, and membership in the docker group. On
Ubuntu, as root:

```sh
apt-get install -y docker.io
useradd -m -u 1000 -s /bin/bash -G docker ci
install -d -m 700 -o ci -g ci /home/ci/.ssh
# then put the public half of ~/.ssh/caravan_ci in /home/ci/.ssh/authorized_keys
```
