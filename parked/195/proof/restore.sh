# (d) A backup from another machine, restored into an empty folder. $1: main's development build. $2: the folder with the backup.
. "$(dirname "$0")/lib.sh"
MAIN="$1"
file="$(ls "$2"/bagang-backup-*.db)"
mkdir -m 700 "$HOME/bagang-new"
echo '{"port": 12550}' > "$HOME/bagang-new/settings.json"
export BAGANG_DATA_DIR="$HOME/bagang-new"
"$MAIN" serve > "$HOME/new.log" 2>&1 &
server=$!
wait_status "$MAIN"
out="$("$MAIN" restore "$file")"; echo "$out"
has "$out" "full-agent" "active_keys"
has "$out" '"bank_keys_warning":null' "no warning without a bank connection"
dump "$BAGANG_DATA_DIR/bagang.db" "$HOME/new.json"
compare "$2/expected.json" "$HOME/new.json"
"$MAIN" key list
new_key "$MAIN" new-machine read-only
BAGANG_API_KEY="$KEY" "$MAIN" history > /dev/null
stop_pid "$server"
"$MAIN" serve >> "$HOME/new.log" 2>&1 &
server=$!
wait_status "$MAIN"
"$MAIN" backup
stop_pid "$server"
pass "(d) restore into an empty folder on another machine, all rows there"
