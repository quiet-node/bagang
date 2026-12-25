# (a) the installer's own upgrade, v0.0.1 to v0.0.2, and (c) the data of v0.0.2 opened by main. $1: main's development build.
. "$(dirname "$0")/lib.sh"
MAIN="$1"
cd "$HOME"
in_readme 'sh -s -- v0.0.2'
curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh -s -- v0.0.1
export PATH="$HOME/.local/bin:$PATH"
OLD="$HOME/.local/bin/bagang"
bagang status
new_key bagang sorter-agent sorter
new_key bagang reader-agent read-only
new_key bagang full-agent full
full="$KEY"
BAGANG_API_KEY="$full" bagang category create "Coffee shops" --kind spending
bagang key remove 2
dump "$DEFAULT_DATA/bagang.db" v1.json

install_newest "install over v0.0.1"
out2="$(bagang key list 2>&1 || true)"; echo "$out2"; has "$out2" "version_mismatch" "before the restart"
printed_restart
wait_status bagang
out="$(bagang status)"; echo "$out"; has "$out" '"version":"0.0.2"' "after the restart"
dump "$DEFAULT_DATA/bagang.db" v2-start.json
compare v1.json v2-start.json
ls "$DEFAULT_DATA/backups"
pass "(a) the installer's upgrade v0.0.1 to v0.0.2, nothing lost"

# More data, made by v0.0.2.
new_key bagang second-reader read-only
reader="$KEY"
BAGANG_API_KEY="$full" bagang category create "Side gigs" --kind income
BAGANG_API_KEY="$full" bagang history > /dev/null
made="$(bagang backup | field data.file)"
cp "$OLD" "$HOME/bagang-v0.0.2"
bash "$HERE/remove.sh"
for _ in $(seq 40); do pgrep -x bagang > /dev/null || break; sleep 0.5; done
! pgrep -x bagang || fail "the server still runs after Remove"
[ ! -e "$DEFAULT_DATA/bagang.db-wal" ] || echo "note: a -wal file is left"

# A copy of the folder, with a port of its own, for the development build of main.
cp -Rp "$DEFAULT_DATA" "$HOME/bagang-upgrade"
echo '{"port": 12530}' > "$HOME/bagang-upgrade/settings.json"
export BAGANG_DATA_DIR="$HOME/bagang-upgrade"
dump "$BAGANG_DATA_DIR/bagang.db" v2.json
"$MAIN" serve > upgrade.log 2>&1 &
server=$!
wait_status "$MAIN"
cat upgrade.log
"$MAIN" status
dump "$BAGANG_DATA_DIR/bagang.db" main.json
compare v2.json main.json
"$MAIN" key list
BAGANG_API_KEY="$reader" "$MAIN" history > history.json
echo "entries in history: $(field data.total < history.json 2>/dev/null || echo unknown)"
BAGANG_API_KEY="$reader" "$MAIN" find
"$MAIN" request list
ls -l "$BAGANG_DATA_DIR/backups"
before="$(ls "$BAGANG_DATA_DIR"/backups/bagang-before-upgrade-* | sort | tail -n 1)"
[ -f "$before" ] || fail "no backup before the upgrade"
dump "$before" before.json
compare v2.json before.json
pass "(c) a v0.0.2 folder opened by main: nothing lost, backup made"

"$MAIN" request approve 1
"$MAIN" backup
"$MAIN" restore "$before"
dump "$BAGANG_DATA_DIR/bagang.db" restored.json
compare v2.json restored.json
pass "(c) the backup made before the upgrade restores in main"
stop_pid "$server"

# The way back: the old program on the upgraded folder.
"$HOME/bagang-v0.0.2" serve > back.log 2>&1 &
server=$!
wait_status "$HOME/bagang-v0.0.2"
cat back.log
"$HOME/bagang-v0.0.2" status
out="$("$HOME/bagang-v0.0.2" key list 2>&1 || true)"; echo "v0.0.2 on the newer database: $out"
has "$out" '"ok":false' "the older program on a newer database"
"$HOME/bagang-v0.0.2" restore "$before"
BAGANG_API_KEY="$reader" "$HOME/bagang-v0.0.2" history > /dev/null
"$HOME/bagang-v0.0.2" key list
dump "$BAGANG_DATA_DIR/bagang.db" back.json
compare v2.json back.json
# The backup the owner made by hand before the upgrade works as well.
"$HOME/bagang-v0.0.2" restore "$made"
dump "$BAGANG_DATA_DIR/bagang.db" back-made.json
compare v2.json back-made.json
stop_pid "$server"
pass "(c) the way back to v0.0.2 with the backup made before the upgrade"

# The same as the owner does it: installed server, backup, upgrade by install.sh, restart, then the way back by install.sh, restart, restore. Only main's program is a development build here, as v0.0.3 does not exist yet.
cp -Rp "$DEFAULT_DATA" "$HOME/bagang-owner"
echo '{"port": 12531}' > "$HOME/bagang-owner/settings.json"
export BAGANG_DATA_DIR="$HOME/bagang-owner"
service_env "$BAGANG_DATA_DIR"
install_newest "install on the owner's folder"
wait_status bagang
dump "$BAGANG_DATA_DIR/bagang.db" owner-start.json
made="$(bagang backup | field data.file)"
install_main "$MAIN"
printed_restart
wait_status bagang
cmp "$MAIN" "$HOME/.local/bin/bagang" || fail "another program is installed"
bagang status
dump "$BAGANG_DATA_DIR/bagang.db" owner-main.json
compare owner-start.json owner-main.json
[ "$(field version < owner-main.json)" -gt 2 ] || fail "main did not upgrade the database"
pass "(c) installed server upgraded by install.sh to a build of main, nothing lost"
out="$(curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh -s -- v0.0.2 2>&1)"
printf '%s\n' "$out"
printed_restart
wait_status bagang
bagang status
bagang restore "$made"
dump "$BAGANG_DATA_DIR/bagang.db" owner-back.json
compare owner-start.json owner-back.json
[ "$(field version < owner-back.json)" = 2 ] || fail "the database is not the one of v0.0.2"
BAGANG_API_KEY="$reader" bagang history > /dev/null
bagang status
pass "(c) the way back as the owner does it: install.sh v0.0.2, restart, restore"
