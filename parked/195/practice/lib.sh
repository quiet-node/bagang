# Helpers of the practice run (#195). Sourced by bank.sh and new_machine.sh. Works with bash 3.2.
# $1: the program. $2: the folder with Plaid's made-up answers. $3: the folder that goes to the other machine.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BAGANG="$1"; FIXTURES="$2"; HANDOVER="$3"
WORK="$(mktemp -d)"
export BAGANG_DATA_DIR="$WORK/data"
server=""; plaid=""
trap 'kill $server $plaid 2> /dev/null || true' EXIT
PERIOD="--from 2026-11-01 --to 2026-12-31"

failed=0
clock() { echo "TIME $(python3 -I -c 'import datetime; print(datetime.datetime.now().isoformat(timespec="milliseconds"))') $*"; }
# A wrong answer is written down and the run goes on, so one run shows every fault. Only stop ends it.
fail() { failed=1; echo "PRACTICE FAIL $*"; echo "::error::$*"; echo "--- calls to the made-up Plaid"; tail -n 15 "$WORK/calls.log"; echo "--- server"; tail -n 15 "$WORK/server.log"; }
stop() { fail "$*"; exit 1; }
pass() { echo "PRACTICE DONE $*"; }
field() { python3 -I -c 'import json, sys
value = json.load(sys.stdin)
for part in sys.argv[1].split("."): value = value[part]
print(value if isinstance(value, str) else json.dumps(value))' "$1"; }
check() { python3 -I "$HERE/check.py" "$@"; }
scene() { echo "$1" > "$WORK/scene"; echo "scene: $1"; }
calls() { grep -c "^$1 " "$WORK/calls.log" || true; }

start_plaid() {
  scene "$1"; : > "$WORK/calls.log"; : > "$WORK/server.log"
  clock "made-up Plaid started"
  python3 -I "$HERE/stand_in.py" "$FIXTURES" "$WORK/scene" "$WORK/calls.log" & plaid=$!
  for _ in $(seq 60); do curl -s -o /dev/null http://127.0.0.1:9000/ && break; sleep 0.5; done
  curl -s -o /dev/null http://127.0.0.1:9000/ || stop "the made-up Plaid does not answer"
  clock "made-up Plaid gave its first answer"
  mkdir -m 700 "$BAGANG_DATA_DIR"
  echo '{"port": 12511, "plaid_stand_in": "127.0.0.1:9000"}' > "$BAGANG_DATA_DIR/settings.json"
}
start_server() {
  "$BAGANG" serve >> "$WORK/server.log" 2>&1 & server=$!
  for _ in $(seq 60); do "$BAGANG" status > /dev/null 2>&1 && return 0; sleep 0.5; done
  stop "the server does not answer"
}
stop_server() {
  kill "$server"
  for _ in $(seq 60); do kill -0 "$server" 2> /dev/null || return 0; sleep 0.5; done
  stop "the server did not stop"
}
store_keys() { clock "bank keys called"; printf 'sandbox\nmade-up-client-id\nmade-up-plaid-secret\n' | "$BAGANG" bank keys; }
new_key() {
  BAGANG_API_KEY="$("$BAGANG" key create "$1" --kind read-only | field data.key)"
  echo "::add-mask::$BAGANG_API_KEY"
  export BAGANG_API_KEY
}
# Waits until the counted purchases are exactly the amounts given. The engine reads again 2 minutes after its last read.
until_purchases() {
  for _ in $(seq 100); do
    if said="$("$BAGANG" find | check purchases "$@" 2>&1)"; then echo "counted purchases $said"; return 0; fi
    sleep 3
  done
  fail "purchases: $said"
}
until_connection() {
  for _ in $(seq 100); do
    if said="$("$BAGANG" sync-status --owner | check connection "$@" 2>&1)"; then echo "connection $said"; return 0; fi
    sleep 3
  done
  fail "connection: $said"
}
# Waits until the bank was read again after the count of reads given.
until_read_after() {
  for _ in $(seq 100); do [ "$(calls /transactions/sync)" -gt "$1" ] && return 0; sleep 3; done
  fail "no new read of the bank"
}
expect_overview() { "$BAGANG" overview $PERIOD | check overview "$@" || { "$BAGANG" overview $PERIOD; fail "overview"; }; }
expect_refused() { "$BAGANG" sync-status --owner | check refused "$1" || fail "refused purchases in sync-status"; }
finish() { stop_server; kill "$plaid"; ! grep -rqF made-up-plaid-secret "$WORK/server.log" || fail "the secret is in the log"; [ "$failed" = 0 ] || exit 1; echo "PRACTICE OK   everything as expected"; }
