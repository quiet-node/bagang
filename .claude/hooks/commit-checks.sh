#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a git commit it runs `cargo fmt --check` and `cargo check --all-targets --locked`, and blocks the commit when either fails.
# The settings set "onFailure": "block", so a crash of this script blocks the command too. The matcher is only a hint, so the script reads the command itself and lets every other command through.

input=$(cat)

if ! command -v jq >/dev/null 2>&1; then
  case "$input" in
    *commit*)
      echo "Commit blocked: the commit hook needs jq to read its input. Install jq, then commit again." >&2
      exit 2
      ;;
  esac
  exit 0
fi

cmd=$(printf '%s' "$input" | jq -r '.tool_input.command // empty') || exit 1

# A git invocation followed later by the word commit, in any form: `git commit`, `git -C . commit`, `sh -c 'git commit'`, `/usr/bin/git commit`.
commit_re='(^|[^[:alnum:]_.-])git([[:space:]].*)?[[:space:]]commit([[:space:]]|$|[;&|)"'"'"'])'
if ! [[ "$cmd" =~ $commit_re ]]; then
  exit 0
fi

cwd=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
root=$(git -C "${cwd:-.}" rev-parse --show-toplevel 2>/dev/null) || exit 0
[ -f "$root/Cargo.toml" ] || exit 0
cd "$root" || exit 1

block() {
  {
    echo "Commit blocked: \`$1\` failed in $root. $2"
    echo "Last lines of its output:"
    printf '%s\n' "$3" | tail -n 20
  } >&2
  exit 2
}

if ! out=$(cargo fmt --check 2>&1); then
  block "cargo fmt --check" "Run \`cargo fmt\` as its own command, then commit again." "$out"
fi
if ! out=$(cargo check --all-targets --locked 2>&1); then
  block "cargo check --all-targets --locked" "Fix the errors below, then commit again." "$out"
fi
exit 0
