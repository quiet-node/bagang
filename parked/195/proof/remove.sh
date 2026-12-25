# The README's Remove part, word for word.
. "$(dirname "$0")/lib.sh"
if [ "$OS" = Darwin ]; then
  readme 'launchctl bootout "gui/$(id -u)/com.github.quiet-node.bagang"'
  readme 'rm ~/Library/LaunchAgents/com.github.quiet-node.bagang.plist ~/.local/bin/bagang'
else
  readme 'systemctl --user disable --now bagang.service'
  readme 'rm ~/.config/systemd/user/bagang.service ~/.local/bin/bagang'
  readme 'systemctl --user daemon-reload'
fi
[ -f "$DEFAULT_DATA/bagang.db" ] || fail "Remove took the data folder"
pass "Remove, data folder kept"
