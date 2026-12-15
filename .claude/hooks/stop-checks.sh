#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.

input=$(cat)

if ! command -v jq >/dev/null 2>&1; then
  echo "Stop checks skipped: the stop hook needs jq to read its input." >&2
  exit 1
fi

active=$(printf '%s' "$input" | jq -r '.stop_hook_active // false') || exit 1
cwd=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
root=$(git -C "${cwd:-.}" rev-parse --show-toplevel 2>/dev/null) || exit 0
[ -f "$root/Cargo.toml" ] || exit 0
cd "$root" || exit 1

base=$(git merge-base HEAD origin/main 2>/dev/null) || base=HEAD
changed=$({
  git diff --name-only "$base" --
  git ls-files --others --exclude-standard
} 2>/dev/null | sort -u)

# A change to a module file scopes the tests to that module. Any other Rust or build change runs every test.
rust=0
full=0
set --
while IFS= read -r f; do
  case "$f" in
    src/lib.rs | src/main.rs | src/bin/* | build.rs | tests/* | benches/* | examples/* | Cargo.toml | Cargo.lock | rust-toolchain.toml | rust-toolchain | clippy.toml | .clippy.toml | .cargo/*)
      rust=1
      full=1
      ;;
    src/*.rs)
      rust=1
      m=${f#src/}
      m=${m%.rs}
      m=${m%/mod}
      set -- "$@" "${m//\//::}::"
      ;;
  esac
done <<EOF
$changed
EOF

[ "$rust" -eq 1 ] || exit 0
[ "$full" -eq 0 ] || set --

fail() {
  tail_out=$(printf '%s\n' "$2" | tail -n 30)
  if [ "$active" = "true" ]; then
    jq -n --arg m "Stop checks still fail after one retry: \`$1\` failed in $root." '{systemMessage: $m}'
  else
    jq -n --arg r "\`$1\` failed in $root. Fix it, run it again until it passes, then stop. Last lines of its output:
$tail_out
A reviewer, the breaker, or the verifier never changes the branch and reports this failure as a finding instead (Keel SPEC section 6.1, ADR-0027 decision 1)." '{decision: "block", reason: $r}'
  fi
  exit 0
}

if ! out=$(cargo clippy --all-targets --locked -- -D warnings 2>&1); then
  fail "cargo clippy --all-targets --locked -- -D warnings" "$out"
fi
if ! out=$(cargo test --locked -- "$@" 2>&1); then
  fail "cargo test --locked${*:+ -- $*}" "$out"
fi
exit 0
