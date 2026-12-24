#!/usr/bin/env bash
# End-to-end check of each person's own AI credential on a shared Graphit server, on one machine:
#
# - MinIO (S3 with STS) and Dex (the company IdP) in containers (gt-aic-minio, gt-aic-dex);
# - a Graphit Broker (SQLite) that signs people in through Dex and keeps their AI credentials;
# - a Graphit Code daemon in Broker mode with web sign-in, signed in with a service credential,
#   with NO AI credential of its own: a scratch HOME (no agent login) and every AI variable of the
#   caller's shell removed;
# - the real Claude Code and Codex CLIs from PATH.
#
# The walk: alice and bob sign in through Dex. Before anyone saves a credential, an agent run
# finds no credential at all (the server has none). alice saves a Claude subscription token
# (`claude setup-token`), bob a Codex login file (the auth.json of `codex login` with ChatGPT).
# With Claude Code configured, alice's Answer refinement runs with her token and nothing else
# (the agent process's environment is read while it runs), and bob's is refused with
# ai_credential_unusable instead of using anything of the server's; with Codex configured, bob's
# runs with his login file in a private per-run directory (mode 0700, file 0600, gone after the
# run) and alice's is refused. Each process carries only its owner's credential and runs with
# no_new_privs, the mark of the process sandbox (Landlock where the kernel has it). No credential
# reaches a log, the Broker's database in clear, or a browser response.
#
# Usage:
#   BROKER_BIN=/path/to/graphit-broker GRAPHIT_BIN=/path/to/graphit \
#   ALICE_CLAUDE_TOKEN=... BOB_CODEX_AUTH=/path/to/auth.json scripts/check-ai-credentials-broker.sh
# Without ALICE_CLAUDE_TOKEN or BOB_CODEX_AUTH a synthetic credential of the same shape is used:
# the provider then refuses it, which still proves that the run used that person's credential
# and no other, but not that a subscription answers; the result says which ran.
# Optional: WORK, MINIO_IMAGE and KEEP as in scripts/check-answers-broker.sh.
#
# Only the containers gt-aic-minio and gt-aic-dex and the image gt-aic-minio:check are created
# and removed. Ports (loopback only): MinIO 9796, Dex 5796, Broker 8796, daemon 8799, fake
# embeddings 8798.
set -euo pipefail

BASE=debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
GO=golang:1.25-trixie@sha256:2c4c60ef415fbfa5e90300722293bef36c5e63fae17570ce18f580af933dbd73
DEX=ghcr.io/dexidp/dex@sha256:b8469881d3cb3a73001506f0d3aaefecb9c45d2311c1e0f405d8ac538316c59d
HTPASSWD=httpd@sha256:5f1037c652aeef1cba075073b478cccb3427c3926acf939f838f3eba33425b34
MINIO_PKG=github.com/minio/minio@v0.0.0-20251015172955-9e49d5e7a648
MC_PKG=github.com/minio/mc@v0.0.0-20250313080218-cf909e1063a9
MINIO_PORT=9796 DEX_PORT=5796 BROKER_PORT=8796 DAEMON_PORT=8799 EMBED_PORT=8798
BROKER=http://127.0.0.1:$BROKER_PORT DAEMON=http://127.0.0.1:$DAEMON_PORT
ISSUER=http://127.0.0.1:$DEX_PORT/dex
BUCKET=graphit-aic PREFIX=graphit
: "${BROKER_BIN:?set BROKER_BIN to a graphit-broker binary}"
: "${GRAPHIT_BIN:?set GRAPHIT_BIN to a graphit binary}"
BROKER_BIN=$(readlink -f "$BROKER_BIN") GRAPHIT_BIN=$(readlink -f "$GRAPHIT_BIN")
CLAUDE_BIN=$(command -v claude) || { echo "claude is not on PATH" >&2; exit 1; }
CODEX_BIN=$(command -v codex) || { echo "codex is not on PATH" >&2; exit 1; }
WORK=${WORK:-$(mktemp -d "${TMPDIR:-/tmp}/gt-aic.XXXXXX")}
mkdir -p "$WORK" && WORK=$(readlink -f "$WORK")
RUN_ID=gt-aic-$$
GRAPHIT_NAME=$(basename "$GRAPHIT_BIN" | cut -c1-15) BROKER_NAME=$(basename "$BROKER_BIN" | cut -c1-15)
IMAGE=${MINIO_IMAGE:-gt-aic-minio:check}

