#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.
# One build at a time: where `flock` exists, the checks run under the lock file the builders take by hand around their own cargo commands. The wait for it is bounded; when it runs out the hook runs no check and reports that, never a pass.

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

# The lock file lives in the user's own cache folder. BAGANG_CARGO_LOCK and BAGANG_CARGO_LOCK_WAIT exist for the hook tests, which must not take the builders' lock.
cache=${XDG_CACHE_HOME:-${HOME:+$HOME/.cache}}
lock=${BAGANG_CARGO_LOCK:-${cache:+$cache/bagang/cargo.lock}}
wait_seconds=${BAGANG_CARGO_LOCK_WAIT:-300}

fail() {
  tail_out=$(printf '%s\n' "$2" | tail -n 30)
  if [ "$active" = "true" ]; then
    jq -n --arg m "Stop checks still fail after one retry: \`$1\` failed in $root." '{systemMessage: $m}'
  else
    jq -n --arg r "\`$1\` failed in $root. Fix it, run it again until it passes, then stop. Last lines of its output:
$tail_out
A reviewer or the verifier never changes the branch and reports this failure as a finding instead (ADR-0027 decision 1)." '{decision: "block", reason: $r}'
  fi
  exit 0
}

# The wait for the lock ran out: no check ran, so this is never a pass. The agent is sent back once; the next stop is allowed with a message.
not_run() {
  local m="Stop checks did not run in $root: another build held $lock for $wait_seconds seconds."
  if [ "$active" = "true" ]; then
    jq -n --arg m "$m The code is unchecked." '{systemMessage: $m}'
  else
    jq -n --arg r "$m Stop again to run them. If this session holds the lock itself, release it first." '{decision: "block", reason: $r}'
  fi
  exit 0
}

# Without `flock` (macOS) the checks run as they always did. So they do when the lock file cannot be used: one line says why. The cargo commands close the lock's file descriptor, so a process they leave behind never keeps the lock.
if command -v flock >/dev/null 2>&1; then
  problem=
  case $lock in
    '') problem="neither XDG_CACHE_HOME nor HOME is set" ;;
    /*)
      # The lock keeps the builds of one user from running together; it is not a security boundary. The folder of the lock is made private to the user, which keeps other accounts out from then on. A process that held the file open earlier, or a link put there while the folder was open to others, can still hold the lock: the stop then waits at most the bounded time and reports the checks as not run. The folder named by the test knob is not the hook's to change.
      dir=${lock%/*}
      if [ -e "$lock" ] && [ ! -f "$lock" ]; then
        problem="$lock is not a plain file"
      elif ! mkdir -p -m 700 "$dir" 2>/dev/null || { [ -z "${BAGANG_CARGO_LOCK:-}" ] && ! chmod 700 "$dir" 2>/dev/null; } || ! { exec 9>>"$lock"; } 2>/dev/null; then
        problem="$lock could not be set up as a private lock file"
      fi
      ;;
    *) problem="$lock is not an absolute path" ;;
  esac
  if [ -z "$problem" ]; then
    # Exit status 200 is the wait that ran out. Any other failure of `flock` leaves the checks to run as they always did.
    flock -w "$wait_seconds" -E 200 9
    [ "$?" -ne 200 ] || not_run
  else
    echo "Stop checks run without the build lock: $problem." >&2
  fi
fi

if ! out=$(cargo clippy --all-targets --locked -- -D warnings 2>&1 9>&-); then
  fail "cargo clippy --all-targets --locked -- -D warnings" "$out"
fi
if ! out=$(cargo test --locked -- "$@" 2>&1 9>&-); then
  fail "cargo test --locked${*:+ -- $*}" "$out"
fi
exit 0
