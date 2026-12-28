#!/usr/bin/env bash
# Stop and SubagentStop hook (ADR-0021 decision 4): when Rust code changed against the default branch, it runs `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` scoped to the changed modules, and sends the agent back to work when either fails.
# A state equal to the one of the last pass is not checked again: stop-state.sh gives one hash of what the checks read, and the worktree keeps the hash of its last pass. Without a hash the checks run.
# Guard against an endless loop: when the agent is already continuing because of a stop hook (`stop_hook_active`), a failure is reported to the owner and the agent is allowed to stop.
# One build at a time: the checks run under the lock file the builders take by hand around their own cargo commands, `flock "$XDG_RUNTIME_DIR/bagang-cargo.lock" <command>`.
# The wait for the lock is bounded, and so is the build where the system has the `timeout` command. Together they are shorter than the hook's timeout in settings.json: at that timeout Claude Code cancels the hook, discards its output and lets the stop pass. A check that did not run or did not end within these limits is reported, never passed.
# The hook fails closed: when a check failed or did not run and the hook ends without writing its decision, `finish` blocks the stop.

# These settings can come from the environment. The first three change how git reads the paths below, and could hide a change; the fourth only lets more paths match. With -e bash could end the hook before it reports a failure. With -k bash does not give an argument such as message=... to `local`, and the decision would be empty. With SHELLOPTS set to onecmd or noexec bash does not read this far, so the command in settings.json removes that variable.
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

# finish: runs whenever the hook ends from here on. While $open is 1, no decision was written and the checks did not pass: the stop is blocked once, with exit status 2, and the next one is allowed with a message.
# The text must go to both outputs. Standard error is the reason the agent gets. Without text on standard output, Claude Code takes an error such as "No such file" on standard error, which a broken jq or mktemp prints, for a missing hook script and lets the stop pass in spite of exit status 2 (hooks documentation, and tried with Claude Code 2.1.358).
open=1
log=
mark=
finish() {
  [ -z "$log" ] || rm -f "$log"
  [ -z "$mark" ] || rm -f "$mark"
  [ "$open" -eq 1 ] || return
  local text="The stop checks failed or did not run, and the stop hook could not write its decision: check that jq works. Unless git refuses this repository, run \`cargo clippy --all-targets --locked -- -D warnings\` and \`cargo test --locked\` yourself, under the build lock, and fix what fails. A reviewer or the verifier never changes the branch and reports this failure as a finding instead (ADR-0027 decision 1)."
  echo "$text"
  echo "$text" >&2
  [ "$active" = "true" ] && exit 1
  exit 2
}
trap finish EXIT

# The folder of this script, taken before the folder changes.
hooks=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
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

# The stop is allowed without a word only when git answers without an error and shows that nothing in the paths below changed since the common commit with origin/main.
# Two programs that the settings of a repository can name never start: a monitor of changed files, which could also hide a change, and, in a folder without a Cargo.toml, one that fetches what a partial clone left out.
git() {
  command git -c core.quotePath=true -c core.fsmonitor=false "$@"
}
[ -f Cargo.toml ] || export GIT_NO_LAZY_FETCH=1
# show-ref takes only the branch of the remote. Other git commands also take a local branch or a tag with such a name.
if main=$(git show-ref --verify --hash refs/remotes/origin/main 2>/dev/null) && base=$(git merge-base HEAD "$main" 2>/dev/null); then
  full=0
  since="HEAD ^$base"
else
  # Nobody knows what changed, so git compares with its empty tree: every file counts as a change, and every test runs even when git lists none, because it can ignore them all.
  full=1
  since=--all
  base=$(git hash-object -t tree /dev/null)
fi
# Every file in src counts, because the program can compile in any of them, as it does with the upgrade files. Git lists a repository inside src as one entry.
set -- src build.rs tests benches examples Cargo.toml Cargo.lock rust-toolchain.toml rust-toolchain clippy.toml .clippy.toml .cargo
# Nothing is built unless every git command succeeds. ls-files comes first, because diff does not say why git refuses a repository. Git refuses the repository of another account, because its content could run commands as this user, and a build would run them too.
# With --no-renames a moved file is listed under its old name too. With --ignore-submodules=none the removal of a submodule is listed even when a setting tells git to ignore it. A warning of git, for example about a folder it cannot read, counts as a change.
list() {
  git ls-files --others --exclude-standard -- "$@" && git diff --name-only --no-renames --ignore-submodules=none "$base" -- "$@"
}
# manifest: prints something when the common commit, the index or a commit since then holds a Cargo.toml. Without a common commit every commit counts.
manifest() {
  # shellcheck disable=SC2086 # $since holds the arguments that name the commits.
  git ls-tree --name-only "$base" -- Cargo.toml && git ls-files -- Cargo.toml && git rev-list -1 --full-history $since -- Cargo.toml
}
# git_failed <command>: asks git again for the errors alone, because the first answer mixes them with the list.
git_failed() {
  local reason
  reason=$("$@" 2>&1 >/dev/null)
  not_run "git cannot list the changes: ${reason:-it gives no reason}" "No build was started. Repair what git reports, then stop again. When git refuses the repository because another account owns it, do not mark it as safe yourself: ask the owner."
}
if [ ! -f Cargo.toml ]; then
  known=$(manifest 2>/dev/null) || git_failed manifest
  # This is a repository of another kind, with nothing to check.
  [ -n "$known" ] || { open=0 && exit 0; }
  # cargo would take the Cargo.toml of a parent folder and check that crate instead.
  not_run "Cargo.toml is missing" "No build was started. Restore the file, then stop again."