say() { printf '\n== %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# ---- the two people's credentials (kept in files under WORK, mode 0600) ----
umask 077
mkdir -p "$WORK/secrets"
if [ -n "${ALICE_CLAUDE_TOKEN:-}" ]; then
  printf '%s' "$ALICE_CLAUDE_TOKEN" > "$WORK/secrets/alice"; ALICE_REAL=1
else
  printf 'sk-ant-oat01-%s' "$(od -An -N60 -tx1 /dev/urandom | tr -d ' \n')" > "$WORK/secrets/alice"; ALICE_REAL=0
fi
if [ -n "${BOB_CODEX_AUTH:-}" ]; then
  cp "$BOB_CODEX_AUTH" "$WORK/secrets/bob"; BOB_REAL=1
else
  python3 -I - > "$WORK/secrets/bob" <<'PY'
import base64, json, os, time
b = lambda d: base64.urlsafe_b64encode(json.dumps(d).encode()).rstrip(b"=").decode()
claims = {"exp": int(time.time()) + 3600, "email": "bob@example.invalid",
          "https://api.openai.com/auth": {"chatgpt_account_id": "gt-check", "chatgpt_plan_type": "plus"}}
jwt = b({"alg": "RS256", "typ": "JWT"}) + "." + b(claims) + "." + os.urandom(32).hex()
print(json.dumps({"OPENAI_API_KEY": None, "tokens": {"id_token": jwt, "access_token": jwt,
    "refresh_token": "rt_" + os.urandom(24).hex(), "account_id": "gt-check"},
    "last_refresh": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}))
PY
  BOB_REAL=0
fi
umask 022
# A distinctive piece of each credential, for the leak checks.
ALICE_MARK=$(tail -c 24 "$WORK/secrets/alice")
BOB_MARK=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["tokens"]["refresh_token"][-24:])' "$WORK/secrets/bob")

# ---- cleanup: only what this run created ----
stop_ours() {
  local pid signal=${1:-TERM}
  for pid in /proc/[0-9]*; do
    pid=${pid#/proc/}
    [ "$pid" = "$$" ] && continue
    if { tr '\0' ' ' < "/proc/$pid/cmdline"; } 2>/dev/null | grep -qF "$WORK/" \
      || { tr '\0' '\n' < "/proc/$pid/environ"; } 2>/dev/null | grep -qx "GT_AIC_RUN=$RUN_ID"; then
      case "$(cat "/proc/$pid/comm" 2>/dev/null)" in
        "$GRAPHIT_NAME"|"$BROKER_NAME"|graphit|python3|claude|codex|node) kill -s "$signal" "$pid" 2>/dev/null || true ;;
      esac
    fi
  done
}
cleanup() {
  local status=$?
  if [ "${KEEP:-}" = 1 ]; then
    echo "KEEP=1: leaving gt-aic-minio, gt-aic-dex, processes and $WORK"
    return
  fi
  "$GRAPHIT_BIN" --non-interactive daemon stop >/dev/null 2>&1 || true
  stop_ours TERM
  sleep 2
  stop_ours KILL
  docker rm -f gt-aic-minio gt-aic-dex >/dev/null 2>&1 || true
  [ -n "${MINIO_IMAGE:-}" ] || docker rmi gt-aic-minio:check >/dev/null 2>&1 || true
  if [ "$status" = 0 ]; then rm -rf "$WORK"; else rm -rf "$WORK/secrets"; echo "logs kept in $WORK"; fi
}
trap cleanup EXIT
trap 'exit 143' TERM INT

# Every process this script starts gets a scratch HOME (no agent sign-in), no session bus, the run
# marker and no AI credential of the caller's shell.
export HOME=$WORK/home DBUS_SESSION_BUS_ADDRESS=unix:path=$WORK/no-bus GT_AIC_RUN=$RUN_ID
export GRAPHIT_GLOBAL_DIR=$WORK/install
unset XDG_RUNTIME_DIR SSH_AUTH_SOCK XDG_CONFIG_HOME XDG_DATA_HOME
for name in $(env | sed -n 's/^\(\(AWS\|ANTHROPIC\|OPENAI\|CLAUDE\|CODEX\|COPILOT\|GITHUB\|GH\|GEMINI\|GOOGLE\|AZURE\|VERTEX\|MISTRAL\|KIRO\|FACTORY\|AMP\|AUGMENT\|QODER\|WINDSURF\|OPENROUTER\|DEEPSEEK\|XAI\|GROQ\)_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$name"; done
export PATH="$(dirname "$CLAUDE_BIN"):$(dirname "$CODEX_BIN"):/usr/local/bin:/usr/bin:/bin"
mkdir -p "$HOME" "$WORK/build/minio" "$WORK/broker" "$WORK/server" "$WORK/dex"

# ---- MinIO ----
if [ -z "${MINIO_IMAGE:-}" ]; then
  say "build gt-aic-minio:check from $BASE"
  cat > "$WORK/build/minio/Dockerfile" <<EOF
FROM $GO AS build
RUN GOTOOLCHAIN=local go install $MINIO_PKG && GOTOOLCHAIN=local go install $MC_PKG
FROM $BASE
COPY --from=build /go/bin/minio /go/bin/mc /usr/local/bin/
EOF
  docker build -q --network host -t gt-aic-minio:check "$WORK/build/minio" >/dev/null
fi
say "MinIO ($IMAGE) with the Broker's bucket and its STS caller"
MINIO_PW=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
CALLER_SECRET=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
# On the host network, loopback only: a VPN can break Docker's bridge and published ports.
docker run -d --name gt-aic-minio --network host --entrypoint minio \
  -e MINIO_ROOT_USER=gtroot -e MINIO_ROOT_PASSWORD="$MINIO_PW" -e MINIO_BROWSER=off -e HOME=/tmp \
  "$IMAGE" server /tmp/data --address 127.0.0.1:$MINIO_PORT >/dev/null
mc() { docker exec gt-aic-minio mc --config-dir /tmp/mc "$@"; }
for _ in $(seq 60); do mc alias set gt http://127.0.0.1:$MINIO_PORT gtroot "$MINIO_PW" >/dev/null 2>&1 && break; sleep 1; done
mc mb -q "gt/$BUCKET" >/dev/null
docker exec -i gt-aic-minio sh -c 'cat > /tmp/policy.json' <<EOF
{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["s3:*"],"Resource":["arn:aws:s3:::$BUCKET","arn:aws:s3:::$BUCKET/*"]}]}
EOF
mc admin policy create gt broker /tmp/policy.json >/dev/null
mc admin user add gt gtcaller "$CALLER_SECRET" >/dev/null
mc admin policy attach gt broker --user gtcaller >/dev/null

