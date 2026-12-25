# claude.sh <folder>: does Claude Code connect with the README's .mcp.json? It needs no account for this. BAGANG_API_KEY is set by the caller.
set -euo pipefail
cd "$1"
folder="$(pwd -P)"
# A settings folder of its own, holding the two answers the owner gives when Claude Code first opens the folder: yes, trust it, and yes, use its server.
export CLAUDE_CONFIG_DIR="$folder/claude-settings"
mkdir -p "$CLAUDE_CONFIG_DIR"
printf '{"hasCompletedOnboarding": true, "projects": {"%s": {"hasTrustDialogAccepted": true, "enabledMcpjsonServers": ["bagang"]}}}\n' "$folder" > "$CLAUDE_CONFIG_DIR/.claude.json"
export DISABLE_AUTOUPDATER=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1
out="$("$CLAUDE_BIN" mcp list 2>&1 || true)"
printf '%s\n' "$out"
if printf '%s\n' "$out" | grep '^bagang' | grep -q 'Connected'; then
  echo "PROOF OK   Claude Code connects with the README's .mcp.json"
else
  echo "::error::Claude Code did not say connected"
  echo "PROOF FAIL Claude Code did not say connected"
  exit 1
fi
