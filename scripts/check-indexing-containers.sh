#!/usr/bin/env bash
# End-to-end check of Broker-coordinated repository indexing, on one machine:
#
# - containers built from the repositories' pinned debian:trixie-slim base: an OpenSSH Git
#   server (gt-idx-sshd) and MinIO (gt-idx-minio, built from source: the official image cannot
#   be pulled anonymously anymore);
# - a Graphit Broker and a Graphit Code worker as local processes;
# - a fake GitLab API on loopback, so the Broker manages the webhook itself;
# - the walk: register (webhook created through the API), probe, confirm, index two branches,
#   GitLab-signed pushes, retention, a reset that only moves `latest`, a deleted branch that is
#   retired, secret rotation with its grace window, worker health and host routing.
#
# Usage:
#   BROKER_BIN=/path/to/graphit-broker GRAPHIT_BIN=/path/to/graphit \
#     scripts/check-indexing-containers.sh
# Optional:
#   WORK=<dir>         scratch directory (default: a new mktemp directory, removed on success)
#   MINIO_BIN, MC_BIN  prebuilt MinIO and mc (same release as docker/server/compose.yaml); without
#                      them the image builds both with the pinned Go toolchain image
#   EMBEDDINGS_BUNDLE  a gguf-embeddinggemma2 bundle directory (with model.json): the Broker then
#                      serves embeddings, as index jobs embed Knowledge and AST through it
#   KEEP=1             keep the containers, images, processes and WORK for inspection
#
# Only containers and images named gt-idx-* are created and removed. Ports (loopback only):
# sshd 29422, MinIO 9795, Broker 8795, fake provider API 8797.
set -euo pipefail

BASE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
GO=golang:1.25-trixie@sha256:2c4c60ef415fbfa5e90300722293bef36c5e63fae17570ce18f580af933dbd73
MINIO_PKG=github.com/minio/minio@v0.0.0-20251015172955-9e49d5e7a648
MC_PKG=github.com/minio/mc@v0.0.0-20250313080218-cf909e1063a9
SSH_PORT=29422 MINIO_PORT=9795 BROKER_PORT=8795 API_PORT=8797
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
  docker rm -f gt-idx-sshd gt-idx-minio >/dev/null 2>&1 || true
  docker rmi gt-idx-sshd:check gt-idx-minio:check >/dev/null 2>&1 || true
  if [ "$status" = 0 ]; then rm -rf "$WORK"; else echo "logs kept in $WORK"; fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT

# Every process this script starts gets a scratch HOME, no session bus and the run marker.
export HOME=$WORK/home DBUS_SESSION_BUS_ADDRESS=unix:path=$WORK/no-bus GT_IDX_RUN=$RUN_ID
unset GRAPHIT_GLOBAL_DIR XDG_RUNTIME_DIR SSH_AUTH_SOCK
mkdir -p "$HOME" "$WORK/srv/git" "$WORK/keys" "$WORK/build/sshd" "$WORK/build/minio"

# ---- images ----
say "build gt-idx-sshd and gt-idx-minio from $BASE"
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
g -C "$SRC" checkout -q main
git clone -q --bare "$SRC" "$WORK/srv/git/demo.git"
g -C "$SRC" remote add origin "$WORK/srv/git/demo.git"

docker run -d --name gt-idx-sshd -p 127.0.0.1:$SSH_PORT:22 \
  -v "$WORK/keys/host:/etc/ssh/keys/host:ro" -v "$WORK/authorized:/etc/ssh/authorized:ro" \
  -v "$WORK/srv/git:/srv/git" gt-idx-sshd:check >/dev/null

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
say "worker (graphit daemon --worker) with its own key and strict known_hosts"
cp "$WORK/keys/worker" "$WORK/keys/known_hosts" "$WORK/worker/"
chmod 0600 "$WORK/worker/worker" "$WORK/worker/credential"
export GRAPHIT_GLOBAL_DIR=$WORK/worker/install
graphit() { "$GRAPHIT_BIN" --non-interactive "$@"; }
graphit provider add company --type local --broker-endpoint "$BROKER" >/dev/null
graphit config set --global indexing.broker_provider company >/dev/null
graphit config set --global indexing.worker_credential_file "$WORK/worker/credential" >/dev/null
graphit config set --global indexing.ssh.key_file "$WORK/worker/worker" >/dev/null
graphit config set --global indexing.ssh.known_hosts_file "$WORK/worker/known_hosts" >/dev/null
graphit config set --global indexing.allowed_hosts '["127.0.0.1"]' >/dev/null
graphit config set --global daemon.mode worker >/dev/null
graphit daemon --worker > "$WORK/worker.log" 2>&1 &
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
  local type=$1 id=$2 out
  out=$(mc find "gt/graphit-hub/graphit/v1/projects/$PROJECT/registry/$type/" 2>/dev/null | while read -r f; do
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

say "reset main to B: only latest moves"
g -C "$SRC" reset -q --hard "$B"; g -C "$SRC" push -qf origin main
expect "$(push_hook "$SECRET" reset-b refs/heads/main)" 202 "the reset queues a scan"
sleep 3; settle
jobs
expect "$(catalog ast branch/main)" "latest=${B:0:12} versions=${B:0:12},${C:0:12}" "latest moved back to B"
python3 -I -c 'import json,sys
jobs=json.load(open(sys.argv[1]))["body"]["jobs"]
j=[j for j in jobs if j["kind"]=="index" and j["branch"]=="main" and j["state"]=="succeeded"][0]
s={p["status"] for p in j["result"]["publications"]}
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

say "workers panel and removal"
admin GET /admin/api/v1/indexing/workers > "$WORK/out"
expect "$(field body.queue.queued < "$WORK/out")" 0 "the queue is empty"
admin DELETE "/admin/api/v1/repositories/$REPO" > "$WORK/out"
expect "$(field body.webhook.state < "$WORK/out")" deleted "removal deletes the managed hook"
tail -1 "$WORK/api.log" | grep -q '"method": "DELETE", "path": "/api/v4/projects/srv%2Fgit%2Fdemo/hooks/2"' \
  || fail "removal did not delete hook 2"

say "PASS: phase 2 indexing walk (Broker $("$BROKER_BIN" --version 2>/dev/null || echo ?), Code $("$GRAPHIT_BIN" --version 2>/dev/null || echo ?))"
