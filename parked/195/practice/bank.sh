# One bank from the first sign-in to its removal, with a restart between two reads (#195).
. "$(dirname "$0")/lib.sh"
start_plaid loading
start_server
store_keys
"$BAGANG" bank connect || stop "bank connect"
new_key practice
until_purchases 7210
"$BAGANG" sync-status --owner | check connection 1 error=null needs_repair=false initial_import_running=true || fail "state while the history loads"
pass "connect and first read"

stop_server
before="$(calls /transactions/sync)"
scene complete
start_server
until_purchases 7210 -150000
[ "$(calls /transactions/sync)" -gt "$before" ] || fail "no read after the restart"
pass "server started again between two reads: the new purchase came, nothing twice"

expect_overview 0 -142790 2 1
expect_refused 1
"$BAGANG" sync-status --owner | python3 -I -c 'import json, sys; print(json.dumps(json.load(sys.stdin)["data"]["refused"]))'
pass "a purchase of an unknown account: shown in sync-status, in no total"

mkdir -p "$HANDOVER"
file="$("$BAGANG" backup | tail -n 1 | field data.file)"
cp "$file" "$HANDOVER/practice.db"
pass "backup with a connected bank and a pending purchase"

scene posts
until_purchases 7210 -150000 2834
expect_overview 0 -139956 3 0
pass "the pending purchase posted and counts once"

scene login
until_connection 1 needs_repair=true
"$BAGANG" sync-status --owner | field data.accounts
before="$(calls /transactions/sync)"
"$BAGANG" bank repair 1 || fail "bank repair"
until_read_after "$before"
until_connection 1 needs_repair=false error=null
until_purchases 7210 -150000 2834
pass "the bank asked for a new sign-in, the repair finished, nothing changed twice"

"$BAGANG" bank remove 1 || fail "bank remove"
[ "$(calls /item/remove)" = 1 ] || fail "the connection was not removed at Plaid"
until_purchases 7210 -150000 2834
pass "bank removed, purchases stay"
finish
