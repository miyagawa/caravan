# The image ci/run-remote runs CI in: what .github/workflows/ci.yml gets from
# ubuntu-latest, dtolnay/rust-toolchain and shogo82148/actions-setup-perl.
# ci/run-remote tags it by this file's hash and rebuilds it when the file changes.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive LANG=C.UTF-8 LC_ALL=C.UTF-8

# libdb-dev: DB_File, as in ci.yml. The rest is what the GitHub runner image has and the
# suites use: a C toolchain for XS dists, perl, git, curl, the archive tools, zstd for
# the setup-perl tarballs.
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential pkg-config perl git curl ca-certificates libdb-dev \
      zstd xz-utils bzip2 unzip patch make locales tzdata \
 && rm -rf /var/lib/apt/lists/*

# The perls actions-setup-perl installs, from the same tarballs (src/versions/perl.json),
# at the prefix they're built for. 5.42 is the test job's perl, 5.24 the perls job's.
RUN set -e; \
    get() { \
      v=$1 sum=$2; \
      curl -fsSL --retry 3 -o /tmp/perl.tar.zstd \
        "https://github.com/shogo82148/build-perl/releases/download/perl-$v-20261021155015/perl-$v-linux-x64.tar.zstd"; \
      echo "$sum  /tmp/perl.tar.zstd" | sha256sum -c -; \
      mkdir -p "/opt/hostedtoolcache/perl/$v/x64"; \
      zstd -dc --long=30 /tmp/perl.tar.zstd | tar -xf - -C "/opt/hostedtoolcache/perl/$v/x64"; \
      rm /tmp/perl.tar.zstd; \
      "/opt/hostedtoolcache/perl/$v/x64/bin/perl" -v >/dev/null; \
    }; \
    get 5.42.2 527eda904e0580325cfd84397fd551acb322009ee7ce083d52f0a49f1c241a86; \
    get 5.24.4 81be755facce3c145fe284046c8d8eb830887e53467e872d73d94cbd2043821d

# actions-setup-perl puts its own fatpacked cpanm on PATH; tests/bin/setup-deps uses it
RUN mkdir -p /opt/setup-perl/bin \
 && curl -fsSL --retry 3 -o /opt/setup-perl/bin/cpanm \
      https://raw.githubusercontent.com/shogo82148/actions-setup-perl/v1.44.6/bin/cpanm \
 && echo "3651b50bebecfe476ae489c7be266b43138167950edc50c54427398e4f29db2a  /opt/setup-perl/bin/cpanm" | sha256sum -c - \
 && chmod 755 /opt/setup-perl/bin/cpanm

# A non-root user, like the runner's: some tests check permissions, which root ignores.
# ubuntu:24.04 ships a uid-1000 "ubuntu" user; replace it.
RUN userdel -r ubuntu 2>/dev/null || true; \
    useradd -m -u 1000 -s /bin/bash ci \
 && mkdir -p /cache && chown ci:ci /cache
USER ci
WORKDIR /home/ci

RUN curl -fsSL --retry 3 https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain stable --component clippy \
 && mkdir -p /home/ci/.cargo/registry /home/ci/.cargo/git

# carmel's diff test commits to a git repo. On the runner git makes up an identity from
# the host's domain name; a container's hostname has none, so give it one.
RUN git config --global user.name "caravan CI" \
 && git config --global user.email ci@caravan-ci.invalid
ENV PATH=/home/ci/.cargo/bin:/opt/setup-perl/bin:$PATH