# ---- Dex: the company IdP, with alice and bob ----
say "Dex on $ISSUER with alice and bob"
DEX_SECRET=$(od -An -N20 -tx1 /dev/urandom | tr -d ' \n')
for user in alice bob; do
  od -An -N12 -tx1 /dev/urandom | tr -d ' \n' > "$WORK/dex/$user-password"
done
hash() { docker run --rm --entrypoint htpasswd "$HTPASSWD" -nbBC 10 x "$(cat "$WORK/dex/$1-password")" | cut -d: -f2-; }
cat > "$WORK/dex/config.yaml" <<EOF
issuer: $ISSUER
storage: {type: memory}
web: {http: 127.0.0.1:$DEX_PORT}
oauth2: {skipApprovalScreen: true, responseTypes: [code]}
enablePasswordDB: true
staticClients:
- id: graphit-broker-web
  name: Graphit Broker
  secret: $DEX_SECRET
  redirectURIs: [$BROKER/oauth/oidc/callback]
staticPasswords:
- {email: alice@example.invalid, username: alice, userID: alice-0001, hash: '$(hash alice)'}
- {email: bob@example.invalid, username: bob, userID: bob-0002, hash: '$(hash bob)'}
EOF
chmod 0644 "$WORK/dex/config.yaml"
docker run -d --name gt-aic-dex --network host -v "$WORK/dex/config.yaml:/etc/dex/config.yaml:ro" \
  "$DEX" dex serve /etc/dex/config.yaml >/dev/null
for _ in $(seq 60); do curl -fs "$ISSUER/.well-known/openid-configuration" >/dev/null 2>&1 && break; sleep 1; done
curl -fs "$ISSUER/.well-known/openid-configuration" >/dev/null || fail "Dex did not start: $(docker logs gt-aic-dex 2>&1 | tail -5)"

