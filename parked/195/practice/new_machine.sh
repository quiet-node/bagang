# The backup of the other machine, with a connected bank in it, in an empty folder of this one (#195).
. "$(dirname "$0")/lib.sh"
start_plaid posts
start_server
out="$("$BAGANG" restore "$HANDOVER/practice.db" | tail -n 1)"
echo "$out"
[ "$(printf '%s' "$out" | field data.bank_keys_warning)" != null ] || fail "no word that the Plaid keys are missing"
new_key new-machine
until_purchases 7210 -150000
expect_overview 0 -142790 2 1
expect_refused 1
[ "$(calls /transactions/sync)" = 0 ] || fail "the bank was read without keys"
pass "restored on another machine: every purchase there, the missing keys are named"

store_keys
until_purchases 7210 -150000 2834
expect_overview 0 -139956 3 0
"$BAGANG" sync-status --owner | check connection 1 error=null needs_repair=false || fail "state after the first read"
[ "$(calls /item/public_token/exchange)" = 0 ] || fail "the bank was connected again"
pass "the next read goes on from the backup: the purchase that posted meanwhile counts once"
finish
