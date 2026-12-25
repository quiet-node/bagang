#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.
# One build at a time: the checks run under the lock file the builders take by hand around their own cargo commands, `flock "$XDG_RUNTIME_DIR/bagang-cargo.lock" <command>`.
# The wait for the lock is bounded, and so is the build where the system has the `timeout` command. Together they are shorter than the hook's timeout in settings.json: at that timeout Claude Code cancels the hook, discards its output and lets the stop pass. A check that did not run or did not end within these limits is reported, never passed.
# The state of the last recorded pass is not checked again: see `state`.
# The hook fails closed: when a check failed or did not run and the hook ends without writing its decision, `finish` blocks the stop.

# These settings can come from the environment. The first three change how git reads the paths below, and could hide a change; the fourth only lets more paths match. With -e bash could end the hook before it reports a failure. With -k bash does not give an argument such as message=... to `local`, and the decision would be empty.
unset GIT_LITERAL_PATHSPECS GIT_GLOB_PATHSPECS GIT_NOGLOB_PATHSPECS GIT_ICASE_PATHSPECS
set +ek

input=$(cat)

# The loop guard is read without jq, so it holds when jq does not work. Inside a JSON string a quote is escaped, so only the field itself matches.
active=false
guard='"stop_hook_active"[[:space:]]*:[[:space:]]*true'
[[ $input =~ $guard ]] && active=true
# Claude Code starts the hook in the session's folder, which is used when jq does not work.
cwd=$(printf '%s' "$input" | jq -r '.cwd // empty' 2>/dev/null)
root=$(git -C "${cwd:-.}" rev-parse --show-toplevel 2>/dev/null)
if [ -z "$root" ]; then
  # Either there is no repository here, and nothing to check, or git cannot read or refuses the one that is here, or the session's folder is gone. So the first parent folder with a .git counts, and git must still list its changes below before anything is built.
  root=$PWD
  case "$cwd" in /*) root=$cwd ;; esac
  while [ -n "$root" ] && [ ! -e "$root/.git" ]; do root=${root%/*}; done
  [ -n "$root" ] || exit 0
fi
[ -f "$root/Cargo.toml" ] || exit 0

# finish: runs whenever the hook ends from here on. While $open is 1, no decision was written and the checks did not pass: the stop is blocked once, with exit status 2, and the next one is allowed with a message.
# The text must go to both outputs. Standard error is the reason the agent gets. Without text on standard output, Claude Code takes an error such as "No such file" on standard error, which a broken jq or mktemp prints, for a missing hook script and lets the stop pass in spite of exit status 2 (hooks documentation, and tried with Claude Code 2.1.358).
open=1
log=
start=
finish() {
  [ -z "$log" ] || rm -f "$log"
  [ -z "$start" ] || rm -f "$start"
  [ "$open" -eq 1 ] || return
  local text="The stop checks failed or did not run, and the stop hook could not write its decision: check that jq works. Unless git refuses this repository, run \`cargo clippy --all-targets --locked -- -D warnings\` and \`cargo test --locked\` yourself, under the build lock, and fix what fails. A reviewer or the verifier never changes the branch and reports this failure as a finding instead (ADR-0027 decision 1)."
  echo "$text"
  echo "$text" >&2
  [ "$active" = "true" ] && exit 1
  exit 2
}
trap finish EXIT

cd "$root" || exit

# Both limits are in seconds. The variables exist for the hook tests.
wait_limit=${BAGANG_CARGO_LOCK_WAIT:-300}
build_limit=${BAGANG_STOP_BUILD_LIMIT:-1200}
note=

# answer <message for the owner> [reason that sends the agent back]: prints the hook's decision, with the note in front of the message, and ends the hook.
# jq reads both texts from its input, because the length of an argument is limited. The control character 036 is removed from both and then ends each of them. Without exactly these two ends, the input was lost or cut, and jq gives no decision.
answer() {
  local end=$'\036' message="$note$1" reason="${2:-}" decision
  decision=$(printf '%s\036%s\036' "${message//$end/}" "${reason//$end/}" | jq -Rs 'split("\u001e") | if length != 3 then error("the input of jq is not whole") else . end | .[0] as $m | .[1] as $r | (if $m == "" then {} else {systemMessage: $m} end) + (if $r == "" then {} else {decision: "block", reason: $r} end)') && [ -n "$decision" ] && printf '%s\n' "$decision" && open=0 && exit 0
  exit 1
}

# last_lines: the end of the output of the last check, short enough for the memory of the shell. A sentence must follow it: the output can end inside a character, and jq would read an end mark right after it as a part of that character.
last_lines() {
  tail -n 30 "$log" | tail -c 100000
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

# git decides whether a Rust or build file changed. Without a common commit with origin/main nobody knows what changed since, so git compares with its empty tree: every file counts as a change.
base=$(git merge-base HEAD origin/main 2>/dev/null) || base=$(git hash-object -t tree /dev/null)
set -- 'src/*.rs' src/bin build.rs tests benches examples Cargo.toml Cargo.lock rust-toolchain.toml rust-toolchain clippy.toml .clippy.toml .cargo
# Nothing is built unless both git commands succeed. ls-files comes first, because diff does not say why git refuses a repository. Git refuses the repository of another account, because its content could run commands as this user, and a build would run them too.
# With --no-renames a moved file is listed under its old name too. A warning of git, for example about a folder it cannot read, counts as a change.
changed=$({ git -c core.quotePath=true ls-files --others --exclude-standard -- "$@" && git -c core.quotePath=true diff --name-only --no-renames "$base" -- "$@"; } 2>&1) ||
  not_run "git cannot list the changes: ${changed:-it gives no reason}" "No build was started. Repair what git reports, then stop again. When git refuses the repository because another account owns it, do not mark it as safe yourself: ask the owner."
[ -n "$changed" ] || { open=0 && exit 0; }

# A change to a module file scopes the tests to that module. Anything else runs every test, and so does a name that is no module name, which git puts in quotes when it holds an unusual character: it could match no test, or be an option of the test program.
full=0
set --
while IFS= read -r f; do
  m=${f#src/}
  m=${m%.rs}
  m=${m%/mod}
  case "$f" in
    src/lib.rs | src/main.rs | src/bin/*) full=1 ;;
    src/*[![:alnum:]_/]*.rs) full=1 ;;
    src/*.rs) set -- "$@" "${m//\//::}::" ;;
    *) full=1 ;;
  esac
done <<EOF
$changed
EOF
[ "$full" -eq 0 ] || set --
clippy=(clippy --all-targets --locked -- -D warnings)
tests=(test --locked)
[ $# -eq 0 ] || tests+=(-- "$@")

# state <marker> <commands>: prints a key for everything the checks read, a hash that changes when any of it changes. When something is there that the key does not cover, or cannot be read, it prints the reason instead and fails, and the checks run. With a marker it also fails when a file changed after that file was made, even when it was changed back.
# The files are read from the disk, not from git, so ignored files and files that git takes as unchanged count too. Only .git and target are left out. Nothing is written.
# Not in the key: the sources that cargo downloaded, a source file that includes a path outside the repository, the programs and libraries of the system except cc, and the clock. A change to the toolchain or a cargo configuration file that is undone before the run ends is not seen.
state() (
  set -o pipefail
  no() { echo "$1" && exit 1; }
  marker=$1 && shift
  dir=$(pwd -P) && self=$dir || no "the hook cannot read its folder"
  # The content behind a link, and a whole worktree inside this one, are not covered.
  odd=$(find . \( -path ./.git -o -path ./target \) -prune -o \( -type l -o -path './.claude/worktrees/*' \) -print -quit) || no "the hook cannot read every folder"
  [ -z "$odd" ] || no "the hook does not cover $odd"
  # Any other variable could name a program or a file whose content is not in the key.
  vars=()
  while IFS= read -r -d '' v; do
    case ${v%%=*} in
      # These differ between sessions and do not reach the checks.
      CLAUDE* | AI_AGENT | INVOCATION_ID | SHLVL | PWD | OLDPWD | _ | BAGANG_CARGO_LOCK_WAIT | BAGANG_STOP_BUILD_LIMIT) ;;
      BROWSER | BUN_ENABLE_CRASH_REPORTING | CARGO_HOME | COLORTERM | COLUMNS | COREPACK_ENABLE_AUTO_PIN | DBUS_SESSION_BUS_ADDRESS | DEBUGINFOD_URLS | GIT_EDITOR | HOME | LANG | LC_* | LINES | LOGNAME | NoDefaultCurrentDirectoryInExePath | PATH | RUSTUP_HOME | SHELL | SSH_* | TERM | TERM_* | TMPDIR | TMUX | TMUX_PANE | USER | XDG_DATA_DIRS | XDG_RUNTIME_DIR | XDG_SESSION_*) vars+=("$v") ;;
      *) no "the hook does not cover the variable ${v%%=*}" ;;
    esac
  done < <(env -0)
  [ ${#vars[@]} -gt 0 ] || no "the hook cannot read the environment"
  [ -n "${CARGO_HOME:-${HOME:-}}" ] || no "neither CARGO_HOME nor HOME is set"
  # cargo, clippy and rustup also look for their files in every parent folder.
  above=()
  while :; do
    for f in "$dir/.cargo/config" "$dir/.cargo/config.toml"; do [ ! -e "$f" ] || no "the hook does not cover the cargo configuration $f"; done
    [ -n "$dir" ] || break
    dir=${dir%/*}
    for f in clippy.toml .clippy.toml rust-toolchain.toml rust-toolchain; do [ ! -f "$dir/$f" ] || above+=("$dir/$f"); done
  done
  for f in "${CARGO_HOME:-$HOME/.cargo}"/config{,.toml}; do [ ! -e "$f" ] || no "the hook does not cover the cargo configuration $f"; done
  # Without the variable rustup could install a toolchain here.
  export RUSTUP_AUTO_INSTALL=0
  tools=$(rustc --print sysroot) && version=$(rustc -vV) || no "the hook cannot read the version of rustc"
  # cargo knows where every package and target of this build lies.
  cargo metadata --format-version 1 --locked --offline | jq -e --arg d "$self" 'def inside: startswith($d + "/") and (contains("/../") or startswith($d + "/target/") or startswith($d + "/.git/") | not);
    .workspace_root == $d and all(.packages[]; if .source then .source | startswith("registry+https://") else all(.manifest_path, .targets[].src_path; inside) end)' >/dev/null ||
    no "cargo cannot list the packages from Cargo.lock without the network, or one of them is neither in this folder nor from a registry"
  if [ -n "$marker" ]; then
    moved=$(find . "$0" "${above[@]}" \( -path ./.git -o -path ./target \) -prune -o -cnewer "$marker" -print -quit) && [ -z "$moved" ] || no "a file changed"
  fi
  {
    printf '%s\0' "$self" "$@" "" "$version" "" &&
      sha256sum -- "$0" "${above[@]}" &&
      printf '%s\0' "${vars[@]}" | LC_ALL=C sort -z &&
      stat -Lc '%n %s %y %z %i' -- "$(type -P cargo)" "$(type -P rustc)" "$(type -P cargo-clippy)" "$(type -P cc)" "$tools"/bin/* "$tools"/lib/* &&
      tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --anchored --exclude=./.git --exclude=./target -cf - .
  } | sha256sum || no "the hook cannot read every file or the toolchain, or this system has no GNU tar and stat"
)

# set_key [marker]: puts the key in $key, or leaves it empty and puts the reason in $unkeyed. One time limit holds for the whole key, however large the files are. The hook computes a key three times at most, and that too must fit in its timeout in settings.json.
key_limit=60
set_key() {
  unkeyed="this system has no timeout command"
  key=
  command -v timeout >/dev/null 2>&1 || return
  key=$(timeout -k 5 "$key_limit" bash -c "$(declare -f state); state \"\$@\"" "$0" "${1-}" "${clippy[@]}" "" "${tests[@]}" 2>/dev/null)
  case $? in
    0) key=${key%% *} unkeyed= ;;
    124 | 137) key= unkeyed="that took longer than $key_limit seconds" ;;
    *) unkeyed=${key##*$'\n'} key= ;;
  esac
}

# skip_if_passed: ends the hook when the last pass on record is for exactly this state. The record lies in the git folder of this worktree, so a pass never counts in another one.
record=$(git rev-parse --absolute-git-dir)/bagang-stop-pass
skip_if_passed() {
  local passed_key= passed_at=
  set_key
  { IFS=' ' read -r passed_key passed_at <"$record"; } 2>/dev/null
  [ -n "$key" ] && [ "$key" = "$passed_key" ] || return
  open=0
  answer "Stop checks skipped: the same state passed at $passed_at."
}

# This file holds the output of the checks. Read through a pipe, that output would keep the hook waiting for every process that a check leaves behind. The path is given in full, because mktemp on macOS does not use TMPDIR by itself.
log=$(mktemp "${TMPDIR:-/tmp}/bagang-stop.XXXXXX") || not_run "no temporary file can be made in ${TMPDIR:-/tmp}" "Stopping again does not run them until one can."

case "$wait_limit$build_limit" in
  *[!0-9]*) not_run "BAGANG_CARGO_LOCK_WAIT and BAGANG_STOP_BUILD_LIMIT must be whole numbers of seconds" "Stopping again does not run them until they are." ;;
esac

skip_if_passed

# The system makes the runtime folder for this user alone (mode 700), so no other account can reach the lock file and the hook checks nothing about it. Opening it for reading and writing never waits, not even when it is a named pipe.
if ! command -v flock >/dev/null 2>&1; then
  note="Stop checks work without the build lock: this system has no flock command. "
elif [ -z "${XDG_RUNTIME_DIR:-}" ]; then
  note="Stop checks work without the build lock: XDG_RUNTIME_DIR is not set. "
else
  lock="$XDG_RUNTIME_DIR/bagang-cargo.lock"
  exec 9<>"$lock" || not_run "the lock file $lock cannot be opened" "Stopping again does not run them until it can: check that the folder exists and that you can write in it."
  # Exit status 200 is the wait that ran out.
  flock -w "$wait_limit" -E 200 9
  case $? in
    0) ;;
    200) not_run "another build held $lock for $wait_limit seconds" "Run them yourself under that lock before you stop: the next stop is allowed even when they fail. If this session holds the lock itself, release it first." ;;
    *) not_run "flock failed on $lock" "Stopping again does not run them until \`flock \"$lock\" true\` works." ;;
  esac
fi

# While this hook waited, another one may have proved this state, or a file may have changed.
# A file that changes after $start is made gives no record, not even when it is changed back. cargo would make the target folder after it.
[ -z "$key" ] || mkdir -p target 2>/dev/null
start=$(mktemp "${TMPDIR:-/tmp}/bagang-stop.XXXXXX" 2>/dev/null)
skip_if_passed
why=${unkeyed:+"Stop checks cannot be skipped on a repeat: $unkeyed."}

# check <cargo arguments>: runs cargo in what is left of the build limit. It writes no incremental files, which took a third of a build folder.
# `timeout` keeps the lock's file descriptor and cargo does not: a build that outlives a cancelled hook still holds the lock, and a process that outlives cargo does not.
SECONDS=0
check() {
  local left=$((10#$build_limit - SECONDS)) status=124
  set -- cargo "$@"
  : >"$log" || not_run "the file for the output of the checks, $log, cannot be written" "Stopping again does not run them until it can."
  {
    if ! command -v timeout >/dev/null 2>&1; then
      CARGO_INCREMENTAL=0 "$@" 9>&-
      status=$?
    elif [ "$left" -gt 0 ]; then
      CARGO_INCREMENTAL=0 timeout -k 10 "$left" sh -c 'exec 9>&-; exec "$@"' sh "$@"
      status=$?
    fi
  } >"$log" 2>&1
  case $status in
    0) ;;
    # timeout ends with 124, or with 137 when the command had to be killed.
    124 | 137) not_run "\`$*\` did not end within the limit of $build_limit seconds for the build, or the system killed it, and no check after it ran" "Run clippy and then the tests yourself, under the build lock, before you stop: the next stop is allowed even when they fail. What is already built is kept. Last lines of its output:
$(last_lines)
End of its output." ;;
    *) fail "$*" ;;
  esac
}

check "${clippy[@]}"
check "${tests[@]}"
open=0
# Both checks passed. The pass is recorded only when nothing changed during the run.
passed_key=$key
if [ -n "$passed_key" ] && [ -n "$start" ] && set_key "$start" && [ "$key" = "$passed_key" ]; then
  { printf '%s %s\n' "$key" "$(date '+%F %T %Z')" >"$record.$$" && mv -f "$record.$$" "$record"; } 2>/dev/null
fi
[ -z "$note" ] || answer "$why"
# A pass stays a pass when this reason cannot be written.
[ -z "$why" ] || (answer "$why")
exit 0