# ---- fake embeddings (the daemon indexes the demo project through the Broker) ----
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
say "Broker on $BROKER, signing people in through Dex"
openssl genpkey -algorithm ed25519 -outform DER -out "$WORK/broker/signing.pk8" 2>/dev/null
cat > "$WORK/broker/config.yaml" <<EOF
server: {address: 127.0.0.1:$BROKER_PORT, public_url: $BROKER, shutdown_timeout: 3s}
database: {backend: sqlite, path: $WORK/broker/broker.db, startup_timeout: 10s, operation_timeout: 5s, shutdown_timeout: 3s}
auth:
  audience: storage-api
  kid: gt-key
  pkcs8_file: $WORK/broker/signing.pk8
  pepper: gt-aic-check-only-pepper-0123456789abcdef
  local: {login: {enabled: true}, mfa: {required: false}}
  oidc:
    - id: dex
      enabled: true
      issuer: $ISSUER
      audiences: [graphit-broker-api]
      required_scopes: []
      allowed_algorithms: [RS256]
      access_policy: {type: resource_audience, id_token_audiences: [graphit-broker-web]}
      claims: {subject: sub, username: name, email: email, scope: scope}
      limits: {token_bytes: 16384, response_bytes: 65536, keys: 16, selector_bytes: 512, claim_string_bytes: 2048, profile_json_bytes: 8192, teams: 64}
      request_timeout: 5s
      cache_max_age: 5m
      min_refresh_interval: 30s
      allow_loopback_http: true
      browser_clients:
        - display_name: Company account
          client_id: graphit-broker-web
          client_secret: $DEX_SECRET
          redirect_url: $BROKER/oauth/oidc/callback
          scopes: [profile, email]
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
field() { python3 -I -c 'import json,sys
v=json.loads(sys.stdin.read())
for k in sys.argv[1].split("."):
    v=v[int(k)] if isinstance(v,list) else v.get(k) if isinstance(v,dict) else None
print(v if not isinstance(v,(dict,list)) else json.dumps(v))' "$1"; }
expect() { [ "$1" = "$2" ] || fail "$3: expected '$2', got '$1'"; }

PROJECT=01KCHECK0000000000000000A1
say "the server's service identity (with ai_keys) and the people's grants"
admin POST /admin/api/v1/local-users '{"username":"graphit-server","subject":"graphit-server","kind":"service","name":"Server","email":"","organization":"","teams":[],"roles":[],"enabled":true,"password_change_required":false}' > "$WORK/out"
expect "$(field status < "$WORK/out")" 201 "create the server identity"
admin POST /admin/api/v1/local-users/graphit-server/credentials '{"scopes":[],"expires_in":86400}' > "$WORK/out"
field body.token < "$WORK/out" > "$WORK/server/credential"
chmod 0600 "$WORK/server/credential"
grant() {  # id, access, principal, capabilities (JSON list), projects (JSON list)
  admin POST /admin/api/v1/grants "{\"id\":\"$1\",\"name\":\"$1\",\"access\":\"$2\",\"principal\":\"$3\",\"capabilities\":$4,\"projects\":$5,\"s3_operations\":[]}" > "$WORK/out"
  expect "$(field status < "$WORK/out")" 201 "grant $1"
}
READS='"task:read","memory:read","knowledge:read","ast:read"'
STORAGE='"s3:read","s3:write","s3:publish","s3:delete"'
grant server subject 'local|graphit-server' "[\"hub\",$READS,\"answer:read\",\"task:write\",\"memory:write\",\"knowledge:write\",\"ast:write\",\"answer:write\",$STORAGE,\"presence:read\",\"presence:publish\",\"embeddings\",\"rerank\",\"ai_keys\"]" '["*"]'
# Dex people are named by their username claim, as local ones.
for user in alice bob; do
  grant "$user" user "$user" "[$READS,\"answer:read\",\"answer:write\",$STORAGE,\"embeddings\"]" "[\"$PROJECT\"]"
  grant "$user-own" user "$user" "[$STORAGE]" '["*"]'
done

# ---- the daemon, with no AI credential ----
say "Graphit Code daemon on $DAEMON in Broker mode, with no AI credential"
graphit() { "$GRAPHIT_BIN" --non-interactive "$@"; }
cd "$WORK"
graphit config set --global broker.allow_loopback_http true >/dev/null
graphit config set --global ast.scip.enabled false >/dev/null
graphit config set --global mcp.port "$DAEMON_PORT" >/dev/null
graphit config set --global agent claude >/dev/null
graphit config set --global task.browser \
  "{\"public_origin\":\"$DAEMON\",\"allow_loopback_http\":true,\"live_search\":true}" >/dev/null
graphit provider add company --type broker --broker-endpoint "$BROKER" --mcp-resource "$DAEMON/mcp" >/dev/null
graphit login --provider company --profile company --service-credential-file "$WORK/server/credential" >/dev/null
SRC=$WORK/src
g() { git -c user.name=t -c user.email=t@example.invalid -c init.defaultBranch=main "$@"; }
g init -q "$SRC"
mkdir -p "$SRC/.graphit" "$SRC/docs"
printf '{"id":"%s","name":"aic-demo","ephemeral":false}\n' "$PROJECT" > "$SRC/.graphit/project.json"
printf '# Demo\n\nThe refunds service.\n' > "$SRC/README.md"
printf '# Refunds\n\nRefunds retry three times, then the ledger flags them.\n' > "$SRC/docs/refunds.md"
g -C "$SRC" add -A && g -C "$SRC" commit -qm A
graphit init --project-dir "$SRC" > "$WORK/init.out" 2>&1 || fail "init: $(cat "$WORK/init.out")"
graphit daemon stop >/dev/null
[ ! -e "$HOME/.claude/.credentials.json" ] && [ ! -e "$HOME/.codex/auth.json" ] || fail "the scratch HOME has an agent login"

start_daemon() {
  (cd "$SRC" && RUST_LOG=warn "$GRAPHIT_BIN" --non-interactive daemon foreground >> "$WORK/daemon.log" 2>&1 &)
  for _ in $(seq 60); do curl -fs "$DAEMON/auth/providers" >/dev/null 2>&1 && break; sleep 1; done
}
stop_daemon() {
  graphit daemon stop >/dev/null
  for _ in $(seq 30); do curl -fs "$DAEMON/healthz" >/dev/null 2>&1 || break; sleep 1; done
}

# ---- web sign-in through Dex ----
# `web.py login <user>`: daemon /auth/login -> Broker authorize -> Broker sign-in page, Company
# account -> Dex password form -> Broker callback -> daemon callback; keeps the daemon cookie.
# `web.py call <user> <method> <path> [json]`: one request to the daemon as <user>.
cat > "$WORK/web.py" <<'EOF'
import html, json, os, re, sys, urllib.error, urllib.parse, urllib.request
work, action, user = sys.argv[1:4]
daemon = 'http://127.0.0.1:' + os.environ['DAEMON_PORT']
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args): return None
op = urllib.request.build_opener(NoRedirect)
def send(method, url, body=None, headers={}):
    try:
        resp = op.open(urllib.request.Request(url, method=method, data=body, headers=headers))
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, resp.headers, resp.read()
def cookies(headers, jar):
    for value in headers.get_all('Set-Cookie') or []:
        name, _, rest = value.partition('=')
        jar[name.strip()] = rest.split(';', 1)[0]
