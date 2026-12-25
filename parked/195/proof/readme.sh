# (a), (b), (e) with the newest release: the README word for word on a new machine.
. "$(dirname "$0")/lib.sh"
cd "$HOME"
in_readme "$INSTALL"
install_newest "install"
has "$out" "installed v0.0.2 as $HOME/.local/bin/bagang" "install"
has "$out" "the server is started and starts again at each login." "install"
if printf '%s\n' "$out" | grep -q 'to PATH to run bagang by name'; then
  if [ "$OS" = Darwin ]; then
    readme "echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zshrc"
    zsh -ic 'command -v bagang' || fail "a new terminal does not find bagang"
  else
    echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
    bash -ic 'command -v bagang' 2>/dev/null || fail "a new terminal does not find bagang"
  fi
  pass "the PATH step"
else
  fail "the PATH hint was not shown although PATH has no ~/.local/bin"
fi
export PATH="$HOME/.local/bin:$PATH"
[ "$OS" = Darwin ] || readme 'loginctl enable-linger "$USER"'
out="$(readme 'bagang status' | tail -n 1)"; echo "$out"
has "$out" '"version":"0.0.2"' "status"
pass "(a) install.sh word for word, v0.0.2"

readme "mkdir -m 700 ~/bagang-sandbox && echo '{\"port\": 12508}' > ~/bagang-sandbox/settings.json"
in_readme 'BAGANG_DATA_DIR=~/bagang-sandbox bagang serve'
BAGANG_DATA_DIR=~/bagang-sandbox bagang serve > practice.log 2>&1 &
practice=$!
readme 'export BAGANG_DATA_DIR=~/bagang-sandbox'
wait_status bagang
cat practice.log
grep -q 'listening on 127.0.0.1:12508' practice.log || fail "no listening line"
readme 'echo "$BAGANG_DATA_DIR"'
readme 'bagang status'
out="$(bagang bank --help 2>&1 || true)"; has "$out" "unrecognized subcommand" "bagang bank --help"
in_readme 'bagang key create my-agent --kind read-only'
new_key bagang my-agent read-only
in_readme 'read -rs BAGANG_API_KEY'
read -rs BAGANG_API_KEY <<< "$KEY"
readme 'export BAGANG_API_KEY'
readme 'bagang key list'
bagang history
out="$(readme 'bagang backup' | tail -n 1)"; echo "$out"
file="$(printf '%s' "$out" | field data.file)"
in_readme 'bagang restore "/full/path/of/the/backup.db"'
bagang restore "$file"
pass "(b) README steps 1, 2, 6 and 7 with v0.0.2"

mkdir -p agent-folder
python3 -I "$HERE/mcp.py" "$README" agent-folder 12508
bash "$HERE/claude.sh" "$HOME/agent-folder"
readme 'bagang key remove 1'
out="$(bagang history 2>&1 || true)"; echo "$out"; has "$out" '"ok":false' "a removed key"
pass "(e) agent key and MCP with v0.0.2"

stop_pid "$practice"
unset BAGANG_DATA_DIR BAGANG_API_KEY
bash "$HERE/remove.sh"
