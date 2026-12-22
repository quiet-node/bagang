#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.
# One build at a time: where `flock` exists, the checks run under the lock file the builders take by hand around their own cargo commands. The wait for it is bounded; when it runs out the hook runs no check and reports that, never a pass.
# No repeat: a pass is recorded in the git folder of the worktree, keyed on every tracked and new file, the scope, the toolchain and this script, and a later stop on the same state runs nothing. A failure or a run that did not finish is never recorded.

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

# BAGANG_CARGO_LOCK and BAGANG_CARGO_LOCK_WAIT exist for the hook tests, which must not take the builders' lock.
lock=${BAGANG_CARGO_LOCK:-/tmp/bagang-cargo.lock}
wait_seconds=${BAGANG_CARGO_LOCK_WAIT:-300}
scope="$full:$*"
gitdir=$(git rev-parse --absolute-git-dir 2>/dev/null) || gitdir=
passed_file="$gitdir/bagang-stop-checks-passed"
tools=$({ rustc -vV; cargo -V; cargo clippy -V; printf '%s\n' "${RUSTFLAGS-}" "${CARGO_BUILD_RUSTFLAGS-}" "${RUSTC_WRAPPER-}"; } 2>&1)
hook_hash=$(git hash-object -- "$0" 2>/dev/null)
trap 'rm -f "$gitdir/bagang-stop-checks-index.$$" "$passed_file.$$"' EXIT

# Prints a hash of what the checks read: the tree of every tracked and new file as it is now, the scope, the toolchain, and this script. Prints nothing and fails when it cannot, so that nothing is recorded or skipped.
state_key() {
  local index tree
  [ -n "$gitdir" ] || return 1
  index="$gitdir/bagang-stop-checks-index.$$"
  cp -p "$(git rev-parse --git-path index)" "$index" 2>/dev/null
  tree=$(GIT_INDEX_FILE=$index git add -A 2>/dev/null && GIT_INDEX_FILE=$index git write-tree 2>/dev/null)
  local status=$?
  rm -f "$index"
  [ "$status" -eq 0 ] && [ -n "$tree" ] || return 1
  printf '%s\n%s\n%s\n%s\n' "$tree" "$scope" "$tools" "$hook_hash" | git hash-object --stdin
}

passed() {
  [ -n "$1" ] && [ -f "$passed_file" ] && [ "$(cat "$passed_file")" = "$1" ]
}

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

key=$(state_key) || key=
passed "$key" && exit 0

# Without `flock` (macOS) or a lock file that cannot be opened, the checks run as they always did. The commands that start after the lock is taken close its file descriptor, so a process they leave behind never keeps the lock.
if command -v flock >/dev/null 2>&1 && { exec 9>>"$lock"; } 2>/dev/null; then
  # Exit status 200 is the wait that ran out. Any other failure of `flock` (an option it does not know, a wait it cannot read) leaves the checks to run as they always did.
  flock -w "$wait_seconds" -E 200 9
  [ "$?" -ne 200 ] || not_run
  # A stop that waited may find that another stop passed the same state meanwhile, and the files may have changed.
  key=$(state_key 9>&-) || key=
  passed "$key" && exit 0
fi

if ! out=$(cargo clippy --all-targets --locked -- -D warnings 2>&1 9>&-); then
  fail "cargo clippy --all-targets --locked -- -D warnings" "$out"
fi
if ! out=$(cargo test --locked -- "$@" 2>&1 9>&-); then
  fail "cargo test --locked${*:+ -- $*}" "$out"
fi

# Record the pass only when the files are still those the checks started on.
if [ -n "$key" ] && [ "$(state_key 9>&-)" = "$key" ]; then
  tmp="$passed_file.$$"
  printf '%s\n' "$key" >"$tmp" 2>/dev/null && mv -f "$tmp" "$passed_file" 2>/dev/null
  rm -f "$tmp"
fi
exit 0