def header(jar): return '; '.join('%s=%s' % kv for kv in jar.items() if kv[1])
form = lambda pairs: urllib.parse.urlencode(pairs).encode()
plain = {'Content-Type': 'application/x-www-form-urlencoded'}
path = os.path.join(work, 'web-' + user + '.cookie')
if action == 'login':
    password = open(os.path.join(work, 'dex', user + '-password')).read().strip()
    jar, broker_jar, dex_jar = {}, {}, {}
    st, h, b = send('POST', daemon + '/auth/login', json.dumps({'provider': 'company'}).encode(),
                    {'Content-Type': 'application/json', 'Origin': daemon})
    if st != 200: sys.exit('login start %s %s' % (st, b[:300]))
    cookies(h, jar)
    url = json.loads(b)['authorization_url']
    st, h, b = send('GET', url)
    if st != 303: sys.exit('authorize %s %s' % (st, b[:300]))
    origin = '%s://%s' % urllib.parse.urlsplit(url)[:2]
    login = urllib.parse.urljoin(origin, h['Location'])
    # The Company account link of the Broker's sign-in page.
    st, h, b = send('GET', login)
    link = re.search(rb'<a class="provider" href="([^"]+)"', b)
    if st != 200 or not link: sys.exit('sign-in page %s %s' % (st, b[:300]))
    st, h, b = send('GET', urllib.parse.urljoin(origin, html.unescape(link.group(1).decode())))
    if st not in (302, 303): sys.exit('upstream start %s %s' % (st, b[:600]))
    cookies(h, broker_jar)
    dex = h['Location']
    # Dex: its password connector's form, then the code back to the Broker.
    while True:
        st, h, b = send('GET', dex, None, {'Cookie': header(dex_jar)})
        cookies(h, dex_jar)
        if st in (302, 303):
            dex = urllib.parse.urljoin(dex, h['Location']); continue
        break
    if st != 200: sys.exit('dex login page %s %s' % (st, b[:300]))
    action_url = urllib.parse.urljoin(dex, re.search(rb'<form[^>]*action="([^"]*)"', b).group(1).decode().replace('&amp;', '&'))
    st, h, b = send('POST', action_url, form([('login', user + '@example.invalid'), ('password', password)]),
                    {**plain, 'Cookie': header(dex_jar)})
    cookies(h, dex_jar)
    while st in (302, 303) and not h['Location'].startswith(origin + '/oauth/oidc/callback'):
        action_url = urllib.parse.urljoin(action_url, h['Location'])
        st, h, b = send('GET', action_url, None, {'Cookie': header(dex_jar)})
        cookies(h, dex_jar)
    if st not in (302, 303): sys.exit('dex password %s %s' % (st, b[:600]))
    st, h, b = send('GET', h['Location'], None, {'Cookie': header(broker_jar)})
    if st not in (302, 303): sys.exit('broker callback %s %s' % (st, b[:600]))
    callback = urllib.parse.urljoin(origin, h['Location'])
    if not callback.startswith(daemon + '/auth/callback'): sys.exit('unexpected redirect %s' % callback)
    st, h, b = send('GET', callback, None, {'Cookie': header(jar)})
    cookies(h, jar)
    if st not in (302, 303, 307): sys.exit('daemon callback %s %s' % (st, b[:300]))
    st, h, b = send('GET', daemon + '/auth/session', None, {'Cookie': header(jar), 'Origin': daemon})
    if st != 200: sys.exit('session %s %s' % (st, b[:300]))
    json.dump(jar, open(path, 'w'))
    print(b.decode())
