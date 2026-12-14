# syntax=docker/dockerfile:1.7

# Packages a Linux release archive (scripts/package-release.sh) extracted into
# .build/release/graphit-linux-amd64; Graphit itself is not compiled here. The archive
# bundles libstdc++, OpenSSL and llama.cpp in graphit-runtime/lib, so the base supplies glibc,
# CA certificates, Git and the Docker CLI (SCIP when the host's Docker socket is mounted, see
# docs/guides/indexing-workers.md#scip) and the Vulkan loader for a GPU passed in with its driver.
# Debian 13 (trixie, glibc 2.41) runs releases built on Ubuntu 22.04 (CI, glibc 2.35) and in the
# docker/vulkan container (glibc 2.39). Its Git (2.47) is older than the 2.54 that native Git
# hooks need, so Git is built from the upstream release.
ARG BASE_IMAGE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

FROM ${BASE_IMAGE} AS git
ARG GIT_VERSION=2.56.1
ADD --checksum=sha256:f0b0bf89264b9bd2e1c640363e7529643989da76281600473c50745cd34a607f \
    https://www.kernel.org/pub/software/scm/git/git-${GIT_VERSION}.tar.xz /tmp/git.tar.xz
RUN <<'EOF' sh -eu
apt-get update
apt-get install -y --no-install-recommends gcc libc6-dev make xz-utils \
  libcurl4-openssl-dev libexpat1-dev zlib1g-dev
mkdir /tmp/git && tar -xJf /tmp/git.tar.xz -C /tmp/git --strip-components=1
cd /tmp/git
make -j"$(nproc)" prefix=/usr/local NO_RUST=1 NO_TCLTK=1 NO_GETTEXT=1 NO_PERL=1 NO_PYTHON=1 \
  INSTALL_SYMLINKS=1 DESTDIR=/out install
EOF

FROM ${BASE_IMAGE}
RUN <<'EOF' sh -eu
apt-get update
apt-get install -y --no-install-recommends ca-certificates docker-cli libcurl4t64 libexpat1 \
  libvulkan1 openssh-client tzdata
rm -rf /var/lib/apt/lists/*
groupadd --gid 10001 graphit
useradd --uid 10001 --gid graphit --create-home --shell /bin/bash graphit
install -d -m 0700 -o graphit -g graphit /home/graphit/.graphit
install -d -m 0755 -o graphit -g graphit /workspace
mkdir -p /docker-entrypoint.d
EOF

COPY --from=git /out/usr/local/ /usr/local/
# The complete release: executables next to graphit-runtime/.
COPY .build/release/graphit-linux-amd64/ /usr/local/bin/
COPY --chmod=0755 scripts/graphit-entrypoint.sh /usr/local/bin/graphit-entrypoint

ENV HOME=/home/graphit \
    GRAPHIT_GLOBAL_DIR=/home/graphit/.graphit \
    GRAPHIT_ENTRYPOINT_HOOKS_DIR=/docker-entrypoint.d \
    GRAPHIT_AGENT=codex \
    GRAPHIT_MCP__HOST=0.0.0.0 \
    GRAPHIT_MCP__PORT=8081 \
    GRAPHIT_UI__PORT=8080 \
    GRAPHIT_MODULES__AGENT=false \
    GRAPHIT_MODULES__DREAM=false \
    GRAPHIT_MODULES__DAEMON_UI=true

USER graphit
WORKDIR /workspace
VOLUME ["/home/graphit/.graphit"]
# 8080: web UI; 8081: MCP and the CLI. Both answer /healthz and /readyz.
EXPOSE 8080 8081
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD graphit --non-interactive daemon status >/dev/null
ENTRYPOINT ["/usr/local/bin/graphit-entrypoint"]
