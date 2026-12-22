#!/usr/bin/env bash
# End-to-end check of usage reporting to a Graphit Broker, on one machine:
#
# - MinIO (S3 with STS) in a container (gt-use-minio), as in scripts/check-answers-broker.sh;
# - a Graphit Broker (SQLite) with its console, the usage routes and a fake embeddings upstream;
# - a Graphit Code daemon in Broker mode with web sign-in, signed in with a service credential (a
#   shared server), with one attached project; alice and bob sign in to its web UI;
#
# The walk: with the default settings (every category, anonymous) the server's daemon reports its
# start and stop, its project and indexing, MCP tool calls from the CLI and web UI calls, and no
# person; the console's dashboard shows them. The administrator then keeps only MCP and web calls
# and names people: the next daemon run reports alice's and bob's web calls as theirs and no
# daemon start. (With the local provider there is no Broker to send to: nothing is counted.)
#
# Usage:
#   BROKER_BIN=/path/to/graphit-broker GRAPHIT_BIN=/path/to/graphit scripts/check-usage-broker.sh
# Optional: WORK, MINIO_IMAGE and KEEP as in scripts/check-answers-broker.sh.
#
# Only the container gt-use-minio and the image gt-use-minio:check are created and removed.
# Ports (loopback only): MinIO 9786, Broker 8786, daemon 8789, fake embeddings 8788.
set -euo pipefail

BASE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
GO=golang:1.25-trixie@sha256:2c4c60ef415fbfa5e90300722293bef36c5e63fae17570ce18f580af933dbd73
MINIO_PKG=github.com/minio/minio@v0.0.0-20251015172955-9e49d5e7a648
MC_PKG=github.com/minio/mc@v0.0.0-20250313080218-cf909e1063a9
MINIO_PORT=9786 BROKER_PORT=8786 DAEMON_PORT=8789 EMBED_PORT=8788
BROKER=http://127.0.0.1:$BROKER_PORT DAEMON=http://127.0.0.1:$DAEMON_PORT
BUCKET=graphit-usage PREFIX=graphit
: "${BROKER_BIN:?set BROKER_BIN to a graphit-broker binary}"
: "${GRAPHIT_BIN:?set GRAPHIT_BIN to a graphit binary}"
BROKER_BIN=$(readlink -f "$BROKER_BIN") GRAPHIT_BIN=$(readlink -f "$GRAPHIT_BIN")
WORK=${WORK:-$(mktemp -d "${TMPDIR:-/tmp}/gt-use.XXXXXX")}
mkdir -p "$WORK" && WORK=$(readlink -f "$WORK")
RUN_ID=gt-use-$$
GRAPHIT_NAME=$(basename "$GRAPHIT_BIN" | cut -c1-15) BROKER_NAME=$(basename "$BROKER_BIN" | cut -c1-15)
IMAGE=${MINIO_IMAGE:-gt-use-minio:check}