else:
    jar = json.load(open(path))
    method, target = sys.argv[4], sys.argv[5]
    body = sys.stdin.buffer.read() if len(sys.argv) > 6 and sys.argv[6] == '-' else (sys.argv[6].encode() if len(sys.argv) > 6 else None)
    st, h, b = send(method, daemon + target, body,
                    {'Content-Type': 'application/json', 'Origin': daemon, 'Cookie': header(jar)})
    try: parsed = json.loads(b) if b else None
    except ValueError: parsed = b.decode(errors='replace')[:500]
    print(json.dumps({'status': st, 'body': parsed}))
EOF
web() { python3 -I "$WORK/web.py" "$WORK" "$@"; }

# `refine <user> <answer id>`: one Answer refinement as <user>, followed until it ends; prints the
# final status. While it runs, the agent processes started for it are recorded in WORK/procs-<user>:
# for each, its environment and, for a CODEX_HOME, the directory and file modes.
cat > "$WORK/refine.py" <<'EOF'
import json, os, subprocess, sys, time
work, user, answer, run_id, mark_file = sys.argv[1:6]
def web(method, path, body=None):
    args = [sys.executable, '-I', os.path.join(work, 'web.py'), work, 'call', user, method, path]
    if body is not None: args.append(json.dumps(body))
    return json.loads(subprocess.run(args, capture_output=True, text=True, check=True).stdout)
request = {'input': {'id': answer, 'scope': 'user', 'intent': 'ask',
           'instruction': 'Reply with the single word READY and change nothing.'}}
procs = os.path.join(work, 'procs-' + user + '.json')
json.dump([], open(procs, 'w'))
started = web('POST', '/api/answers/refine', request)
if started['status'] not in (200, 202):
    print(json.dumps(started)); sys.exit(0)
request['input']['turn_id'] = started['body']['turn_id']
seen, deadline, status = {}, time.time() + 420, started
while time.time() < deadline:
    for pid in os.listdir('/proc'):
        if not pid.isdigit() or pid in seen: continue
        try:
            comm = open('/proc/%s/comm' % pid).read().strip()
            env = open('/proc/%s/environ' % pid, 'rb').read().split(b'\0')
        except OSError: continue
        if comm not in ('claude', 'codex', 'node') or ('GT_AIC_RUN=' + run_id).encode() not in env: continue
        env = dict(e.decode(errors='replace').split('=', 1) for e in env if b'=' in e)
        nnp = next((l.split()[1] for l in open('/proc/%s/status' % pid) if l.startswith('NoNewPrivs:')), '?')
        info = {'comm': comm, 'env': env, 'no_new_privs': nnp}
        home = env.get('CODEX_HOME')
        if home and os.path.isdir(home):
            info['codex_home_mode'] = oct(os.stat(home).st_mode & 0o777)
            auth = os.path.join(home, 'auth.json')
            if os.path.exists(auth):
                info['auth_mode'] = oct(os.stat(auth).st_mode & 0o777)
                info['auth_same'] = open(auth).read().strip() == open(mark_file).read().strip()
        seen[pid] = info
    status = web('POST', '/api/answers/refine', request)
    if status['status'] == 200 and status['body'].get('state') != 'running': break
    time.sleep(0.2)
json.dump(list(seen.values()), open(procs, 'w'))
print(json.dumps(status))
EOF
refine() { python3 -I "$WORK/refine.py" "$WORK" "$1" "$2" "$RUN_ID" "$WORK/secrets/$1"; }

# The daemon log lines written since `mark` was called: the agent's own error of the last run.
mark() { wc -l < "$WORK/daemon.log" 2>/dev/null || echo 0; }
since() { tail -n "+$(( $1 + 1 ))" "$WORK/daemon.log"; }
# Whether a run failed because the provider refused the credential (a synthetic one): a 401.
refused_by_provider() { grep -Eq 'agent failed: .*(401|[Uu]nauthori[sz]ed)' <<<"$1"; }

start_daemon
say "alice and bob sign in through Dex"
for user in alice bob; do
  web login "$user" > "$WORK/session-$user.json" || fail "$user could not sign in through Dex"
  expect "$(field username < "$WORK/session-$user.json")" "$user" "$user's username"
done

say "alice and bob each save a private Answer"
for user in alice bob; do
  web call "$user" POST /api/user-answers/save "{\"input\":{\"question\":\"How are refunds retried?\",\"document\":\"Refunds retry three times.\"}}" > "$WORK/out"
  expect "$(field status < "$WORK/out")" 200 "$user saves an Answer: $(cat "$WORK/out")"
  field body.id < "$WORK/out" > "$WORK/answer-$user"
done

