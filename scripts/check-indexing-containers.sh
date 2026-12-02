#!/usr/bin/env bash
# End-to-end check of Broker-coordinated repository indexing, on one machine:
#
# - containers built from the repositories' pinned debian:trixie-slim base: an OpenSSH Git
#   server (gt-idx-sshd), an HTTPS Git server (gt-idx-https: Apache and git-http-backend, with
#   Basic auth and a scratch CA) and MinIO (gt-idx-minio, built from source: the official image
#   cannot be pulled anonymously anymore);
# - a Graphit Broker and a Graphit Code worker as local processes;
# - a fake GitLab API on loopback, so the Broker manages the webhook itself;
# - the walk: register (webhook created through the API), probe, confirm, index two branches,
#   branch/default, GitLab-signed pushes, retention, a reset that only moves `latest`, a deleted
#   branch that is retired, secret rotation with its grace window, payload collection after the
#   grace, worker health and host routing; an HTTPS repository with a same-host submodule (and
#   one on another host, skipped) as a partial clone; optionally a SCIP repository that waits
#   for a sandboxed worker and is then indexed in a rootless Docker daemon; and a deletion that
#   retires every branch before the repository goes.
#
# Usage:
#   BROKER_BIN=/path/to/graphit-broker GRAPHIT_BIN=/path/to/graphit \
#     scripts/check-indexing-containers.sh
# Optional:
#   WORK=<dir>         scratch directory (default: a new mktemp directory, removed on success)
#   MINIO_BIN, MC_BIN  prebuilt MinIO and mc (same release as docker/server/compose.yaml); without
#                      them the image builds both with the pinned Go toolchain image
#   EMBEDDINGS_BUNDLE  a gguf-embeddinggemma2 bundle directory (with model.json): the Broker then
#                      serves embeddings, as index jobs embed Knowledge and AST through it;
#                      without it the Broker embeds through a fake OpenAI-compatible upstream
#                      on loopback (deterministic vectors)
#   SCIP_DOCKER_HOST   a rootless Docker daemon (DOCKER_HOST form) holding the image
#   SCIP_IMAGES        `<SCIP_IMAGES>-go:<SCIP_VERSION>`, a Graphit SCIP Go image built from
#   SCIP_VERSION       graphit-scip (with GRAPHIT_SCIP_WORKSPACE=copy); all three run the SCIP part
#   KEEP=1             keep the containers, images, processes and WORK for inspection
#
# Only containers and images named gt-idx-* are created and removed. Ports (loopback only):
# sshd 29422, HTTPS Git 29443, MinIO 9795, Broker 8795, fake provider API 8797.
set -euo pipefail

BASE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
GO=golang:1.25-trixie@sha256:2c4c60ef415fbfa5e90300722293bef36c5e63fae17570ce18f580af933dbd73
MINIO_PKG=github.com/minio/minio@v0.0.0-20251015172955-9e49d5e7a648
MC_PKG=github.com/minio/mc@v0.0.0-20250313080218-cf909e1063a9
SSH_PORT=29422 HTTPS_PORT=29443 MINIO_PORT=9795 BROKER_PORT=8795 API_PORT=8797 EMBED_PORT=8798
BROKER=http://127.0.0.1:$BROKER_PORT
: "${BROKER_BIN:?set BROKER_BIN to a graphit-broker binary}"
: "${GRAPHIT_BIN:?set GRAPHIT_BIN to a graphit binary}"
BROKER_BIN=$(readlink -f "$BROKER_BIN") GRAPHIT_BIN=$(readlink -f "$GRAPHIT_BIN")
WORK=${WORK:-$(mktemp -d "${TMPDIR:-/tmp}/gt-idx.XXXXXX")}
mkdir -p "$WORK" && WORK=$(readlink -f "$WORK")
RUN_ID=gt-idx-$$
# /proc/<pid>/comm holds at most 15 characters of the executable's name.
GRAPHIT_NAME=$(basename "$GRAPHIT_BIN" | cut -c1-15) BROKER_NAME=$(basename "$BROKER_BIN" | cut -c1-15)

