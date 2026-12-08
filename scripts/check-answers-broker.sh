#!/usr/bin/env bash
# End-to-end check of Answers over Broker storage, on one machine:
#
# - MinIO (S3 with STS) in a container (gt-ans-minio), built from the same pinned source release
#   as scripts/check-indexing-containers.sh, or a prebuilt image with `minio` and `mc`;
# - a Graphit Broker (SQLite) serving sign-in, per-project grants, short-lived S3 credentials and
#   embeddings (a fake OpenAI-compatible upstream on loopback, deterministic vectors);
# - a Graphit Code daemon in Broker mode with web sign-in and `live_search` (people keep and share
#   Answers), signed in with a service credential, with one attached project;
# - three people who sign in to the web UI through the Broker: alice (answer read and write),
#   bob (answer read) and carol (no answer capability).
#
# The walk: alice saves a private Answer, which lands in the Broker's bucket under
# v1/installations/<installation>/users/<alice's namespace>/corpora/answer; she shares it, which
# copies it under v1/projects/<project>/corpora/answer and tombstones her private copy; bob reads
# the shared Answer and finds it with the unified search; carol is refused; alice unshares it,
# which moves it back to her private Answers, and bob no longer finds it.
#
# Usage:
#   BROKER_BIN=/path/to/graphit-broker GRAPHIT_BIN=/path/to/graphit scripts/check-answers-broker.sh
# Optional:
#   WORK=<dir>         scratch directory (default: a new mktemp directory, removed on success)
#   MINIO_IMAGE        a local image with `minio` and `mc` on PATH (kept); without it the script
#                      builds gt-ans-minio:check with the pinned Go toolchain image and removes it
#   KEEP=1             keep the container, processes and WORK for inspection
#
# Only the container gt-ans-minio and the image gt-ans-minio:check are created and removed.
# Ports (loopback only): MinIO 9796, Broker 8796, daemon 8799, fake embeddings 8798.
set -euo pipefail

BASE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
GO=golang:1.25-trixie@sha256:2c4c60ef415fbfa5e90300722293bef36c5e63fae17570ce18f580af933dbd73
MINIO_PKG=github.com/minio/minio@v0.0.0-20251015172955-9e49d5e7a648
MC_PKG=github.com/minio/mc@v0.0.0-20250313080218-cf909e1063a9
MINIO_PORT=9796 BROKER_PORT=8796 DAEMON_PORT=8799 EMBED_PORT=8798
BROKER=http://127.0.0.1:$BROKER_PORT DAEMON=http://127.0.0.1:$DAEMON_PORT
BUCKET=graphit-answers PREFIX=graphit
: "${BROKER_BIN:?set BROKER_BIN to a graphit-broker binary}"
: "${GRAPHIT_BIN:?set GRAPHIT_BIN to a graphit binary}"
BROKER_BIN=$(readlink -f "$BROKER_BIN") GRAPHIT_BIN=$(readlink -f "$GRAPHIT_BIN")
WORK=${WORK:-$(mktemp -d "${TMPDIR:-/tmp}/gt-ans.XXXXXX")}
mkdir -p "$WORK" && WORK=$(readlink -f "$WORK")
RUN_ID=gt-ans-$$
GRAPHIT_NAME=$(basename "$GRAPHIT_BIN" | cut -c1-15) BROKER_NAME=$(basename "$BROKER_BIN" | cut -c1-15)
IMAGE=${MINIO_IMAGE:-gt-ans-minio:check}