say() { printf '\n== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# ---- cleanup: only what this run created ----
stop_ours() {
  local pid signal=${1:-TERM}
  for pid in /proc/[0-9]*; do
    pid=${pid#/proc/}
    [ "$pid" = "$$" ] && continue
    if { tr '\0' ' ' < "/proc/$pid/cmdline"; } 2>/dev/null | grep -qF "$WORK/" \
      || { tr '\0' '\n' < "/proc/$pid/environ"; } 2>/dev/null | grep -qx "GT_USE_RUN=$RUN_ID"; then
      case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
        "$GRAPHIT_NAME"|"$BROKER_NAME"|graphit|python3) kill -s "$signal" "$pid" 2>/dev/null || true ;;
      esac
    fi
  done
}
cleanup() {
  local status=$?
  if [ "${KEEP:-}" = 1 ]; then
    echo "KEEP=1: leaving gt-use-minio, processes and $WORK"
    return
  fi
  "$GRAPHIT_BIN" --non-interactive daemon stop >/dev/null 2>&1 || true
  stop_ours TERM
  sleep 2
  stop_ours KILL
  docker rm -f gt-use-minio >/dev/null 2>&1 || true
  [ -n "${MINIO_IMAGE:-}" ] || docker rmi gt-use-minio:check >/dev/null 2>&1 || true
  if [ "$status" = 0 ]; then rm -rf "$WORK"; else echo "logs kept in $WORK"; fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT

# Every process this script starts gets a scratch HOME, no session bus and the run marker.
export HOME=$WORK/home DBUS_SESSION_BUS_ADDRESS=unix:path=$WORK/no-bus GT_USE_RUN=$RUN_ID
export GRAPHIT_GLOBAL_DIR=$WORK/install
unset XDG_RUNTIME_DIR SSH_AUTH_SOCK
# No AWS profile, region or keys of the caller's shell: S3 goes only through Broker credentials.
for name in $(env | sed -n 's/^\(AWS_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$name"; done
mkdir -p "$HOME" "$WORK/build/minio" "$WORK/broker" "$WORK/server"

# ---- MinIO ----
if [ -z "${MINIO_IMAGE:-}" ]; then
  say "build gt-use-minio:check from $BASE"
  cat > "$WORK/build/minio/Dockerfile" <<EOF
FROM $GO AS build
RUN GOTOOLCHAIN=local go install $MINIO_PKG && GOTOOLCHAIN=local go install $MC_PKG
FROM $BASE
COPY --from=build /go/bin/minio /go/bin/mc /usr/local/bin/
EOF
  docker build -q -t gt-use-minio:check "$WORK/build/minio" >/dev/null
fi
say "MinIO ($IMAGE) with the Broker's bucket and its STS caller"
MINIO_PW=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
CALLER_SECRET=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
# On the host network, loopback only: a VPN can break Docker's bridge and published ports.
docker run -d --name gt-use-minio --network host --entrypoint minio \
  -e MINIO_ROOT_USER=gtroot -e MINIO_ROOT_PASSWORD="$MINIO_PW" -e MINIO_BROWSER=off -e HOME=/tmp \
  "$IMAGE" server /tmp/data --address 127.0.0.1:$MINIO_PORT >/dev/null
mc() { docker exec gt-use-minio mc --config-dir /tmp/mc "$@"; }
for _ in $(seq 60); do mc alias set gt http://127.0.0.1:$MINIO_PORT gtroot "$MINIO_PW" >/dev/null 2>&1 && break; sleep 1; done
mc mb -q "gt/$BUCKET" >/dev/null
docker exec -i gt-use-minio sh -c 'cat > /tmp/policy.json' <<EOF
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
  pepper: gt-usage-check-only-pepper-0123456789abcdef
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

PROJECT=01KCHECK0000000000000000V1
say "people, the server's service identity and their grants on project $PROJECT"
for user in alice bob; do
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
# A person's own Answers have no project: storage for them comes from a grant on every project.
for user in alice bob; do
  grant "$user-own" user "$user" "[$STORAGE]" '["*"]'
done

# ---- the daemon ----
say "Graphit Code daemon on $DAEMON in Broker mode, signed in with a service credential"
graphit() { "$GRAPHIT_BIN" --non-interactive "$@"; }
# Outside any checkout: only the demo project is attached.
cd "$WORK"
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
printf '{"id":"%s","name":"usage-demo","ephemeral":false}\n' "$PROJECT" > "$SRC/.graphit/project.json"
printf '# Demo\n\nThe refunds service.\n' > "$SRC/README.md"
printf '# Refunds\n\nHow refunds work.\n' > "$SRC/docs/refunds.md"
g -C "$SRC" add -A && g -C "$SRC" commit -qm A
graphit init --project-dir "$SRC" > "$WORK/init.out" 2>&1 || fail "init: $(cat "$WORK/init.out")"
# The detached daemon init started logs nowhere: run it in the foreground with warnings logged.
graphit daemon stop >/dev/null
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

# `mcp_call <tool> <json>`: one tool call through `graphit mcp --stdio`, as an agent makes it.
cat > "$WORK/mcp.py" <<'EOF'
import json, subprocess, sys
binary, cwd, tool, arguments = sys.argv[1:5]
p = subprocess.Popen([binary, 'mcp', '--stdio'], cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def send(message): p.stdin.write(json.dumps(message) + '\n'); p.stdin.flush()
def reply(id):
    for line in p.stdout:
        message = json.loads(line)
        if message.get('id') == id: return message
send({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'check', 'version': '1'}}})
reply(1)
send({'jsonrpc': '2.0', 'method': 'notifications/initialized'})
send({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': tool, 'arguments': json.loads(arguments)}})
result = reply(2)
p.stdin.close(); p.wait(timeout=30)
if 'error' in result or result['result'].get('isError'): sys.exit('tool call failed: %s' % json.dumps(result)[:500])
EOF
mcp_call() { python3 -I "$WORK/mcp.py" "$GRAPHIT_BIN" "$SRC" "$@"; }
usage() { admin GET "/admin/api/v1/usage?days=7"; }
SELECTION="{\"project_dir\":\"$SRC\",\"project_id\":\"$PROJECT\",\"project_version\":\"main\"}"
SEARCH="{\"text\":\"refunds\",\"scope\":\"project\",\"project\":\"$SRC\"}"
start_daemon() {
  (cd "$SRC" && RUST_LOG=warn "$GRAPHIT_BIN" --non-interactive daemon foreground >> "$WORK/daemon.log" 2>&1 &)
  for _ in $(seq 60); do curl -fs "$DAEMON/auth/providers" >/dev/null 2>&1 && break; sleep 1; done
}
# Stopping the daemon sends what it counted.
stop_daemon() {
  graphit daemon stop >/dev/null
  for _ in $(seq 30); do curl -fs "$DAEMON/healthz" >/dev/null 2>&1 || break; sleep 1; done
}

say "default settings: every category, anonymous"
admin GET /admin/api/v1/usage/settings > "$WORK/out"
expect "$(field body < "$WORK/out")" '{"categories": ["installation", "project", "mcp", "web"], "people": false, "retention_days": 365}' "default settings"
start_daemon
mcp_call graphit_search '{"text":"refunds"}' || fail "an MCP search failed"
mcp_call graphit_projects '{}' || fail "an MCP projects call failed"
web login alice > /dev/null || fail "alice could not sign in"
web call alice /api/search "$SEARCH" > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice searches: $(cat "$WORK/out")"
web call alice /api/answers/list "{\"selection\":$SELECTION,\"input\":{}}" > /dev/null
stop_daemon
usage > "$WORK/usage1.json"
python3 -I - "$WORK/usage1.json" "$INSTALLATION" "$PROJECT" <<'PY' || fail "first report: $(cat "$WORK/usage1.json")"
import json, sys
d = json.load(open(sys.argv[1])); assert d["status"] == 200, d
u, installation, project = d["body"], sys.argv[2], sys.argv[3]
inst = {i["id"]: i for i in u["installations"]}
assert list(inst) == [installation], inst
assert inst[installation]["kind"] == "server" and inst[installation]["person"] is None, inst
assert [p["id"] for p in u["projects"]] == [project] and u["projects"][0]["name"] == "usage-demo", u["projects"]
events = {(e["category"], e["event"], e["detail"]): e["count"] for e in u["events"]}
# graphit init's daemon and ours: each start was reported with its stop.
starts = events.get(("installation", "daemon_start", ""), 0)
assert starts >= 2 and events.get(("installation", "daemon_stop", "")) == starts, events
assert events.get(("project", "project_register", ""), 0) >= 1, events
open(sys.argv[1] + ".starts", "w").write(str(starts))
assert any(k[0] == "project" and k[1] == "index" for k in events), events
# Tools are counted by their catalogue name, without the brand prefix.
assert events.get(("mcp", "tool_call", "search")) == 1, events
assert events.get(("mcp", "tool_call", "projects")) == 1, events
assert events.get(("web", "api_call", "search"), 0) == 1, events
assert events.get(("web", "api_call", "answers/list"), 0) == 1, events
assert u["people"] == [] and u["totals"]["people"] == 0, u["people"]
print("first report:", u["totals"], "| events:", sorted(events.items())[:12])
PY
[ "$(python3 -I -c 'import sqlite3,sys; print(sqlite3.connect(sys.argv[1]).execute("SELECT COUNT(*) FROM usage_counts WHERE person<>\x27\x27").fetchone()[0])' "$WORK/broker/broker.db")" = 0 ] \
  || fail "an anonymous report stored a person"

say "the administrator keeps only MCP and web calls, naming people"
admin PUT /admin/api/v1/usage/settings '{"categories":["mcp","web"],"people":true,"retention_days":30}' > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "save settings: $(cat "$WORK/out")"
start_daemon
for user in alice bob; do
  web login "$user" > /dev/null || fail "$user could not sign in again"
  web call "$user" /api/search "$SEARCH" > /dev/null
done
web call bob /api/search "$SEARCH" > /dev/null
mcp_call graphit_search '{"text":"refunds"}' || fail "the second MCP search failed"
stop_daemon
usage > "$WORK/usage2.json"
python3 -I - "$WORK/usage2.json" "$(cat "$WORK/usage1.json.starts")" <<'PY' || fail "second report: $(cat "$WORK/usage2.json")"
import json, sys
u = json.load(open(sys.argv[1]))["body"]
events = {(e["category"], e["event"], e["detail"]): e["count"] for e in u["events"]}
# Installation events were not kept this time: still the first run's.
assert events.get(("installation", "daemon_start", "")) == int(sys.argv[2]), events
assert events.get(("web", "api_call", "search")) == 4, events
assert events.get(("mcp", "tool_call", "search")) == 2, events
people = {p["name"]: p["events"] for p in u["people"]}
assert set(people) == {"alice", "bob"}, people
assert people["alice"].get("web") == 1 and people["bob"].get("web") == 2, people
print("people:", people)
PY

grep -q "$(cat "$WORK/server/credential")" "$WORK/broker.log" "$GRAPHIT_GLOBAL_DIR"/logs/* 2>/dev/null \
  && fail "the service credential reached a log"
say "PASS: usage reported to the Broker (Broker $("$BROKER_BIN" --version 2>/dev/null || echo ?), Code $("$GRAPHIT_BIN" --version 2>/dev/null || echo ?))"