say() { printf '\n== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# ---- cleanup: only what this run created ----
stop_ours() {
  # Processes started from WORK (Broker, worker, job daemons, fake API): their command line
  # names WORK, or their environment carries this run's marker. A worker finishing a job
  # ignores the first signal, so a second pass kills what is left.
  local pid signal=${1:-TERM}
  for pid in $(ls /proc | grep -E '^[0-9]+$'); do
    [ "$pid" = "$$" ] && continue
    if { tr '\0' ' ' < "/proc/$pid/cmdline"; } 2>/dev/null | grep -qF "$WORK/" \
      || { tr '\0' '\n' < "/proc/$pid/environ"; } 2>/dev/null | grep -qx "GT_IDX_RUN=$RUN_ID"; then
      case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
        "$GRAPHIT_NAME"|"$BROKER_NAME"|graphit|python3|sleep) kill -s "$signal" "$pid" 2>/dev/null || true ;;
      esac
    fi
  done
}
cleanup() {
  local status=$?
  if [ "${KEEP:-}" = 1 ]; then
    echo "KEEP=1: leaving containers gt-idx-*, processes and $WORK"
    return
  fi
  stop_ours TERM
  sleep 3
  stop_ours KILL
  docker rm -f gt-idx-sshd gt-idx-https gt-idx-minio >/dev/null 2>&1 || true
  docker rmi gt-idx-sshd:check gt-idx-https:check gt-idx-minio:check >/dev/null 2>&1 || true
  if [ "$status" = 0 ]; then rm -rf "$WORK"; else echo "logs kept in $WORK"; fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT

# Every process this script starts gets a scratch HOME, no session bus and the run marker.
export HOME=$WORK/home DBUS_SESSION_BUS_ADDRESS=unix:path=$WORK/no-bus GT_IDX_RUN=$RUN_ID
unset GRAPHIT_GLOBAL_DIR XDG_RUNTIME_DIR SSH_AUTH_SOCK
mkdir -p "$HOME" "$WORK/srv/git" "$WORK/srv/https" "$WORK/keys" "$WORK/build/sshd" \
  "$WORK/build/https" "$WORK/build/minio"

# ---- images ----
say "build gt-idx-sshd, gt-idx-https and gt-idx-minio from $BASE"
cat > "$WORK/build/sshd/Dockerfile" <<EOF
FROM $BASE
ARG GIT_UID=1000
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server git \\
 && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_* && mkdir -p /run/sshd
RUN useradd -M -d /srv/git -u "\$GIT_UID" -s /usr/bin/git-shell git && usermod -p '*' git
RUN printf '%s\n' 'Port 22' 'HostKey /etc/ssh/keys/host' 'PermitRootLogin no' \\
  'PasswordAuthentication no' 'KbdInteractiveAuthentication no' \\
  'AuthorizedKeysFile /etc/ssh/authorized/%u' 'AllowUsers git' 'UsePAM no' \\
  'AllowTcpForwarding no' 'X11Forwarding no' 'PermitTTY no' > /etc/ssh/sshd_config
CMD ["/usr/sbin/sshd", "-D", "-e"]
EOF
docker build -q -t gt-idx-sshd:check --build-arg GIT_UID="$(id -u)" "$WORK/build/sshd" >/dev/null
# HTTPS: git-http-backend behind Apache with TLS and Basic auth; repositories allow partial
# fetches. The certificate, its key and the password file are mounted at run time.
cat > "$WORK/build/https/Dockerfile" <<EOF
FROM $BASE
RUN apt-get update && apt-get install -y --no-install-recommends apache2 git \\
 && rm -rf /var/lib/apt/lists/* && a2enmod -q cgi ssl auth_basic authn_file alias env \\
 && a2dissite -q 000-default && sed -i 's/^Listen 80\$//' /etc/apache2/ports.conf \\
 && printf '%s\\n' '[safe]' '	directory = *' '[uploadpack]' '	allowFilter = true' \\
   '	allowAnySHA1InWant = true' > /etc/gitconfig
COPY git.conf /etc/apache2/sites-enabled/git.conf
CMD ["apache2ctl", "-D", "FOREGROUND"]
EOF
cat > "$WORK/build/https/git.conf" <<'EOF'
ServerName 127.0.0.1
Listen 8443
<VirtualHost *:8443>
  SSLEngine on
  SSLCertificateFile /etc/gt/server.pem
  SSLCertificateKeyFile /etc/gt/server.key
  SetEnv GIT_PROJECT_ROOT /srv/git
  SetEnv GIT_HTTP_EXPORT_ALL 1
  ScriptAlias /git/ /usr/lib/git-core/git-http-backend/
  <Location /git/>
    AuthType Basic
    AuthName git
    AuthUserFile /etc/gt/htpasswd
    Require valid-user
  </Location>
</VirtualHost>
EOF
docker build -q -t gt-idx-https:check "$WORK/build/https" >/dev/null
if [ -n "${MINIO_BIN:-}" ] && [ -n "${MC_BIN:-}" ]; then
  cp "$MINIO_BIN" "$MC_BIN" "$WORK/build/minio/"
  cat > "$WORK/build/minio/Dockerfile" <<EOF
FROM $BASE
COPY minio mc /usr/local/bin/
RUN install -d -o 10001 -g 10001 /data
ENV HOME=/tmp
USER 10001:10001
ENTRYPOINT ["minio"]
EOF
else
  cat > "$WORK/build/minio/Dockerfile" <<EOF
FROM $GO AS build
RUN GOTOOLCHAIN=local go install $MINIO_PKG && GOTOOLCHAIN=local go install $MC_PKG
FROM $BASE
COPY --from=build /go/bin/minio /go/bin/mc /usr/local/bin/
RUN install -d -o 10001 -g 10001 /data
ENV HOME=/tmp
USER 10001:10001
ENTRYPOINT ["minio"]
EOF
fi
docker build -q -t gt-idx-minio:check "$WORK/build/minio" >/dev/null

# ---- keys and the Git server ----
say "scratch keys, a Git repository served over SSH"
ssh-keygen -q -t ed25519 -N '' -C gt-idx-host -f "$WORK/keys/host"
ssh-keygen -q -t ed25519 -N '' -C gt-idx-worker -f "$WORK/keys/worker"
mkdir -p "$WORK/authorized" && cp "$WORK/keys/worker.pub" "$WORK/authorized/git"
chmod 0644 "$WORK/keys/host" "$WORK/authorized/git"   # read by sshd inside the container
printf '[127.0.0.1]:%s %s\n' "$SSH_PORT" "$(cut -d' ' -f1,2 "$WORK/keys/host.pub")" > "$WORK/keys/known_hosts"

PROJECT=01KCHECK0000000000000000P1
g() { git -c user.name=t -c user.email=t@example.invalid -c init.defaultBranch=main "$@"; }
SRC=$WORK/src
g init -q "$SRC"
mkdir -p "$SRC/.graphit" "$SRC/docs" "$SRC/src"
# The marker names a SCIP image and a hook: a job must ignore both.
cat > "$SRC/.graphit/project.json" <<EOF
{"id":"$PROJECT","name":"demo","ephemeral":false,
 "settings":{"ast.scip.parsers":".rs=gt-idx-must-not-run/scip:1","knowledge.docs_dir":"docs"},
 "githooks":{"pre-commit":["sh -c 'touch /tmp/gt-idx-hook-ran'"]}}
EOF
printf '# Demo\n\nThe demo service.\n' > "$SRC/README.md"
printf '# Guide\n\nHow the demo works.\n' > "$SRC/docs/guide.md"
printf 'pub fn greet() -> &%sstatic str {\n    "hello"\n}\n' "'" > "$SRC/src/lib.rs"
g -C "$SRC" add -A && g -C "$SRC" commit -qm A
A=$(git -C "$SRC" rev-parse HEAD)
g -C "$SRC" checkout -qb feature/x
# A feature branch whose marker names the project differently must not rename it.
sed -i 's/"name":"demo"/"name":"renamed-by-feature"/' "$SRC/.graphit/project.json"
printf 'pub fn feature() {}\n' > "$SRC/src/feature.rs"
g -C "$SRC" add -A && g -C "$SRC" commit -qm feature
X=$(git -C "$SRC" rev-parse HEAD)
g -C "$SRC" checkout -q main
git clone -q --bare "$SRC" "$WORK/srv/git/demo.git"
g -C "$SRC" remote add origin "$WORK/srv/git/demo.git"

docker run -d --name gt-idx-sshd -p 127.0.0.1:$SSH_PORT:22 \
  -v "$WORK/keys/host:/etc/ssh/keys/host:ro" -v "$WORK/authorized:/etc/ssh/authorized:ro" \
  -v "$WORK/srv/git:/srv/git" gt-idx-sshd:check >/dev/null

say "an HTTPS Git server with a scratch CA: an app with a same-host submodule and a foreign one"
TLS=$WORK/tls && mkdir -p "$TLS"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=gt-idx-ca -keyout "$TLS/ca.key" \
  -out "$TLS/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=127.0.0.1 -keyout "$TLS/server.key" \
  -out "$TLS/server.csr" 2>/dev/null
printf 'subjectAltName=IP:127.0.0.1\n' > "$TLS/san"
openssl x509 -req -in "$TLS/server.csr" -CA "$TLS/ca.pem" -CAkey "$TLS/ca.key" -CAcreateserial \
  -days 2 -extfile "$TLS/san" -out "$TLS/server.pem" 2>/dev/null
GIT_TOKEN=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
printf 'x-access-token:%s\n' "$(openssl passwd -apr1 "$GIT_TOKEN")" > "$TLS/htpasswd"
chmod 0644 "$TLS/server.key" "$TLS/htpasswd"   # read by Apache inside the container
LIB=$WORK/lib && g init -q "$LIB"
printf 'pub fn gt_submodule_marker() -> u32 {\n    7\n}\n' > "$LIB/lib.rs"
printf '# Lib\n\nThe vendored library.\n' > "$LIB/README.md"
g -C "$LIB" add -A && g -C "$LIB" commit -qm lib
LIB_SHA=$(git -C "$LIB" rev-parse HEAD)
APP=$WORK/app && g init -q "$APP" && mkdir -p "$APP/.graphit" "$APP/docs"
APP_PROJECT=01KCHECK0000000000000000P2
printf '{"id":"%s","name":"app","ephemeral":false,"settings":{"knowledge.docs_dir":"docs"}}\n' \
  "$APP_PROJECT" > "$APP/.graphit/project.json"
printf '# App\n' > "$APP/README.md"; printf '# Use\n\nHow to use the app.\n' > "$APP/docs/use.md"
printf 'pub fn app() {}\n' > "$APP/app.rs"
g -C "$APP" update-index --add --cacheinfo "160000,$LIB_SHA,vendor/lib"
g -C "$APP" update-index --add --cacheinfo "160000,$LIB_SHA,ext"
printf '[submodule "lib"]\n\tpath = vendor/lib\n\turl = ../lib.git\n[submodule "ext"]\n\tpath = ext\n\turl = https://elsewhere.invalid/x.git\n' \
  > "$APP/.gitmodules"
g -C "$APP" add -A && g -C "$APP" commit -qm app
APP_SHA=$(git -C "$APP" rev-parse HEAD)
git clone -q --bare "$LIB" "$WORK/srv/https/lib.git"
git clone -q --bare "$APP" "$WORK/srv/https/app.git"
chmod -R a+rX "$WORK/srv/https"
docker run -d --name gt-idx-https -p 127.0.0.1:$HTTPS_PORT:8443 \
  -v "$TLS/server.pem:/etc/gt/server.pem:ro" -v "$TLS/server.key:/etc/gt/server.key:ro" \
  -v "$TLS/htpasswd:/etc/gt/htpasswd:ro" -v "$WORK/srv/https:/srv/git:ro" gt-idx-https:check >/dev/null

# ---- MinIO ----
say "MinIO with the Hub bucket and an STS caller"
MINIO_PW=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
CALLER_SECRET=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
docker run -d --name gt-idx-minio -p 127.0.0.1:$MINIO_PORT:9000 \
  -e MINIO_ROOT_USER=gtroot -e MINIO_ROOT_PASSWORD="$MINIO_PW" -e MINIO_BROWSER=off \
  gt-idx-minio:check server /data --address :9000 >/dev/null
mc() { docker exec gt-idx-minio mc --config-dir /tmp/mc "$@"; }
for _ in $(seq 60); do mc alias set gt http://127.0.0.1:9000 gtroot "$MINIO_PW" >/dev/null 2>&1 && break; sleep 1; done
mc mb -q gt/graphit-hub >/dev/null
docker exec -i gt-idx-minio sh -c 'cat > /tmp/policy.json' <<'EOF'
{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:*"],"Resource":["arn:aws:s3:::graphit-hub","arn:aws:s3:::graphit-hub/*"]}]}
EOF
mc admin policy create gt hub /tmp/policy.json >/dev/null
mc admin user add gt gtcaller "$CALLER_SECRET" >/dev/null
mc admin policy attach gt hub --user gtcaller >/dev/null

# ---- a fake GitLab API ----
say "fake GitLab API on 127.0.0.1:$API_PORT"
cat > "$WORK/fake_api.py" <<'EOF'
import http.server, json, sys
log = sys.argv[1]
count = 0
class Handler(http.server.BaseHTTPRequestHandler):
    def record(self):
        size = int(self.headers.get('Content-Length') or 0)
        body = self.rfile.read(size) if size else b''
        with open(log, 'a') as f:
            f.write(json.dumps({'method': self.command, 'path': self.path,
                'token': self.headers.get('PRIVATE-TOKEN'),
                'body': json.loads(body) if body else None}) + '\n')
    def do_POST(self):
        global count
        self.record(); count += 1
        out = json.dumps({'id': count}).encode()
        self.send_response(201); self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(out))); self.end_headers(); self.wfile.write(out)
    def do_DELETE(self):
        self.record(); self.send_response(204); self.end_headers()
    def log_message(self, *args): pass
http.server.HTTPServer(('127.0.0.1', int(sys.argv[2])), Handler).serve_forever()
EOF
python3 -I "$WORK/fake_api.py" "$WORK/api.log" "$API_PORT" > "$WORK/fake_api.out" 2>&1 &
if [ -z "${EMBEDDINGS_BUNDLE:-}" ]; then
  say "fake OpenAI-compatible embeddings on 127.0.0.1:$EMBED_PORT"
  cat > "$WORK/fake_embeddings.py" <<'EOF'
import hashlib, http.server, json, math, sys
DIM = 768
def vector(text):
    seed = hashlib.sha256(text.encode()).digest()
    raw = [((seed[i % 32] ^ (i * 31)) % 255) / 127.0 - 1.0 for i in range(DIM)]
    norm = math.sqrt(sum(v * v for v in raw)) or 1.0
    return [v / norm for v in raw]
class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('Content-Length') or 0)) or b'{}')
        texts = body.get('input') or []
        texts = [texts] if isinstance(texts, str) else texts
        out = json.dumps({'object': 'list', 'model': body.get('model', 'fake'),
            'data': [{'object': 'embedding', 'index': i, 'embedding': vector(t)} for i, t in enumerate(texts)],
            'usage': {'prompt_tokens': 0, 'total_tokens': 0}}).encode()
        self.send_response(200); self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(out))); self.end_headers(); self.wfile.write(out)
    def log_message(self, *args): pass
http.server.ThreadingHTTPServer(('127.0.0.1', int(sys.argv[1])), Handler).serve_forever()
EOF
  python3 -I "$WORK/fake_embeddings.py" "$EMBED_PORT" > "$WORK/fake_embeddings.out" 2>&1 &
fi

# ---- the Broker ----
say "Broker on $BROKER"
mkdir -p "$WORK/broker"
openssl genpkey -algorithm ed25519 -outform DER -out "$WORK/broker/signing.pk8" 2>/dev/null
cat > "$WORK/broker/config.yaml" <<EOF
server: {address: 127.0.0.1:$BROKER_PORT, public_url: $BROKER, shutdown_timeout: 3s}
database: {backend: sqlite, path: $WORK/broker/broker.db, startup_timeout: 10s, operation_timeout: 5s, shutdown_timeout: 3s}
auth:
  audience: storage-api
  kid: gt-key
  pkcs8_file: $WORK/broker/signing.pk8
  pepper: gt-idx-check-only-pepper-0123456789abcdef
  local: {login: {enabled: true}, mfa: {required: false}}
administration: {enabled: true, request_timeout: 5s, response_json_bytes: 1048576, cookie_secure: false, cookie: {enabled: true}}
storage:
  routes:
    primary:
      bucket: graphit-hub
      base_prefix: graphit
      role_arn: arn:aws:iam::123456789012:role/check
      endpoint: http://127.0.0.1:$MINIO_PORT
      sts_endpoint: http://127.0.0.1:$MINIO_PORT
      access_key_id: gtcaller
      secret_access_key: $CALLER_SECRET
      allow_loopback_http: true
      conditional_delete: true
indexing:
  allowed_hosts: [127.0.0.1]
  lease_ttl: 30s
  retain_snapshots: 2
  payload_grace: 20s
  webhook: {debounce: 1s, min_scan_interval: 2s, rotation_grace: 10m}
$(if [ -n "${EMBEDDINGS_BUNDLE:-}" ]; then cat <<EMB
services:
  embeddings:
    enabled: true
    max_batch: 16
    request_timeout: 45s
    required_scopes: []
    request_body_bytes: 2097152
    response_body_bytes: 1048576
    dimensions: 768
    max_input_bytes: 1048576
    vector_json_bytes: 1048576
    metadata_bytes: 65536
    upstream:
      protocol: gguf-embeddinggemma2
      model: embeddinggemma2
      directory: $EMBEDDINGS_BUNDLE
      manifest_file: $EMBEDDINGS_BUNDLE/model.json
      max_artifact_bytes: 1200000000
      threads: 4
      queue_capacity: 8
      idle_timeout_seconds: 300
      device: cpu
      device_id: 0
      manifest_limits: {max_manifest_bytes: 1048576, max_artifacts: 32, max_role_bytes: 128, max_relative_path_bytes: 4096, max_id_bytes: 256, max_revision_bytes: 256, max_dimension: 65536, max_tokens: 8192}
EMB
else cat <<EMB
services:
  embeddings:
    enabled: true
    max_batch: 16
    request_timeout: 45s
    required_scopes: []
    request_body_bytes: 2097152
    response_body_bytes: 4194304
    dimensions: 768
    max_input_bytes: 1048576
    vector_json_bytes: 1048576
    metadata_bytes: 65536
    upstream:
      protocol: OpenAI-compatible
      model: gt-fake
      model_revision: gt-fake-r1
      recipe: retrieval-v1
      url: http://127.0.0.1:$EMBED_PORT/embeddings
      transport: {request_body_bytes: 4194304, response_body_bytes: 16777216, url_bytes: 2048, header_bytes: 8192, header_count: 32, max_in_flight: 4, max_idle_per_host: 2, idle_timeout: 30s, max_certificates: 8, max_certificate_bytes: 65536, allow_loopback_http: true}
EMB
fi)
oidc:
  enabled: true
  cli_client_id: graphit-cli
  cli_redirect_path: /oauth/callback
  accepted_resources: [$BROKER/v1]
  dynamic_registration: true
  json_bytes: 8192
  parameter_bytes: 8192
  request_timeout: 10s
  access_ttl: 1h
EOF
ADMIN_PW=$(od -An -N18 -tx1 /dev/urandom | tr -d ' \n')
printf '%s\n' "$ADMIN_PW" > "$WORK/broker/admin-password"
chmod 0600 "$WORK/broker/admin-password"
"$BROKER_BIN" --config "$WORK/broker/config.yaml" bootstrap-admin < "$WORK/broker/admin-password" >/dev/null
"$BROKER_BIN" --config "$WORK/broker/config.yaml" serve > "$WORK/broker.log" 2>&1 &
for _ in $(seq 60); do curl -fs "$BROKER/healthz" >/dev/null 2>&1 && break; sleep 0.5; done

# The admin API client: signs in once (changing the first password), then keeps the cookie.
cat > "$WORK/admin.py" <<'EOF'
import json, os, sys, urllib.request, urllib.error, http.cookiejar
work, method, path = sys.argv[1:4]
body = json.loads(sys.argv[4]) if len(sys.argv) > 4 else None
base = 'http://127.0.0.1:' + os.environ['BROKER_PORT']
jar = http.cookiejar.MozillaCookieJar(os.path.join(work, 'broker', 'cookies'))
if os.path.exists(jar.filename): jar.load(ignore_discard=True, ignore_expires=True)
op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))
def call(m, p, data=None, hdr={}):
    r = urllib.request.Request(base + p, method=m, data=None if data is None else json.dumps(data).encode(),
                               headers={'Content-Type': 'application/json', **hdr})
    try:
        with op.open(r) as resp:
            raw = resp.read(); return resp.status, json.loads(raw) if raw else None
    except urllib.error.HTTPError as e:
        raw = e.read(); return e.code, json.loads(raw) if raw else None
st, sess = call('GET', '/admin/api/v1/session')
if st != 200:
    pw = open(os.path.join(work, 'broker', 'admin-password')).read().strip()
    st, r = call('POST', '/admin/auth/local', {'username': 'admin', 'password': pw})
    if isinstance(r, dict) and r.get('status') == 'password-change':
        new = os.urandom(18).hex()
        st, r = call('POST', '/admin/auth/local/continue', {'challenge_token': r['challenge_token'], 'new_password': new})
        open(os.path.join(work, 'broker', 'admin-password'), 'w').write(new)
    st, sess = call('GET', '/admin/api/v1/session')
    if st != 200: sys.exit('admin sign-in failed: %s %s' % (st, r))
    jar.save(ignore_discard=True, ignore_expires=True)
st, r = call(method, path, body, {'X-CSRF-Token': sess['csrf_token']} if method != 'GET' else {})
print(json.dumps({'status': st, 'body': r}))
EOF
export BROKER_PORT
admin() { python3 -I "$WORK/admin.py" "$WORK" "$@"; }
# `jq`-free field access: field 'body.repository.id' of the last admin answer.
field() { python3 -I -c 'import json,sys
v=json.loads(sys.stdin.read())
for k in sys.argv[1].split("."):
    v=v[int(k)] if isinstance(v,list) else v.get(k) if isinstance(v,dict) else None
print(v if not isinstance(v,(dict,list)) else json.dumps(v))' "$1"; }
expect() { [ "$1" = "$2" ] || fail "$3: expected '$2', got '$1'"; }

say "worker identity with indexing:work"
admin POST /admin/api/v1/local-users '{"username":"graphit-worker-1","subject":"graphit-worker-1","kind":"service","name":"Worker","email":"","organization":"","teams":[],"roles":[],"enabled":true,"password_change_required":false}' > "$WORK/out"
expect "$(field status < "$WORK/out")" 201 "create the worker identity"
admin POST /admin/api/v1/local-users/graphit-worker-1/credentials '{"scopes":[],"expires_in":86400}' > "$WORK/out"
mkdir -p "$WORK/worker"
field body.token < "$WORK/out" > "$WORK/worker/credential"
admin POST /admin/api/v1/grants '{"id":"workers","name":"Workers","access":"subject","principal":"local|graphit-worker-1","capabilities":["indexing:work"],"projects":["*"],"s3_operations":[]}' > "$WORK/out"
expect "$(field status < "$WORK/out")" 201 "grant indexing:work"

# ---- the worker ----
say "worker (graphit daemon --worker) signed in with its service credential, its own key and strict known_hosts"
cp "$WORK/keys/worker" "$WORK/keys/known_hosts" "$WORK/worker/"
chmod 0600 "$WORK/worker/worker" "$WORK/worker/credential"
export GRAPHIT_GLOBAL_DIR=$WORK/worker/install
graphit() { "$GRAPHIT_BIN" --non-interactive "$@"; }
# The worker signs in to the Broker with its service credential, like a shared server.
graphit provider add company --type broker --broker-endpoint "$BROKER" >/dev/null
graphit login --provider company --profile company --service-credential-file "$WORK/worker/credential" >/dev/null
graphit config set --global indexing.ssh.key_file "$WORK/worker/worker" >/dev/null
graphit config set --global indexing.ssh.known_hosts_file "$WORK/worker/known_hosts" >/dev/null
graphit config set --global indexing.allowed_hosts '["127.0.0.1"]' >/dev/null
# HTTPS: the token goes only to the HTTPS Git server, which the scratch CA signs.
printf %s "$GIT_TOKEN" > "$WORK/worker/git-token" && chmod 0600 "$WORK/worker/git-token"
graphit config set --global indexing.https.token_file "$WORK/worker/git-token" >/dev/null
graphit config set --global indexing.https.hosts "[\"127.0.0.1:$HTTPS_PORT\"]" >/dev/null
graphit config set --global indexing.https.ca_file "$TLS/ca.pem" >/dev/null
graphit config set --global daemon.mode worker >/dev/null
# The worker's `docker` records every call, so the walk can check the sandbox's options.
mkdir -p "$WORK/bin"
REAL_DOCKER=$(command -v docker)
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %s\nexec %s "$@"\n' "$WORK/docker-calls.log" "$REAL_DOCKER" \
  > "$WORK/bin/docker"
chmod 0755 "$WORK/bin/docker"
start_worker() {
  PATH="$WORK/bin:$PATH" "$GRAPHIT_BIN" --non-interactive daemon --worker >> "$WORK/worker.log" 2>&1 &
  WORKER_PID=$!
}
# First without a sandbox: Docker here is the default (rootful) daemon.
graphit config set --global indexing.scip.sandbox auto >/dev/null
start_worker
for _ in $(seq 60); do
  admin GET /admin/api/v1/indexing/workers > "$WORK/out"
  [ "$(field body.workers.0.online < "$WORK/out")" = True ] && break; sleep 1
done
expect "$(field body.workers.0.hosts < "$WORK/out")" '["127.0.0.1"]' "the worker declares its hosts"
for _ in $(seq 30); do graphit --json daemon status > "$WORK/status.json" && break; sleep 1; done \
  || fail "worker status is not healthy: $(cat "$WORK/status.json")"
expect "$(field indexing_worker.healthy < "$WORK/status.json")" True "worker health in daemon status"

# ---- register: the webhook is created through the (fake) GitLab API ----
say "register as GitLab: the Broker creates the webhook through the API"
URL="ssh://git@127.0.0.1:$SSH_PORT/srv/git/demo.git"
admin POST /admin/api/v1/repositories "{\"name\":\"demo\",\"url\":\"$URL\",\"provider\":\"gitlab\",\"api_url\":\"http://127.0.0.1:$API_PORT/api/v4\",\"api_token\":\"glpat-check\"}" > "$WORK/registered.json"
expect "$(field status < "$WORK/registered.json")" 201 "register"
REPO=$(field body.repository.id < "$WORK/registered.json")
SECRET=$(field body.webhook.secret < "$WORK/registered.json")
expect "$(field body.repository.webhook.state < "$WORK/registered.json")" active "webhook created"
grep -q '"path": "/api/v4/projects/srv%2Fgit%2Fdemo/hooks"' "$WORK/api.log" || fail "no hook POST: $(cat "$WORK/api.log")"
grep -q '"token": "glpat-check"' "$WORK/api.log" || fail "hook POST without the token"
grep -q "\"signing_token\": \"whsec_" "$WORK/api.log" || fail "hook POST without a signing token"

repo() { admin GET "/admin/api/v1/repositories/$REPO" > "$WORK/repo.json"; }
branch() { python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1]))["body"]
b=[b for b in d["branches"] if b["name"]==sys.argv[2]]
print(json.dumps({k:b[0][k] for k in ("status","knowledge_version","ast_version","indexed_sha")}) if b else "none")' "$WORK/repo.json" "$1"; }
jobs() { python3 -I -c 'import json,sys
for j in json.load(open(sys.argv[1]))["body"]["jobs"][:12]:
    print(j["kind"], j["branch"], (j["commit"] or "")[:12], j["state"], j["error_code"], (j["error_message"] or "")[:200])' "$WORK/repo.json"; }
# The log tail of the newest succeeded index job in the repository answer $1, into $2.
index_log() {
  local id
  id=$(python3 -I -c 'import json,sys
print([j for j in json.load(open(sys.argv[1]))["body"]["jobs"] if j["kind"]=="index" and j["state"]=="succeeded"][0]["id"])' "$1")
  admin GET "/admin/api/v1/indexing/jobs/$id" | python3 -I -c 'import json,sys
print(json.load(sys.stdin)["body"]["job"]["log_tail"] or "")' > "$2"
}
# Waits until no job of the repository is queued or leased.
settle() {
  local _
  for _ in $(seq 300); do
    repo
    python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))["body"]["jobs"]
sys.exit(1 if any(x["state"] in ("queued","leased") for x in j) else 0)' "$WORK/repo.json" && return 0
    sleep 2
  done
  jobs; fail "jobs did not settle"
}
# Each branch artifact's catalogue: `<type> latest=<v> versions=[...]`, or `missing`.
catalog() {
  local type=$1 id=$2 project=${3:-$PROJECT} out
  out=$(mc find "gt/graphit-hub/graphit/v1/projects/$project/registry/$type/" 2>/dev/null | while read -r f; do
    mc cat "$f" | python3 -I -c 'import json,sys
d=json.load(sys.stdin)
if d["id"]==sys.argv[1]: print("latest=%s versions=%s" % (d.get("latest"), ",".join(v["version"] for v in d["versions"])))' "$id"
  done)
  echo "${out:-missing}"
}

say "probe, confirm the project, first scan and index"
for _ in $(seq 120); do repo; [ "$(field body.repository.status < "$WORK/repo.json")" = awaiting_confirmation ] && break; sleep 1; done
expect "$(field body.repository.probe.result.marker.id < "$WORK/repo.json")" "$PROJECT" "probe found the marker"
admin PUT "/admin/api/v1/repositories/$REPO/project" "{\"id\":\"$PROJECT\",\"name\":\"demo\"}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "confirm the project"
settle
jobs
expect "$(branch main)" "{\"status\": \"indexed\", \"knowledge_version\": \"${A:0:12}\", \"ast_version\": \"${A:0:12}\", \"indexed_sha\": \"$A\"}" "main indexed"
expect "$(python3 -I -c 'import json,sys;print(json.loads(sys.argv[1])["status"])' "$(branch feature/x)")" indexed "feature/x indexed"
expect "$(catalog ast branch/main)" "latest=${A:0:12} versions=${A:0:12}" "main's AST catalogue"
expect "$(catalog knowledge branch/main)" "latest=${A:0:12} versions=${A:0:12}" "main's Knowledge catalogue"
expect "$(catalog ast branch/default)" "latest=${A:0:12} versions=${A:0:12}" "branch/default follows main (AST)"
expect "$(catalog knowledge branch/default)" "latest=${A:0:12} versions=${A:0:12}" "branch/default follows main (Knowledge)"
# The alias is a copy with its own root: the descriptor names branch/default.
ALIAS_ROOT=$(mc find "gt/graphit-hub/graphit/v1/projects/$PROJECT/artifacts/ast/$(printf %s branch/default | base64 | tr '+/' '-_' | tr -d '=')/" --name native.json | head -1)
mc cat "$ALIAS_ROOT" | python3 -I -c 'import json,sys
d=json.load(sys.stdin)
sys.exit(0 if d["id"]=="branch/default" and d["components"] else "bad alias root: %s" % d)'
NAME=$(mc cat "gt/graphit-hub/graphit/v1/projects/$PROJECT/hub/metadata/project.json" | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["project"]["name"])')
expect "$NAME" demo "only the default branch names the project"
[ ! -e /tmp/gt-idx-hook-ran ] || fail "a repository hook ran"
docker ps -a --format '{{.Image}}' | grep -q gt-idx-must-not-run && fail "a repository's SCIP image ran"

# A GitLab signed push: base64 HMAC-SHA256 of `{id}.{timestamp}.{body}`.
push_hook() {
  python3 -I - "$1" "$2" "$3" "$BROKER/v1/indexing/webhooks/$REPO" <<'EOF'
import base64, hashlib, hmac, json, sys, time, urllib.request, urllib.error
secret, delivery, ref, url = sys.argv[1:5]
body = json.dumps({"object_kind": "push", "ref": ref}).encode()
ts = str(int(time.time()))
sig = base64.b64encode(hmac.new(secret.encode(), f"{delivery}.{ts}.".encode() + body, hashlib.sha256).digest()).decode()
req = urllib.request.Request(url, data=body, method="POST", headers={"Content-Type": "application/json",
    "X-Gitlab-Event": "Push Hook", "webhook-id": delivery, "webhook-timestamp": ts, "webhook-signature": "v1," + sig})
try:
    with urllib.request.urlopen(req) as r: print(r.status)
except urllib.error.HTTPError as e: print(e.code)
EOF
}

say "GitLab-signed pushes: B, then C; retention keeps 2 snapshots"
expect "$(push_hook wrong-secret bad-1 refs/heads/main)" 401 "a bad signature is refused"
printf 'B\n' >> "$SRC/README.md"; g -C "$SRC" commit -qam B; B=$(git -C "$SRC" rev-parse HEAD)
g -C "$SRC" push -q origin main
expect "$(push_hook "$SECRET" push-b refs/heads/main)" 202 "push B queues a scan"
sleep 3; settle
printf 'C\n' >> "$SRC/README.md"; g -C "$SRC" commit -qam C; C=$(git -C "$SRC" rev-parse HEAD)
g -C "$SRC" push -q origin main
expect "$(push_hook "$SECRET" push-c refs/heads/main)" 202 "push C queues a scan"
sleep 3; settle
jobs
expect "$(catalog ast branch/main)" "latest=${C:0:12} versions=${B:0:12},${C:0:12}" "retention dropped A"
expect "$(catalog knowledge branch/main)" "latest=${C:0:12} versions=${B:0:12},${C:0:12}" "retention dropped A (Knowledge)"
expect "$(catalog ast branch/default)" "latest=${C:0:12} versions=${B:0:12},${C:0:12}" "retention on branch/default"

say "reset main to B: only latest moves"
g -C "$SRC" reset -q --hard "$B"; g -C "$SRC" push -qf origin main
expect "$(push_hook "$SECRET" reset-b refs/heads/main)" 202 "the reset queues a scan"
sleep 3; settle
jobs
expect "$(catalog ast branch/main)" "latest=${B:0:12} versions=${B:0:12},${C:0:12}" "latest moved back to B"
expect "$(catalog ast branch/default)" "latest=${B:0:12} versions=${B:0:12},${C:0:12}" "branch/default moved back to B"
python3 -I -c 'import json,sys
jobs=json.load(open(sys.argv[1]))["body"]["jobs"]
j=[j for j in jobs if j["kind"]=="index" and j["branch"]=="main" and j["state"]=="succeeded"][0]
s={p["status"] for p in j["result"]["publications"] if p["id"]=="branch/main"}
sys.exit(0 if s=={"latest"} else "the reset republished: %s" % s)' "$WORK/repo.json"

say "rotate the secret: the hook is recreated, the old secret works during the grace window"
admin POST "/admin/api/v1/repositories/$REPO/webhook-secret" > "$WORK/out"
NEW_SECRET=$(field body.secret < "$WORK/out")
tail -2 "$WORK/api.log" | grep -q '"method": "DELETE", "path": "/api/v4/projects/srv%2Fgit%2Fdemo/hooks/1"' \
  || fail "the old hook was not deleted: $(tail -2 "$WORK/api.log")"

say "delete feature/x: its snapshots are retired"
g -C "$SRC" push -q origin --delete feature/x
expect "$(push_hook "$SECRET" delete-x refs/heads/feature/x)" 202 "the old secret still verifies"
sleep 3; settle
jobs
expect "$(branch feature/x)" none "the deleted branch is forgotten after retirement"
expect "$(catalog ast branch/feature/x)" missing "feature/x's AST catalogue is gone"
expect "$(catalog knowledge branch/feature/x)" missing "feature/x's Knowledge catalogue is gone"
expect "$(push_hook "$NEW_SECRET" after-rotation refs/heads/main)" 202 "the new secret verifies"
sleep 3; settle

say "payload collection: unpublished snapshots' files go after payload_grace (20s)"
b64() { printf %s "$1" | base64 | tr '+/' '-_' | tr -d '='; }
payloads() {  # objects under one version of one artifact
  mc find "gt/graphit-hub/graphit/v1/projects/$PROJECT/artifacts/$1/$(b64 "$2")/$(b64 "$3")/" 2>/dev/null | wc -l
}
[ "$(payloads ast branch/main "${B:0:12}")" -gt 0 ] || fail "B's payload is missing"
for _ in $(seq 90); do
  repo
  [ "$(payloads ast branch/main "${A:0:12}")" = 0 ] && [ "$(payloads knowledge branch/feature/x "${X:0:12}")" = 0 ] \
    && [ "$(payloads ast branch/default "${A:0:12}")" = 0 ] && break
  sleep 2
done
jobs
expect "$(payloads ast branch/main "${A:0:12}")" 0 "A's AST payload (unpublished by retention) was purged"
expect "$(payloads knowledge branch/main "${A:0:12}")" 0 "A's Knowledge payload was purged"
expect "$(payloads ast branch/default "${A:0:12}")" 0 "the alias's A payload was purged"
expect "$(payloads ast branch/feature/x "${X:0:12}")" 0 "the retired branch's payload was purged"
[ "$(payloads ast branch/main "${B:0:12}")" -gt 0 ] && [ "$(payloads ast branch/main "${C:0:12}")" -gt 0 ] \
  || fail "a kept snapshot's payload was purged"
python3 -I -c 'import json,sys
jobs=json.load(open(sys.argv[1]))["body"]["jobs"]
gc=[j for j in jobs if j["kind"]=="gc" and j["state"]=="succeeded"]
sys.exit(0 if gc and all(j["result"]["purged"] for j in gc) else "no gc job: %s" % [(j["kind"], j["state"]) for j in jobs])' "$WORK/repo.json"

say "an HTTPS repository with a submodule, as a partial clone"
HTTPS_URL="https://127.0.0.1:$HTTPS_PORT/git/app.git"
admin POST /admin/api/v1/repositories "{\"name\":\"app\",\"url\":\"$HTTPS_URL\",\"options\":{\"scip\":false,\"submodules\":true,\"partial_clone\":true}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 201 "register the HTTPS repository"
APP_REPO=$(field body.repository.id < "$WORK/out")
for _ in $(seq 120); do
  admin GET "/admin/api/v1/repositories/$APP_REPO" > "$WORK/app.json"
  [ "$(field body.repository.status < "$WORK/app.json")" = awaiting_confirmation ] && break; sleep 1
done
expect "$(field body.repository.probe.state < "$WORK/app.json")" succeeded "the HTTPS probe"
expect "$(field body.repository.probe.result.marker.id < "$WORK/app.json")" "$APP_PROJECT" "the HTTPS probe read the marker"
admin PUT "/admin/api/v1/repositories/$APP_REPO/project" "{\"id\":\"$APP_PROJECT\",\"name\":\"app\"}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "confirm the HTTPS repository's project"
for _ in $(seq 150); do
  admin GET "/admin/api/v1/repositories/$APP_REPO" > "$WORK/app.json"
  python3 -I -c 'import json,sys
d=json.load(open(sys.argv[1]))["body"]
sys.exit(0 if not any(j["state"] in ("queued","leased") for j in d["jobs"]) and d["branches"] else 1)' "$WORK/app.json" && break
  sleep 2
done
index_log "$WORK/app.json" "$WORK/app-log.txt"
python3 -I - "$WORK/app.json" "$APP_SHA" "$LIB_SHA" "$WORK/app-log.txt" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))["body"]
main = [b for b in d["branches"] if b["name"] == "main"][0]
assert main["status"] == "indexed" and main["indexed_sha"] == sys.argv[2], main
log = open(sys.argv[4]).read()
assert f"submodule vendor/lib at {sys.argv[3]}" in log, log
assert "submodule skipped: ext: not on the repository's host" in log, log
print("HTTPS main indexed with vendor/lib; ext skipped")
PY
CACHE=$WORK/worker/install/indexing/cache
expect "$(git --git-dir "$CACHE/$APP_REPO.git" config --get extensions.partialClone)" origin "the HTTPS cache is a partial clone"
expect "$(git --git-dir "$CACHE/$APP_REPO.git" config --get remote.origin.partialclonefilter)" blob:none "blob-less"
ls -d "$CACHE/${APP_REPO}s"*.git >/dev/null || fail "no clone of the submodule"
grep -q "$GIT_TOKEN" "$WORK/worker.log" "$WORK/broker.log" && fail "the HTTPS token reached a log"
expect "$(catalog ast branch/main "$APP_PROJECT")" "latest=${APP_SHA:0:12} versions=${APP_SHA:0:12}" "the HTTPS repository's AST"
# The submodule's code was indexed: its function is in the published code graph.
mc find "gt/graphit-hub/graphit/v1/projects/$APP_PROJECT/artifacts/ast/" 2>/dev/null \
  | while read -r f; do mc cat "$f"; done | grep -aq gt_submodule_marker \
  || fail "the submodule's code is not in the snapshot"

if [ -n "${SCIP_DOCKER_HOST:-}" ] && [ -n "${SCIP_IMAGES:-}" ] && [ -n "${SCIP_VERSION:-}" ]; then
  say "SCIP: a repository with SCIP on waits for a sandboxed worker"
  DOCKER_HOST=$SCIP_DOCKER_HOST docker info --format '{{json .SecurityOptions}}' | grep -q name=rootless \
    || fail "SCIP_DOCKER_HOST is not a rootless Docker daemon"
  DOCKER_HOST=$SCIP_DOCKER_HOST docker image inspect "$SCIP_IMAGES-go:$SCIP_VERSION" >/dev/null \
    || fail "no image $SCIP_IMAGES-go:$SCIP_VERSION in the rootless daemon"
  admin GET /admin/api/v1/indexing/workers > "$WORK/out"
  expect "$(field body.workers.0.scip_sandbox < "$WORK/out")" None "the rootful default daemon is no sandbox"
  GO=$WORK/scipdemo && g init -q "$GO" && mkdir -p "$GO/.graphit"
  SCIP_PROJECT=01KCHECK0000000000000000P3
  printf '{"id":"%s","name":"scipdemo","ephemeral":false}\n' "$SCIP_PROJECT" > "$GO/.graphit/project.json"
  printf 'module example.com/scipdemo\n\ngo 1.22\n' > "$GO/go.mod"
  printf 'package scipdemo\n\n// GtScipMarker is indexed by scip-go.\nfunc GtScipMarker() int { return helper() + 1 }\n\nfunc helper() int { return 41 }\n' > "$GO/demo.go"
  g -C "$GO" add -A && g -C "$GO" commit -qm go
  GO_SHA=$(git -C "$GO" rev-parse HEAD)
  git clone -q --bare "$GO" "$WORK/srv/git/scipdemo.git"
  admin POST /admin/api/v1/repositories "{\"name\":\"scipdemo\",\"url\":\"ssh://git@127.0.0.1:$SSH_PORT/srv/git/scipdemo.git\",\"options\":{\"scip\":true,\"submodules\":false,\"partial_clone\":false}}" > "$WORK/out"
  expect "$(field status < "$WORK/out")" 201 "register the SCIP repository"
  SCIP_REPO=$(field body.repository.id < "$WORK/out")
  for _ in $(seq 120); do
    admin GET "/admin/api/v1/repositories/$SCIP_REPO" > "$WORK/scip.json"
    [ "$(field body.repository.status < "$WORK/scip.json")" = awaiting_confirmation ] && break; sleep 1
  done
  admin PUT "/admin/api/v1/repositories/$SCIP_REPO/project" "{\"id\":\"$SCIP_PROJECT\",\"name\":\"scipdemo\"}" > /dev/null
  # The scan runs; the index job waits, never leased by a worker without a sandbox.
  for _ in $(seq 60); do
    admin GET "/admin/api/v1/repositories/$SCIP_REPO" > "$WORK/scip.json"
    python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))["body"]["jobs"]
sys.exit(0 if any(x["kind"]=="index" and x["state"]=="queued" for x in j) and not any(x["kind"]=="scan" and x["state"]!="succeeded" for x in j) else 1)' "$WORK/scip.json" && break
    sleep 2
  done
  sleep 25
  admin GET "/admin/api/v1/repositories/$SCIP_REPO" > "$WORK/scip.json"
  python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))["body"]["jobs"]
idx=[x for x in j if x["kind"]=="index"]
sys.exit(0 if idx and all(x["state"]=="queued" and x["attempts"]==0 for x in idx) else "the SCIP job was leased: %s" % idx)' "$WORK/scip.json"
  [ ! -s "$WORK/docker-calls.log" ] || ! grep -q '^run ' "$WORK/docker-calls.log" || fail "a container ran without a sandbox"

  say "SCIP: the worker restarts with the rootless daemon"
  kill -TERM "$WORKER_PID"; wait "$WORKER_PID" 2>/dev/null || true
  graphit config set --global indexing.scip.docker_host "$SCIP_DOCKER_HOST" >/dev/null
  graphit config set --global indexing.scip.image_repository "$SCIP_IMAGES" >/dev/null
  graphit config set --global indexing.scip.version "$SCIP_VERSION" >/dev/null
  graphit config set --global indexing.scip.pull never >/dev/null
  graphit config set --global indexing.scip.memory 2GiB >/dev/null
  graphit config set --global indexing.scip.timeout 10m >/dev/null
  : > "$WORK/worker.started"
  start_worker
  LIMITS=$(DOCKER_HOST=$SCIP_DOCKER_HOST docker info --format '{{.MemoryLimit}} {{.PidsLimit}} {{.CPUCfsQuota}}')
  if [ "$LIMITS" = "true true true" ]; then
  say "SCIP: the rootless daemon enforces limits; the worker indexes in the sandbox"
  for _ in $(seq 60); do
    admin GET /admin/api/v1/indexing/workers > "$WORK/out"
    [ "$(field body.workers.0.scip_sandbox < "$WORK/out")" = rootless ] && break; sleep 1
  done
  expect "$(field body.workers.0.scip_sandbox < "$WORK/out")" rootless "the worker declares its rootless sandbox"
  for _ in $(seq 300); do
    admin GET "/admin/api/v1/repositories/$SCIP_REPO" > "$WORK/scip.json"
    python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))["body"]["jobs"]
sys.exit(0 if not any(x["state"] in ("queued","leased") for x in j) else 1)' "$WORK/scip.json" && break
    sleep 2
  done
  index_log "$WORK/scip.json" "$WORK/scip-log.txt"
  python3 -I - "$WORK/scip.json" "$GO_SHA" "$SCIP_IMAGES-go:$SCIP_VERSION" "$WORK/scip-log.txt" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))["body"]
main = [b for b in d["branches"] if b["name"] == "main"][0]
assert main["status"] == "indexed" and main["indexed_sha"] == sys.argv[2], main
log = open(sys.argv[4]).read()
assert "SCIP in the rootless sandbox" in log, log
assert "AST SCIP go: Docker" in log and sys.argv[3] in log, log
assert "AST SCIP go: compiler produced an index" in log and "in the sandbox" in log, log
assert "unavailable" not in log and "produced no index" not in log, log
print("SCIP job log:", *(l for l in log.splitlines() if "SCIP" in l), sep="\n")
PY
  run=$(grep '^run ' "$WORK/docker-calls.log" | head -1)
  printf 'sandboxed docker run: %s\n' "$run"
  for wanted in --network=none --cap-drop=ALL --security-opt=no-new-privileges --read-only \
      "--user 65534:65534" --memory=2147483648 --pids-limit=1024 GRAPHIT_SCIP_WORKSPACE=copy \
      "--pull=never" "$SCIP_IMAGES-go:$SCIP_VERSION"; do
    case "$run" in *"$wanted"*) ;; *) fail "the SCIP run lacks $wanted" ;; esac
  done
  for unwanted in SYS_ADMIN apparmor=unconfined GRAPHIT_SCIP_OVERLAY target=/cache; do
    case "$run" in *"$unwanted"*) fail "the SCIP run has $unwanted" ;; esac
  done
  expect "$(printf %s "$run" | grep -o 'type=bind' | wc -l)" 2 "two host mounts: the checkout and the output"
  case "$run" in *'target=/source,readonly'*) ;; *) fail "the checkout is not read-only" ;; esac
  expect "$(DOCKER_HOST=$SCIP_DOCKER_HOST docker ps -a --filter name=graphit-scip --format '{{.Names}}' | wc -l)" 0 "no SCIP container is left"
  expect "$(catalog ast branch/main "$SCIP_PROJECT")" "latest=${GO_SHA:0:12} versions=${GO_SHA:0:12}" "the SCIP repository's AST"
  else
    # Without systemd a rootless daemon has no cgroups: it would drop --memory, --cpus and
    # --pids-limit with a warning. That is no sandbox, so the job keeps waiting.
    say "SCIP: the rootless daemon cannot enforce limits ($LIMITS): still no sandbox, the job waits"
    for _ in $(seq 60); do
      grep -q "^info " "$WORK/docker-calls.log" 2>/dev/null && [ "$WORK/docker-calls.log" -nt "$WORK/worker.started" ] && break
      sleep 1
    done
    sleep 5
    admin GET /admin/api/v1/indexing/workers > "$WORK/out"
    expect "$(field body.workers.0.scip_sandbox < "$WORK/out")" None "a rootless daemon without cgroup limits is no sandbox"
    sleep 20
    admin GET "/admin/api/v1/repositories/$SCIP_REPO" > "$WORK/scip.json"
    python3 -I -c 'import json,sys
j=json.load(open(sys.argv[1]))["body"]["jobs"]
idx=[x for x in j if x["kind"]=="index"]
sys.exit(0 if idx and all(x["state"]=="queued" and x["attempts"]==0 for x in idx) else "the SCIP job was leased: %s" % idx)' "$WORK/scip.json"
    grep -q '^run ' "$WORK/docker-calls.log" && fail "a SCIP container ran without a sandbox"
    say "SCIP: the image itself indexes confined in the rootless daemon (no network, no capabilities, read-only, unprivileged)"
    SBX=$WORK/sbx && mkdir -p "$SBX/out" && chmod 0777 "$SBX/out" && cp -r "$GO" "$SBX/src" && chmod -R a+rX "$SBX/src"
    DOCKER_HOST=$SCIP_DOCKER_HOST docker run --rm --pull=never --network=none --cap-drop=ALL \
      --security-opt=no-new-privileges --read-only --user 65534:65534 \
      --mount "type=bind,source=$SBX/src,target=/source,readonly" \
      --mount "type=bind,source=$SBX/out,target=/output" \
      --tmpfs /workspace:rw,exec,nosuid,nodev,size=1073741824,mode=1777 \
      --tmpfs /cache:rw,exec,nosuid,nodev,size=1073741824,mode=1777 \
      --tmpfs /tmp:rw,exec,nosuid,nodev,size=268435456,mode=1777 \
      -e GRAPHIT_SCIP_WORKSPACE=copy -e GRAPHIT_SCIP_TIMEOUT_MS=300000 \
      "$SCIP_IMAGES-go:$SCIP_VERSION" > "$WORK/scip-run.log" 2>&1 || fail "the confined SCIP run failed: $(tail -5 "$WORK/scip-run.log")"
    [ -s "$SBX/out/index.scip" ] && [ -r "$SBX/out/index.scip" ] || fail "no readable index from the confined run"
    grep -aq GtScipMarker "$SBX/out/index.scip" || fail "the index lacks GtScipMarker"
    printf 'confined scip-go index: %s bytes, mode %s\n' "$(stat -c %s "$SBX/out/index.scip")" "$(stat -c %a "$SBX/out/index.scip")"
  fi
  admin DELETE "/admin/api/v1/repositories/$SCIP_REPO" > /dev/null
fi

say "workers panel, and a deletion that retires every branch first"
admin GET /admin/api/v1/indexing/workers > "$WORK/out"
expect "$(field body.queue.queued < "$WORK/out")" 0 "the queue is empty"
admin DELETE "/admin/api/v1/repositories/$REPO?retire=true" > "$WORK/out"
expect "$(field status < "$WORK/out")" 202 "deletion with retirement is accepted"
expect "$(field body.state < "$WORK/out")" retiring "branches are retired first"
expect "$(field body.webhook.state < "$WORK/out")" deleted "removal deletes the managed hook"
tail -1 "$WORK/api.log" | grep -q '"method": "DELETE", "path": "/api/v4/projects/srv%2Fgit%2Fdemo/hooks/2"' \
  || fail "removal did not delete hook 2"
repo; expect "$(field body.repository.status < "$WORK/repo.json")" deleting "the repository is deleting"
for _ in $(seq 120); do
  admin GET "/admin/api/v1/repositories/$REPO" > "$WORK/out"
  [ "$(field status < "$WORK/out")" = 404 ] && break; sleep 2
done
expect "$(field status < "$WORK/out")" 404 "the repository goes once its payloads are purged"
expect "$(catalog ast branch/main)" missing "main's AST catalogue is gone"
expect "$(catalog knowledge branch/default)" missing "branch/default's Knowledge catalogue is gone"
expect "$(mc find "gt/graphit-hub/graphit/v1/projects/$PROJECT/artifacts/" 2>/dev/null | wc -l)" 0 "every payload was purged"
admin DELETE "/admin/api/v1/repositories/$APP_REPO" > "$WORK/out"
expect "$(field body.state < "$WORK/out")" deleted "a plain deletion leaves the snapshots"
expect "$(catalog ast branch/main "$APP_PROJECT")" "latest=${APP_SHA:0:12} versions=${APP_SHA:0:12}" "the HTTPS repository's snapshots stay"

say "PASS: phase 3 indexing walk (Broker $("$BROKER_BIN" --version 2>/dev/null || echo ?), Code $("$GRAPHIT_BIN" --version 2>/dev/null || echo ?))"
