# (a), (b), (d), (e) with a development build of main. $1: that program. $2: the folder for the backup that goes to another machine.
. "$(dirname "$0")/lib.sh"
MAIN="$1"
OUT="$2"
cd "$HOME"
mkdir -m 700 "$HOME/bagang-installed"
echo '{"port": 12540}' > "$HOME/bagang-installed/settings.json"
export BAGANG_DATA_DIR="$HOME/bagang-installed"
service_env "$BAGANG_DATA_DIR"
install_main "$MAIN"
has "$out" "the server is started and starts again at each login." "install of main"
export PATH="$HOME/.local/bin:$PATH"
bagang status
cmp "$MAIN" "$HOME/.local/bin/bagang" || fail "another program is installed"
pass "(a) install.sh with a build of main in its place, server started as a service"

readme "mkdir -m 700 ~/bagang-sandbox && echo '{\"port\": 12508}' > ~/bagang-sandbox/settings.json"
BAGANG_DATA_DIR=~/bagang-sandbox bagang serve > practice.log 2>&1 &
practice=$!
readme 'export BAGANG_DATA_DIR=~/bagang-sandbox'
wait_status bagang
cat practice.log
grep -q 'listening on 127.0.0.1:12508' practice.log || fail "no listening line"
readme 'bagang status'
in_readme 'bagang bank connect'
out="$(bagang bank connect 2>&1 < /dev/null || true)"; echo "$out"; has "$out" "Enter the two Plaid keys from the Keys page of the Plaid dashboard." "bank connect without keys"; has "$out" "nothing was stored" "bank connect without keys"
readme 'bagang account list'
readme 'bagang sync-status --owner'
in_readme 'bagang key create my-agent --kind read-only'
new_key bagang my-agent read-only
read -rs BAGANG_API_KEY <<< "$KEY"
readme 'export BAGANG_API_KEY'
readme 'bagang find'
readme 'bagang overview --from 2026-12-01 --to 2026-12-31'
readme 'bagang key list'
pass "(b) README steps 1, 2, 5, 6 with main, up to the Plaid keys"

mkdir -p agent-folder
python3 -I "$HERE/mcp.py" "$README" agent-folder 12508
bash "$HERE/claude.sh" "$HOME/agent-folder"
pass "(e) agent key and MCP with main"

# Data for the restore on another machine.
new_key bagang full-agent full
full="$KEY"
BAGANG_API_KEY="$full" bagang category create "Coffee shops" --kind spending
BAGANG_API_KEY="$full" bagang category create "Side gigs" --kind income
bagang request approve 1
bagang request decline 2
new_key bagang gone-agent read-only
bagang key remove 3
out="$(readme 'bagang backup' | tail -n 1)"; echo "$out"
file="$(printf '%s' "$out" | field data.file)"
dump "$BAGANG_DATA_DIR/bagang.db" "$OUT/expected.json"
cp "$file" "$OUT/"
bagang restore "$file"
dump "$BAGANG_DATA_DIR/bagang.db" here.json
compare "$OUT/expected.json" here.json
pass "(d) backup, and restore on the same machine, with main"
stop_pid "$practice"