say "nobody has saved a credential: the server has none to run the agent with"
LINE=$(mark)
refine alice "$(cat "$WORK/answer-alice")" > "$WORK/out"
[ "$(field body.state < "$WORK/out")" = failed ] || fail "a run without any credential did not fail: $(cat "$WORK/out")"
since "$LINE" | grep -q 'agent failed: Not logged in' || fail "the credential-less run did not fail for want of a login: $(since "$LINE" | tail -3)"
python3 -I - "$WORK/procs-alice.json" <<'PY' || fail "the credential-less run had a credential"
import json, sys
for p in json.load(open(sys.argv[1])):
    bad = [k for k in p['env'] if k in ('ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN', 'OPENAI_API_KEY', 'CODEX_ACCESS_TOKEN')]
    assert not bad, bad
PY

say "alice saves a Claude subscription token, bob a Codex login file"
web call alice GET /api/ai-keys > "$WORK/keys-alice.json"
python3 -I - "$WORK/keys-alice.json" <<'PY' || fail "the AI keys list: $(cat "$WORK/keys-alice.json")"
import json, sys
d = json.load(open(sys.argv[1])); assert d['status'] == 200, d
b = d['body']; assert b['keys'] == [], b['keys']
assert {'provider': 'anthropic', 'kind': 'subscription_token'} in b['agent']['accepts'], b['agent']
choices = {(c['provider'], c['kind']) for c in b['choices']}
assert ('openai', 'auth_file') in choices and ('anthropic', 'subscription_token') in choices, choices
PY
python3 -I -c 'import json,sys; print(json.dumps({"kind":"subscription_token","key":open(sys.argv[1]).read()}))' "$WORK/secrets/alice" \
  | web call alice PUT /api/ai-keys/anthropic - > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "alice saves her token: $(cat "$WORK/out")"
python3 -I -c 'import json,sys; print(json.dumps({"kind":"auth_file","key":open(sys.argv[1]).read()}))' "$WORK/secrets/bob" \
  | web call bob PUT /api/ai-keys/openai - > "$WORK/out"
expect "$(field status < "$WORK/out")" 200 "bob saves his login file: $(cat "$WORK/out")"
web call alice GET /api/ai-keys > "$WORK/keys-alice.json"
web call bob GET /api/ai-keys > "$WORK/keys-bob.json"
python3 -I - "$WORK/keys-alice.json" "$WORK/keys-bob.json" "$WORK/secrets/alice" <<'PY' || fail "saved credentials: $(cat "$WORK/keys-alice.json" "$WORK/keys-bob.json")"
import json, sys
alice, bob = (json.load(open(p))['body'] for p in sys.argv[1:3])
token = open(sys.argv[3]).read()
assert [(k['provider'], k['kind']) for k in alice['keys']] == [('anthropic', 'subscription_token')], alice['keys']
assert alice['keys'][0]['hint'] == token[-4:], alice['keys']
assert [(k['provider'], k['kind']) for k in bob['keys']] == [('openai', 'auth_file')], bob['keys']
assert len(bob['keys'][0]['hint']) == 4, bob['keys']
PY
grep -qF "$ALICE_MARK" "$WORK/keys-alice.json" "$WORK/keys-bob.json" && fail "a credential came back to a browser"
python3 -I - "$WORK/broker/broker.db" "$ALICE_MARK" "$BOB_MARK" <<'PY' || fail "a credential is stored in clear"
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
rows = db.execute('SELECT owner, provider, kind, secret_ciphertext FROM ai_credentials').fetchall()
assert sorted(r[2] for r in rows) == ['auth_file', 'subscription_token'], rows
for r in rows:
    assert sys.argv[2] not in r[3] and sys.argv[3] not in r[3], 'clear text in ' + r[1]
PY