say() { printf '\n== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# ---- cleanup: only what this run created ----
stop_ours() {
  local pid signal=${1:-TERM}
  for pid in $(ls /proc | grep -E '^[0-9]+$'); do
    [ "$pid" = "$$" ] && continue
    if { tr '\0' ' ' < "/proc/$pid/cmdline"; } 2>/dev/null | grep -qF "$WORK/" \
      || { tr '\0' '\n' < "/proc/$pid/environ"; } 2>/dev/null | grep -qx "GT_ANS_RUN=$RUN_ID"; then
      case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
        "$GRAPHIT_NAME"|"$BROKER_NAME"|graphit|python3) kill -s "$signal" "$pid" 2>/dev/null || true ;;
      esac
    fi
  done
}
cleanup() {
  local status=$?
  if [ "${KEEP:-}" = 1 ]; then
    echo "KEEP=1: leaving gt-ans-minio, processes and $WORK"
    return
  fi
  "$GRAPHIT_BIN" --non-interactive daemon stop >/dev/null 2>&1 || true
  stop_ours TERM
  sleep 2
  stop_ours KILL
  docker rm -f gt-ans-minio >/dev/null 2>&1 || true
  [ -n "${MINIO_IMAGE:-}" ] || docker rmi gt-ans-minio:check >/dev/null 2>&1 || true
  if [ "$status" = 0 ]; then rm -rf "$WORK"; else echo "logs kept in $WORK"; fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT

# Every process this script starts gets a scratch HOME, no session bus and the run marker.
export HOME=$WORK/home DBUS_SESSION_BUS_ADDRESS=unix:path=$WORK/no-bus GT_ANS_RUN=$RUN_ID
export GRAPHIT_GLOBAL_DIR=$WORK/install
unset XDG_RUNTIME_DIR SSH_AUTH_SOCK
# No AWS profile, region or keys of the caller's shell: S3 goes only through Broker credentials.
for name in $(env | sed -n 's/^\(AWS_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$name"; done
mkdir -p "$HOME" "$WORK/build/minio" "$WORK/broker" "$WORK/server"

# ---- MinIO ----
if [ -z "${MINIO_IMAGE:-}" ]; then
  say "build gt-ans-minio:check from $BASE"
  cat > "$WORK/build/minio/Dockerfile" <<EOF
FROM $GO AS build
RUN GOTOOLCHAIN=local go install $MINIO_PKG && GOTOOLCHAIN=local go install $MC_PKG
FROM $BASE
COPY --from=build /go/bin/minio /go/bin/mc /usr/local/bin/
EOF
  docker build -q -t gt-ans-minio:check "$WORK/build/minio" >/dev/null
fi
say "MinIO ($IMAGE) with the Broker's bucket and its STS caller"
MINIO_PW=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
CALLER_SECRET=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
docker run -d --name gt-ans-minio -p 127.0.0.1:$MINIO_PORT:9000 --entrypoint minio \
  -e MINIO_ROOT_USER=gtroot -e MINIO_ROOT_PASSWORD="$MINIO_PW" -e MINIO_BROWSER=off -e HOME=/tmp \
  "$IMAGE" server /tmp/data --address :9000 >/dev/null
mc() { docker exec gt-ans-minio mc --config-dir /tmp/mc "$@"; }
for _ in $(seq 60); do mc alias set gt http://127.0.0.1:9000 gtroot "$MINIO_PW" >/dev/null 2>&1 && break; sleep 1; done
mc mb -q "gt/$BUCKET" >/dev/null
docker exec -i gt-ans-minio sh -c 'cat > /tmp/policy.json' <<EOF
{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:*"],"Resource":["arn:aws:s3:::$BUCKET","arn:aws:s3:::$BUCKET/*"]}]}
EOF
mc admin policy create gt broker /tmp/policy.json >/dev/null
mc admin user add gt gtcaller "$CALLER_SECRET" >/dev/null
mc admin policy attach gt broker --user gtcaller >/dev/null
# Objects under a storage root of the bucket, one per line (empty when there are none).
objects() { mc find "gt/$BUCKET/$PREFIX/$1" 2>/dev/null || true; }
# Lance data files (record rows) of a corpus root; the daemon creates every corpus's empty
# dataset when it attaches the project, so only rows show that an Answer was written there.
rows() { objects "$1/" | grep "/index.lance/data/" || true; }

# ---- fake embeddings ----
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

# ---- the Broker ----
say "Broker on $BROKER"
openssl genpkey -algorithm ed25519 -outform DER -out "$WORK/broker/signing.pk8" 2>/dev/null
cat > "$WORK/broker/config.yaml" <<EOF
server: {address: 127.0.0.1:$BROKER_PORT, public_url: $BROKER, shutdown_timeout: 3s}
database: {backend: sqlite, path: $WORK/broker/broker.db, startup_timeout: 10s, operation_timeout: 5s, shutdown_timeout: 3s}
auth:
  audience: storage-api
  kid: gt-key
  pkcs8_file: $WORK/broker/signing.pk8
  pepper: gt-ans-check-only-pepper-0123456789abcdef
  local: {login: {enabled: true}, mfa: {required: false}}
administration: {enabled: true, request_timeout: 5s, response_json_bytes: 1048576, cookie_secure: false, cookie: {enabled: true}}
storage:
  routes:
    primary:
      bucket: $BUCKET
      base_prefix: $PREFIX
      role_arn: arn:aws:iam::123456789012:role/check
      endpoint: http://127.0.0.1:$MINIO_PORT
      sts_endpoint: http://127.0.0.1:$MINIO_PORT
      access_key_id: gtcaller
      secret_access_key: $CALLER_SECRET
      region: us-east-1
      allow_loopback_http: true
      conditional_delete: true
project_access: {enabled: true, required_scopes: [], body_bytes: 4096, request_timeout: 3s}
presence:
  enabled: true
  authentication: {type: broker_jwt}
  heartbeat_timeout: 30s
  broadcast_capacity: 32
  publish: {required_scopes: [], body_bytes: 1048576, request_timeout: 5s}
  realtime: {required_scopes: [], command_bytes: 1048576, outbound_bytes: 4194304, operation_timeout: 5s}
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
    max_input_tokens: 2048
    upstream:
      protocol: openai-compatible
      model: gt-fake
      model_revision: gt-fake-r1
      recipe: retrieval-v1
      url: http://127.0.0.1:$EMBED_PORT/embeddings
      transport: {request_body_bytes: 4194304, response_body_bytes: 16777216, url_bytes: 2048, header_bytes: 8192, header_count: 32, max_in_flight: 4, max_idle_per_host: 2, idle_timeout: 30s, max_certificates: 8, max_certificate_bytes: 65536, allow_loopback_http: true}
oidc:
  enabled: true
  cli_client_id: graphit-cli
  cli_redirect_path: /oauth/callback
  accepted_resources: [$BROKER/v1, $DAEMON/mcp]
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
export BROKER_PORT DAEMON_PORT
admin() { python3 -I "$WORK/admin.py" "$WORK" "$@"; }
# `jq`-free field access: field 'body.answer.id' of a JSON document on stdin.
field() { python3 -I -c 'import json,sys
v=json.loads(sys.stdin.read())
for k in sys.argv[1].split("."):
    v=v[int(k)] if isinstance(v,list) else v.get(k) if isinstance(v,dict) else None
print(v if not isinstance(v,(dict,list)) else json.dumps(v))' "$1"; }
expect() { [ "$1" = "$2" ] || fail "$3: expected '$2', got '$1'"; }

PROJECT=01KCHECK0000000000000000A1
say "people, the server's service identity and their grants on project $PROJECT"
for user in alice bob carol; do
  pw=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
  printf '%s\n' "$pw" > "$WORK/broker/$user-password"
  admin POST /admin/api/v1/local-users "{\"username\":\"$user\",\"subject\":\"$user\",\"kind\":\"human\",\"password\":\"$pw\",\"name\":\"$user\",\"email\":\"\",\"organization\":\"\",\"teams\":[],\"roles\":[],\"enabled\":true,\"password_change_required\":false}" > "$WORK/out"
  expect "$(field status < "$WORK/out")" 201 "create $user"
done
admin POST /admin/api/v1/local-users '{"username":"graphit-server","subject":"graphit-server","kind":"service","name":"Server","email":"","organization":"","teams":[],"roles":[],"enabled":true,"password_change_required":false}' > "$WORK/out"
expect "$(field status < "$WORK/out")" 201 "create the server identity"
admin POST /admin/api/v1/local-users/graphit-server/credentials '{"scopes":[],"expires_in":86400}' > "$WORK/out"
field body.token < "$WORK/out" > "$WORK/server/credential"
chmod 0600 "$WORK/server/credential"
# Grants name people by username (`user`; their tokens carry an opaque subject) and the server
# by its service subject.
grant() {  # id, access, principal, capabilities (JSON list), projects (JSON list)
  admin POST /admin/api/v1/grants "{\"id\":\"$1\",\"name\":\"$1\",\"access\":\"$2\",\"principal\":\"$3\",\"capabilities\":$4,\"projects\":$5,\"s3_operations\":[]}" > "$WORK/out"
  expect "$(field status < "$WORK/out")" 201 "grant $1"
}
READS='"task:read","memory:read","knowledge:read","ast:read"'
STORAGE='"s3:read","s3:write","s3:publish","s3:delete"'
grant server subject 'local|graphit-server' "[\"hub\",$READS,\"answer:read\",\"task:write\",\"memory:write\",\"knowledge:write\",\"ast:write\",\"answer:write\",$STORAGE,\"presence:read\",\"presence:publish\",\"embeddings\",\"rerank\"]" '["*"]'
grant alice user alice "[$READS,\"answer:read\",\"answer:write\",$STORAGE,\"embeddings\"]" "[\"$PROJECT\"]"
grant bob user bob "[$READS,\"answer:read\",$STORAGE,\"embeddings\"]" "[\"$PROJECT\"]"
grant carol user carol "[$READS,$STORAGE,\"embeddings\"]" "[\"$PROJECT\"]"
# A person's own Answers have no project: storage for them comes from a grant on every project.
for user in alice bob carol; do
  grant "$user-own" user "$user" "[$STORAGE]" '["*"]'
done

# ---- the daemon ----
say "Graphit Code daemon on $DAEMON in Broker mode, signed in with a service credential"
graphit() { "$GRAPHIT_BIN" --non-interactive "$@"; }
graphit config set --global broker.allow_loopback_http true >/dev/null
# The demo has nothing for SCIP: no Docker run.
graphit config set --global ast.scip.enabled false >/dev/null
graphit config set --global mcp.port "$DAEMON_PORT" >/dev/null
graphit config set --global task.browser \
  "{\"public_origin\":\"$DAEMON\",\"allow_loopback_http\":true,\"live_search\":true}" >/dev/null
graphit provider add company --type broker --broker-endpoint "$BROKER" --mcp-resource "$DAEMON/mcp" >/dev/null
graphit login --provider company --profile company --service-credential-file "$WORK/server/credential" >/dev/null
SRC=$WORK/src
g() { git -c user.name=t -c user.email=t@example.invalid -c init.defaultBranch=main "$@"; }
g init -q "$SRC"
mkdir -p "$SRC/.graphit" "$SRC/docs"
printf '{"id":"%s","name":"answers-demo","ephemeral":false}\n' "$PROJECT" > "$SRC/.graphit/project.json"
printf '# Demo\n\nThe refunds service.\n' > "$SRC/README.md"
printf '# Refunds\n\nHow refunds work.\n' > "$SRC/docs/refunds.md"
g -C "$SRC" add -A && g -C "$SRC" commit -qm A
graphit init --project-dir "$SRC" > "$WORK/init.out" 2>&1 || fail "init: $(cat "$WORK/init.out")"
# The detached daemon init started logs nowhere: run it in the foreground with warnings logged.
graphit daemon stop >/dev/null
RUST_LOG=warn "$GRAPHIT_BIN" --non-interactive daemon foreground > "$WORK/daemon.log" 2>&1 &
for _ in $(seq 60); do curl -fs "$DAEMON/auth/providers" > "$WORK/providers.json" 2>/dev/null && break; sleep 1; done
expect "$(field providers < "$WORK/providers.json")" '["company"]' "web sign-in offers the Broker"
INSTALLATION=$(graphit --json config get --global unit.id | field value.value)
[ -n "$INSTALLATION" ] || fail "no installation id"

# ---- web sign-in and calls ----
# `web.py login <user>` signs <user> in through the daemon and the Broker's local login page
# (choosing a new password on the way) and keeps the daemon's session cookie;
# `web.py call <user> <path> <json>` posts to the daemon as <user>.
cat > "$WORK/web.py" <<'EOF'
import json, os, re, sys, urllib.error, urllib.parse, urllib.request
work, action, user = sys.argv[1:4]
daemon = 'http://127.0.0.1:' + os.environ['DAEMON_PORT']
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args): return None
op = urllib.request.build_opener(NoRedirect)
def send(method, url, body=None, headers={}):
    r = urllib.request.Request(url, method=method, data=body, headers=headers)
    try:
        resp = op.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, resp.headers, resp.read()
def cookies(headers, jar):
    for value in headers.get_all('Set-Cookie') or []:
        name, _, rest = value.partition('=')
        jar[name.strip()] = rest.split(';', 1)[0]
def header(jar): return '; '.join('%s=%s' % kv for kv in jar.items() if kv[1])
path = os.path.join(work, 'web-' + user + '.cookie')
if action == 'login':
    password = open(os.path.join(work, 'broker', user + '-password')).read().strip()
    jar = {}
    st, h, b = send('POST', daemon + '/auth/login', json.dumps({'provider': 'company'}).encode(),
                    {'Content-Type': 'application/json', 'Origin': daemon})
    if st != 200: sys.exit('login start %s %s' % (st, b[:300]))
    cookies(h, jar)
    url = json.loads(b)['authorization_url']
    st, h, b = send('GET', url)
    if st != 303: sys.exit('authorize %s %s' % (st, b[:300]))
    broker = urllib.parse.urlsplit(url)
    login = urllib.parse.urljoin('%s://%s' % (broker.scheme, broker.netloc), h['Location'])
    form = lambda pairs: urllib.parse.urlencode(pairs).encode()
    plain = {'Content-Type': 'application/x-www-form-urlencoded'}
    st, h, b = send('POST', login, form([('login_method', 'local'), ('username', user), ('password', password)]), plain)
    if st == 200 and b'challenge_token' in b:
        challenge = re.search(rb'name="challenge_token" value="([A-Za-z0-9_-]+)"', b).group(1).decode()
        new = os.urandom(16).hex()
        st, h, b = send('POST', login, form([('challenge_token', challenge), ('new_password', new), ('confirm_password', new)]), plain)
        open(os.path.join(work, 'broker', user + '-password'), 'w').write(new)
    if st != 303: sys.exit('local login %s %s' % (st, b[:600]))
    callback = h['Location']
    if not callback.startswith(daemon + '/auth/callback'): sys.exit('unexpected redirect %s' % callback)
    st, h, b = send('GET', callback, None, {'Cookie': header(jar)})
    cookies(h, jar)
    if st not in (302, 303, 307): sys.exit('callback %s %s' % (st, b[:300]))
    st, h, b = send('GET', daemon + '/auth/session', None, {'Cookie': header(jar), 'Origin': daemon})
    if st != 200: sys.exit('session %s %s' % (st, b[:300]))
    json.dump(jar, open(path, 'w'))
    print(b.decode())
else:
    jar = json.load(open(path))
    st, h, b = send('POST', daemon + sys.argv[4], sys.argv[5].encode(),
                    {'Content-Type': 'application/json', 'Origin': daemon, 'Cookie': header(jar)})
    print(json.dumps({'status': st, 'body': json.loads(b) if b else None}))
EOF
web() { python3 -I "$WORK/web.py" "$WORK" "$@"; }
for user in alice bob carol; do
  web login "$user" > "$WORK/session-$user.json" || fail "$user could not sign in"
done
echo "alice, bob and carol signed in: $(field subject < "$WORK/session-alice.json" 2>/dev/null || true)"

# The selected project, as the web UI sends it: its checkout, ID and version (the branch).
SELECTION="{\"project_dir\":\"$SRC\",\"project_id\":\"$PROJECT\",\"project_version\":\"main\"}"
echo "selection: $SELECTION"

say "alice saves a private Answer: it lands in her own corpus in the Broker's bucket"
QUESTION="How are zeppelin refunds retried?"
DOCUMENT="Zeppelin refunds retry three times, then the ledger flags them for review."
web call alice /api/user-answers/save "{\"input\":{\"question\":\"$QUESTION\",\"document\":\"$DOCUMENT\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice saves: $(cat "$WORK/out")"
expect "$(field body.scope < "$WORK/out")" user "a saved Answer is private"
ID=$(field body.id < "$WORK/out")
USER_ROOT=$(python3 -I - "$INSTALLATION" "$BROKER" "$(field subject < "$WORK/session-alice.json")" <<'PY'
import hashlib, struct, sys
installation, issuer, subject = sys.argv[1:4]
digest = hashlib.sha256(b"graphit-user-namespace-v1\0")
for part in (issuer, subject):
    digest.update(struct.pack(">Q", len(part.encode()))); digest.update(part.encode())
print("v1/installations/%s/users/%s/corpora/answer" % (installation, digest.hexdigest()))
PY
)
[ -n "$(rows "$USER_ROOT")" ] || fail "no rows under $USER_ROOT: $(objects v1/installations/ | head -20)"
[ -z "$(rows "v1/projects/$PROJECT/corpora/answer")" ] || fail "a private Answer reached the project"
[ "$(objects v1/installations/ | grep /corpora/answer/ | grep -vc "/$USER_ROOT/" || true)" = 0 ] \
  || fail "another USER corpus appeared: $(objects v1/installations/ | head -20)"
echo "USER Answer $ID under $PREFIX/$USER_ROOT ($(rows "$USER_ROOT" | wc -l) data files)"
web call bob /api/user-answers/get "{\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 404 "bob cannot see alice's private Answer"

say "alice shares it: the project copy lands under v1/projects/$PROJECT/corpora/answer"
web call alice /api/user-answers/share "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice shares: $(cat "$WORK/out")"
expect "$(field body.scope < "$WORK/out")" project "the shared copy is a project Answer"
expect "$(field body.id < "$WORK/out")" "$ID" "the shared copy keeps the id"
[ -n "$(rows "v1/projects/$PROJECT/corpora/answer")" ] || fail "no rows under the project's answer corpus"
echo "project Answer under $PREFIX/v1/projects/$PROJECT/corpora/answer ($(rows "v1/projects/$PROJECT/corpora/answer" | wc -l) data files)"
web call alice /api/user-answers/get "{\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 404 "the private copy is gone after sharing"
web call alice /api/user-answers/history "{\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
python3 -I - "$WORK/out" "$PROJECT" <<'PY' || fail "the private copy is not tombstoned for the share: $(cat "$WORK/out")"
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == 200, d
last = d["body"]["revisions"][-1]
assert last["change"]["kind"] == "deleted", last
assert last["change"]["reason"].startswith("shared:" + sys.argv[2] + ":"), last
print("USER copy tombstoned:", last["change"]["reason"])
PY
web call alice /api/user-answers/shares "{\"selection\":$SELECTION,\"input\":{}}" > "$WORK/shares.json"
python3 -I - "$WORK/shares.json" "$ID" <<'PY' || fail "alice's shares: $(cat "$WORK/shares.json")"
import json, sys
d = json.load(open(sys.argv[1]))["body"]
assert [a["answer"]["id"] for a in d["project"]] == [sys.argv[2]], d
print("shared by", d["project"][0]["shared_by"])
PY

say "bob (answer:read) reads the shared Answer and finds it with the unified search"
web call bob /api/answers/get "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\",\"thread\":true}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "bob reads: $(cat "$WORK/out")"
expect "$(field body.answer.document < "$WORK/out")" "$DOCUMENT" "bob reads alice's document"
expect "$(field body.answer.shared_from.user_answer_id < "$WORK/out")" "$ID" "the shared Answer names its origin"
web call bob /api/answers/save "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\",\"document\":\"bob was here\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 403 "bob may not edit it (no answer:write)"
PROJECT_DIR=$(field project_dir <<< "$SELECTION")
SEARCH="{\"text\":\"zeppelin refunds\",\"scope\":\"project\",\"project\":\"$PROJECT_DIR\"}"
web call bob /api/search "$SEARCH" > "$WORK/search-bob.json"
python3 -I - "$WORK/search-bob.json" "$ID" <<'PY' || fail "bob's search: $(cat "$WORK/search-bob.json")"
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == 200, d
hits = [h for h in d["body"]["hits"] if h["kind"] == "answer"]
assert [(h["id"], h["scope"]) for h in hits] == [(sys.argv[2], "project")], d["body"]
legs = {(l["kind"], l.get("scope")): l["status"] for l in d["body"]["legs"]}
assert legs[("answer", "project")] in ("ok", "degraded"), legs
print("bob's search:", hits[0]["title"], "| legs:", legs)
PY

say "carol (no answer capability) is refused"
web call carol /api/answers/get "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 403 "carol reads: $(cat "$WORK/out")"
web call carol /api/answers/list "{\"selection\":$SELECTION,\"input\":{}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 403 "carol lists: $(cat "$WORK/out")"
web call carol /api/search "$SEARCH" > "$WORK/search-carol.json"
python3 -I - "$WORK/search-carol.json" <<'PY' || fail "carol's search: $(cat "$WORK/search-carol.json")"
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == 200, d
assert not [h for h in d["body"]["hits"] if h["kind"] == "answer"], d["body"]
legs = {(l["kind"], l.get("scope")): l for l in d["body"]["legs"]}
leg = legs[("answer", "project")]
assert leg["status"] == "skipped" and leg.get("reason") == "permission", leg
print("carol's answer leg:", leg)
PY

say "bob may not unshare it; alice unshares it back to her private Answers"
web call bob /api/answers/unshare "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 403 "bob unshares: $(cat "$WORK/out")"
web call alice /api/answers/unshare "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice unshares: $(cat "$WORK/out")"
expect "$(field body.scope < "$WORK/out")" user "unsharing returns a private Answer"
web call alice /api/user-answers/get "{\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice has it again"
expect "$(field body.answer.document < "$WORK/out")" "$DOCUMENT" "the private copy keeps the document"
web call bob /api/answers/get "{\"selection\":$SELECTION,\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
expect "$(field status < "$WORK/out")" 404 "bob no longer reads it"
web call bob /api/search "$SEARCH" > "$WORK/out"
python3 -I - "$WORK/out" <<'PY' || fail "bob still finds it: $(cat "$WORK/out")"
import json, sys
d = json.load(open(sys.argv[1]))
assert d["status"] == 200 and not [h for h in d["body"]["hits"] if h["kind"] == "answer"], d
PY
web call alice /api/user-answers/history "{\"input\":{\"id\":\"$ID\"}}" > "$WORK/out"
python3 -I - "$WORK/out" <<'PY' || fail "alice's history: $(cat "$WORK/out")"
import json, sys
revisions = json.load(open(sys.argv[1]))["body"]["revisions"]
kinds = [r["change"]["kind"] for r in revisions]
assert kinds[0] == "created" and kinds[-1] == "share", kinds
assert revisions[-1]["change"]["share"]["action"] == "unshared", revisions[-1]
print("private history after unshare:", kinds)
PY

grep -q "$(cat "$WORK/server/credential")" "$WORK/broker.log" "$GRAPHIT_GLOBAL_DIR"/logs/* 2>/dev/null \
  && fail "the service credential reached a log"
say "PASS: Answers over Broker storage (Broker $("$BROKER_BIN" --version 2>/dev/null || echo ?), Code $("$GRAPHIT_BIN" --version 2>/dev/null || echo ?))"
