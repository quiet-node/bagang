#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.
# One build at a time: the checks run under the lock file the builders take by hand around their own cargo commands, `flock "$XDG_RUNTIME_DIR/bagang-cargo.lock" <command>`.
# The wait for the lock is bounded, and so is the build where the system has the `timeout` command. Together they are shorter than the hook's timeout in settings.json: at that timeout Claude Code cancels the hook, discards its output and lets the stop pass. A check that did not run or did not finish is reported, never passed.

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

# Both limits are in seconds. The variables exist for the hook tests.
wait_limit=${BAGANG_CARGO_LOCK_WAIT:-300}
build_limit=${BAGANG_STOP_BUILD_LIMIT:-1200}
note=

# last_lines: the end of the output of the last check, cut to a size that fits in an argument of jq.
last_lines() {
  tail -n 30 "$log" | tail -c 20000
}

# answer <message for the owner> [reason that sends the agent back]: prints the hook's decision, with the note in front of the message, and ends the hook.
answer() {
  jq -n --arg m "$note$1" --arg r "${2:-}" '(if $m == "" then {} else {systemMessage: $m} end) + (if $r == "" then {} else {decision: "block", reason: $r} end)'
  exit 0
}

fail() {
  if [ "$active" = "true" ]; then
    answer "Stop checks fail, and the agent was already sent back once: \`$1\` failed in $root."
  fi
  answer "" "\`$1\` failed in $root. Fix it, run it again until it passes, then stop. Last lines of its output:
$(last_lines)
A reviewer or the verifier never changes the branch and reports this failure as a finding instead (ADR-0027 decision 1)."
}

# not_run <what happened> <what to do>: the checks did not run to their end, so this is never a pass. The agent is sent back once; the next stop is allowed with a message.
not_run() {
  if [ "$active" = "true" ]; then
    answer "Stop checks did not run in $root: $1. The code is unchecked."
  fi
  answer "" "Stop checks did not run in $root: $1. $2"
}

case "$wait_limit$build_limit" in
  *[!0-9]*) not_run "BAGANG_CARGO_LOCK_WAIT and BAGANG_STOP_BUILD_LIMIT must be whole numbers of seconds" "Stopping again does not run them until they are." ;;
esac

# The checks write their output to this file. Read through a pipe, it would keep the hook waiting for every process that a check leaves behind.
log=$(mktemp) || not_run "no temporary file can be made" "Stopping again does not run them until there is room in ${TMPDIR:-/tmp}."
trap 'rm -f "$log"' EXIT

# The system makes the runtime folder for this user alone (mode 700), so no other account can reach the lock file and the hook checks nothing about it. Opening it for reading and writing never waits, not even when it is a named pipe.
if ! command -v flock >/dev/null 2>&1; then
  note="Stop checks work without the build lock: this system has no flock command. "
elif [ -z "${XDG_RUNTIME_DIR:-}" ]; then
  note="Stop checks work without the build lock: XDG_RUNTIME_DIR is not set. "
else
  lock="$XDG_RUNTIME_DIR/bagang-cargo.lock"
  { exec 9<>"$lock"; } 2>/dev/null || not_run "the lock file $lock cannot be opened" "Stopping again does not run them until it can: check that the folder exists and that you can write in it."
  # Exit status 200 is the wait that ran out.
  flock -w "$wait_limit" -E 200 9
  case $? in
    0) ;;
    200) not_run "another build held $lock for $wait_limit seconds" "Run them yourself under that lock before you stop: the next stop is allowed even when they fail. If this session holds the lock itself, release it first." ;;
    *) not_run "flock failed on $lock" "Stopping again does not run them until \`flock \"$lock\" true\` works." ;;
  esac
fi

# check <cargo arguments>: runs cargo in what is left of the build limit. It writes no incremental files, which took a third of a build folder.
# `timeout` keeps the lock's file descriptor and cargo does not: a build that outlives a cancelled hook still holds the lock, and a process that outlives cargo does not.
SECONDS=0
check() {
  local left=$((10#$build_limit - SECONDS)) status=124
  set -- cargo "$@"
  : >"$log"
  if ! command -v timeout >/dev/null 2>&1; then
    CARGO_INCREMENTAL=0 "$@" >"$log" 2>&1 9>&-
    status=$?
  elif [ "$left" -gt 0 ]; then
    CARGO_INCREMENTAL=0 timeout -k 10 "$left" sh -c 'exec 9>&-; exec "$@"' sh "$@" >"$log" 2>&1
    status=$?
  fi
  case $status in
    0) ;;
    # timeout ends with 124, or with 137 when the command had to be killed.
    124 | 137) not_run "\`$*\` did not end within the limit of $build_limit seconds for the build, or the system killed it" "Run it yourself, under the build lock, before you stop: the next stop is allowed even when it fails. What is already built is kept. Last lines of its output:
$(last_lines)" ;;
    *) fail "$*" ;;
  esac
}

check clippy --all-targets --locked -- -D warnings
if [ $# -gt 0 ]; then
  check test --locked -- "$@"
else
  check test --locked
fi
[ -z "$note" ] || answer ""
exit 0