say "Claude Code configured: alice's run uses her token alone, bob's is refused"
LINE=$(mark)
refine alice "$(cat "$WORK/answer-alice")" > "$WORK/run-alice.json"
python3 -I - "$WORK/procs-alice.json" "$WORK/secrets/alice" "$BOB_MARK" <<'PY' || fail "alice's Claude run: $(cat "$WORK/run-alice.json")"
import json, sys
procs = [p for p in json.load(open(sys.argv[1])) if 'CLAUDE_CODE_OAUTH_TOKEN' in p['env']]
assert procs, 'no Claude process with her token was seen'
token = open(sys.argv[2]).read()
for p in procs:
    env = p['env']
    assert env['CLAUDE_CODE_OAUTH_TOKEN'] == token, 'another token'
    for name in ('ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'OPENAI_API_KEY', 'CODEX_ACCESS_TOKEN', 'CODEX_HOME', 'AWS_ACCESS_KEY_ID'):
        assert name not in env, name
    assert not any(sys.argv[3] in v for v in env.values()), "bob's credential"
    assert p['no_new_privs'] == '1', 'not sandboxed'
print('alice: %d Claude process(es), her token only, sandboxed' % len(procs))
PY
ALICE_STATE=$(field body.state < "$WORK/run-alice.json")
if [ "$ALICE_REAL" = 1 ]; then
  [ "$ALICE_STATE" = completed ] || fail "alice's subscription did not answer: $(cat "$WORK/run-alice.json")"
else
  [ "$ALICE_STATE" = failed ] && refused_by_provider "$(since "$LINE")" \
    || fail "alice's synthetic token did not fail at the provider: $(cat "$WORK/run-alice.json")"
fi
refine bob "$(cat "$WORK/answer-bob")" > "$WORK/out"
expect "$(field status < "$WORK/out")" 409 "bob's run with Claude Code: $(cat "$WORK/out")"
expect "$(field body.error.code < "$WORK/out")" ai_credential_unusable "bob's refusal"
[ "$(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))))' "$WORK/procs-bob.json")" = 0 ] \
  || fail "an agent started for bob although his credential does not fit"
web call bob GET /api/ai-keys > "$WORK/out"
python3 -I -c 'import json,sys; b=json.load(open(sys.argv[1]))["body"]; assert b["agent"]["binding"]=="claude", b["agent"]' "$WORK/out" \
  || fail "the AI keys list does not name the configured agent: $(cat "$WORK/out")"

say "Codex configured: bob's run uses his login file in a private directory, alice's is refused"
stop_daemon
graphit config set --global agent codex >/dev/null
start_daemon
for user in alice bob; do web login "$user" > /dev/null || fail "$user could not sign in again"; done
LINE=$(mark)
refine bob "$(cat "$WORK/answer-bob")" > "$WORK/run-bob.json"
python3 -I - "$WORK/procs-bob.json" "$ALICE_MARK" <<'PY' || fail "bob's Codex run: $(cat "$WORK/run-bob.json")"
import json, os, sys
procs = [p for p in json.load(open(sys.argv[1])) if p['comm'] == 'codex' or 'CODEX_HOME' in p['env']]
assert procs, 'no Codex process was seen'
homes = set()
for p in procs:
    env = p['env']
    for name in ('OPENAI_API_KEY', 'CODEX_ACCESS_TOKEN', 'ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN', 'AWS_ACCESS_KEY_ID'):
        assert name not in env, name
    assert not any(sys.argv[2] in v for v in env.values()), "alice's token"
    assert p['no_new_privs'] == '1', 'not sandboxed'
    home = env.get('CODEX_HOME')
    if home:
        homes.add(home)
        assert 'graphit-agent-credentials-' in home, home
        if 'codex_home_mode' in p:
            assert p['codex_home_mode'] == '0o700', p['codex_home_mode']
        if 'auth_mode' in p:
            assert p['auth_mode'] == '0o600' and p['auth_same'], p
assert homes, 'no CODEX_HOME'
for home in homes:
    assert not os.path.exists(home), 'the per-run directory outlived the run: ' + home
print('bob: %d Codex process(es) in %s, removed after the run' % (len(procs), sorted(homes)))
PY
BOB_STATE=$(field body.state < "$WORK/run-bob.json")
if [ "$BOB_REAL" = 1 ]; then
  [ "$BOB_STATE" = completed ] || fail "bob's subscription did not answer: $(cat "$WORK/run-bob.json")"
else
  [ "$BOB_STATE" = failed ] && refused_by_provider "$(since "$LINE")" \
    || fail "bob's synthetic login did not fail at the provider: $(cat "$WORK/run-bob.json")"
fi
refine alice "$(cat "$WORK/answer-alice")" > "$WORK/out"
expect "$(field status < "$WORK/out")" 409 "alice's run with Codex: $(cat "$WORK/out")"
expect "$(field body.error.code < "$WORK/out")" ai_credential_unusable "alice's refusal"
stop_daemon

say "no credential reached a log or the installation's disk"
for mark in "$ALICE_MARK" "$BOB_MARK"; do
  grep -rqF "$mark" "$WORK/broker.log" "$WORK/daemon.log" "$GRAPHIT_GLOBAL_DIR" "$HOME" 2>/dev/null \
    && fail "a credential was written to a log or to disk: $(grep -rlF "$mark" "$WORK/broker.log" "$WORK/daemon.log" "$GRAPHIT_GLOBAL_DIR" "$HOME" 2>/dev/null | head -3)"
done
grep -q "$(cat "$WORK/server/credential")" "$WORK/broker.log" "$WORK/daemon.log" 2>/dev/null \
  && fail "the service credential reached a log"

verdict() { [ "$1" = 1 ] && echo "answered with a real subscription" || echo "synthetic credential, refused by the provider"; }
say "PASS: each person's own AI credential (alice/Claude: $(verdict "$ALICE_REAL"); bob/Codex: $(verdict "$BOB_REAL")); Broker $("$BROKER_BIN" --version 2>/dev/null || echo ?), Code $("$GRAPHIT_BIN" --version 2>/dev/null || echo ?), Claude Code $("$CLAUDE_BIN" --version 2>/dev/null | head -1), Codex $("$CODEX_BIN" --version 2>/dev/null | head -1)"
