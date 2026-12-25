# Only for a throwaway GitHub runner: stops what the last part left running and moves its files away, so the next part starts as on a new machine.
. "$(dirname "$0")/lib.sh"
[ "${GITHUB_ACTIONS:-}" = true ] || fail "only on a GitHub runner"
cd "$HOME"
launchctl bootout "gui/$(id -u)/com.github.quiet-node.bagang" 2>/dev/null || true
launchctl unsetenv BAGANG_DATA_DIR
pkill -x bagang || true
sleep 2
away="$(mktemp -d "$HOME/proof-before.XXXXXX")"
for item in "$DEFAULT_DATA" .local/bin/bagang Library/LaunchAgents/com.github.quiet-node.bagang.plist .zshrc agent-folder stage serve bagang-*; do
  if [ -e "$item" ]; then mv "$item" "$(mktemp -d "$away/XXXXXX")/"; fi
done