fi
# Another repository that the index holds in these paths has the mode 160000. To look for a change in it, git would follow its settings, so the stop is blocked and nothing reads its folder.
tracked=$(git ls-files --stage -- "$@" 2>/dev/null) || git_failed git ls-files --stage -- "$@"
case $'\n'$tracked in
  *$'\n160000 '*) not_run "git tracks another repository in one of the folders it checks" "No build was started. If that repository does not belong there, take it out of the index, then stop again. Otherwise tell the owner that the code is unchecked." ;;
esac
changed=$(list "$@" 2>&1) || git_failed list "$@"
[ -n "$changed" ] || [ "$full" -eq 1 ] || { open=0 && exit 0; }

# A change to a module file scopes the tests to that module. Anything else runs every test, and so does a name that is no module name, which git puts in quotes when it holds an unusual character: it could match no test, or be an option of the test program.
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

# This file holds the output of the checks. Read through a pipe, that output would keep the hook waiting for every process that a check leaves behind. The path is given in full, because mktemp on macOS does not use TMPDIR by itself.
log=$(mktemp "${TMPDIR:-/tmp}/bagang-stop.XXXXXX") || not_run "no temporary file can be made in ${TMPDIR:-/tmp}" "Stopping again does not run them until one can."

case "$wait_limit$build_limit" in
  *[!0-9]*) not_run "BAGANG_CARGO_LOCK_WAIT and BAGANG_STOP_BUILD_LIMIT must be whole numbers of seconds" "Stopping again does not run them until they are." ;;
esac

# state <test filters>: the hash of everything the checks read, or nothing when stop-state.sh gives none within a minute. The `timeout` command bounds that work, so without it there is no hash.
state() {
  command -v timeout >/dev/null 2>&1 && timeout -k 5 60 bash "$hooks/stop-state.sh" "$@" 9>&- 2>/dev/null
}
# The same state as at the last pass needs no build and no lock. The mark dates the start of this run.
record=$(git rev-parse --absolute-git-dir 2>/dev/null) && record=$record/bagang-stop-passed || record=
before=
mark=$(mktemp "${TMPDIR:-/tmp}/bagang-stop.XXXXXX") && before=$(state "$@") || before=
if [ -n "$before" ] && [ -n "$record" ] && [ "$(cat "$record" 2>/dev/null)" = "$before" ]; then
  answer "Stop checks skipped in $root: what they read is as it was when they last passed."
fi
# unchanged: succeeds when nothing that is watched has a change time newer than the mark, which also shows a change that was undone. Watched: the worktree with its root, cargo's folder, every .cargo folder above the root, and the folders between the root and the home folder. The home folder changes all the time, and the ones above it are the system's.
unchanged() {
  local folder=$root between= newer
  case $root in "${HOME:-//}"/*) between=1 ;; esac
  set -- "${CARGO_HOME:-$HOME/.cargo}"
  while [ -n "$folder" ]; do
    folder=${folder%/*}
    [ "$folder" != "${HOME:-}" ] || between=
    [ -z "$between" ] || set -- "$@" "$folder"
    [ ! -d "$folder/.cargo" ] || set -- "$@" "$folder/.cargo"
  done
  newer=$(find . \( -path ./.git -o -path ./target \) -prune -o -cnewer "$mark" -print && find "$@" -maxdepth 0 -cnewer "$mark") && [ -z "$newer" ]
}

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

# The record goes before the checks start, so that a failure never leaves the pass of an earlier run behind.
[ -z "$record" ] || rm -f "$record"
check clippy --all-targets --locked -- -D warnings
if [ $# -gt 0 ]; then
  check test --locked -- "$@"
else
  check test --locked
fi
open=0
# A pass is recorded only when nothing changed during the run: the hash is the same, and nothing watched is newer than the mark.
if [ -n "$before" ] && [ -n "$record" ] && [ "$(state "$@")" = "$before" ] && unchanged; then
  { printf '%s\n' "$before" >"$record"; } 2>/dev/null
fi
[ -z "$note" ] || answer ""
exit 0
