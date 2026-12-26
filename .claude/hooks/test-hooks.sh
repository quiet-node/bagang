#!/usr/bin/env bash
# Tries the commit hook and the stop hook against a small throwaway crate, by feeding each hook the JSON input Claude Code sends it. Run: bash .claude/hooks/test-hooks.sh

for tool in jq git cargo; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "The hook tests need $tool." >&2
    exit 1
  }
done
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
crate="$work/crate"
clean="$work/clean"
plain="$work/plain"
hooktmp="$work/hooktmp"
mkdir -p "$plain" "$hooktmp"
failures=0
nl=$'\n'
tab=$'\t'
runs_before="runs other text before the commit"

# Writes a crate with modules a and b. Module b's test fails when the first argument is "b-fails".
make_crate() {
  rm -rf "$crate"
  mkdir -p "$crate/src"
  cd "$crate" || exit 1
  printf '[package]\nname = "hooktest"\nversion = "0.0.0"\nedition = "2021"\n' >Cargo.toml
  printf '/target\n' >.gitignore
  printf 'pub mod a;\npub mod b;\n' >src/lib.rs
  printf 'pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one_is_one() {\n        assert_eq!(super::one(), 1);\n    }\n}\n' >src/a.rs
  if [ "$1" = "b-fails" ]; then expected=2; else expected=1; fi
  printf 'pub fn one() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one_is_one() {\n        assert_eq!(super::one(), %s);\n    }\n}\n' "$expected" >src/b.rs
  cargo generate-lockfile --quiet --offline 2>/dev/null || cargo generate-lockfile --quiet
  git init --quiet .
  git add -A
  git -c user.name=test -c user.email=test@example.invalid commit --quiet -m base
  git update-ref refs/remotes/origin/main HEAD
}

# drop_reason: takes the sentence that a pass cannot be skipped out of $out. Most cases set variables for their stand-ins that the stop hook does not know, and one has no timeout command, so a stop that passes says so. The cases about a pass on record look at that sentence.
drop_reason() {
  out=$(printf '%s' "$out" | sed -e 's/Stop checks cannot be skipped on a repeat: the hook does not cover the variable [^ ]*\.//' -e 's/Stop checks cannot be skipped on a repeat: this system has no timeout command\.//')
  [ "$out" != $'{\n  "systemMessage": ""\n}' ] || out=
}

# Runs a hook with the given JSON on stdin and keeps its exit code, stdout, and stderr. TMPDIR points at an empty folder, so a temporary folder the hook leaves behind shows.
run() {
  printf '%s' "$2" | TMPDIR="$hooktmp" bash "$here/$1" >"$work/out" 2>"$work/err"
  code=$?
  out=$(cat "$work/out")
  err=$(cat "$work/err")
  [ -n "${known_variables-}" ] || drop_reason
}

check_tmp_empty() {
  [ -z "$(ls -A "$hooktmp")" ] && code=0 || code=1
  out=
  err=$(ls -A "$hooktmp")
  check "$1" 0 stderr ""
}

# pre <command> [cwd]: the PreToolUse input for a Bash command, run in the crate unless another cwd is given.
pre() {
  jq -cn --arg c "$1" --arg d "${2:-$crate}" '{session_id: "test", cwd: $d, permission_mode: "default", hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: {command: $c}, tool_use_id: "toolu_test"}'
}

# stop <stop_hook_active> [cwd]: the Stop input, for the crate unless another cwd is given.
stop() {
  jq -cn --argjson a "$1" --arg d "${2:-$crate}" '{session_id: "test", cwd: $d, permission_mode: "default", hook_event_name: "Stop", stop_hook_active: $a, last_assistant_message: "done"}'
}

subagent_stop() {
  jq -cn --arg d "$crate" '{session_id: "test", transcript_path: "/dev/null", cwd: $d, permission_mode: "default", hook_event_name: "SubagentStop", stop_hook_active: false, agent_id: "def456", agent_type: "general-purpose", agent_transcript_path: "/dev/null", last_assistant_message: "done", background_tasks: [], session_crons: []}'
}

# check <name> <expected exit code> <stream> <text the stream must contain, or "" for an empty stream>
check() {
  if [ "$3" = "stdout" ]; then s=$out; else s=$err; fi
  if [ "$code" -ne "$2" ]; then
    ok=0
  elif [ -z "$4" ]; then
    [ -z "$s" ] && ok=1 || ok=0
  else
    case "$s" in *"$4"*) ok=1 ;; *) ok=0 ;; esac
  fi
  if [ "$ok" -eq 1 ]; then
    echo "pass  $1 (exit $code)"
  else
    echo "FAIL  $1 (exit $code, expected $2 with $3 ${4:+containing \"$4\"})"
    echo "      stdout: $out"
    echo "      stderr: $err"
    failures=$((failures + 1))
  fi
}

echo "Commit hook (commit-checks.sh)"
make_crate b-passes
cp -R "$crate" "$clean"
run commit-checks.sh "$(pre 'git commit -s -m "Add a"')"
check "clean crate: git commit passes" 0 stderr ""

printf 'pub fn  one()->u8{1}\n' >>src/a.rs
git add src/a.rs
run commit-checks.sh "$(pre 'ls -la')"
check "unformatted crate: ls is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git status && git log --oneline -3')"
check "unformatted crate: git status and log are not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'echo commit')"
check "unformatted crate: echo commit is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git log --oneline | grep commit')"
check "unformatted crate: git log | grep commit is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git status; echo commit')"
check "unformatted crate: git status; echo commit is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -s -m "Add a"')"
check "unformatted crate: git commit is blocked" 2 stderr "cargo fmt --check"
check "unformatted crate: the reason says to stage the formatted result" 2 stderr "stage the result with \`git add\`"
run commit-checks.sh "$(pre 'git -C . commit -m x')"
check "unformatted crate: git -C . commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'git -c user.name=x commit -m x')"
check "unformatted crate: git -c k=v commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "git -c user.name='a b' commit -m x")"
check "unformatted crate: git -c k='a b' commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "git \\${nl}  commit -m x")"
check "unformatted crate: git, backslash-newline, commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "git com\\${nl}mit -m x")"
check "unformatted crate: git com, backslash-newline, mit is joined into a commit and blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "gi\\${nl}t commit -m x")"
check "unformatted crate: gi, backslash-newline, t commit is joined into a commit and blocked" 2 stderr "cargo fmt --check"
odd="$work/odd\\${nl}dir"
cp -R "$clean" "$odd"
run commit-checks.sh "$(pre "cd '$odd' && git commit -m x")"
check "unformatted crate: a backslash-newline inside single quotes stays in the directory, so cd <clean crate> && git commit passes" 0 stderr ""
run commit-checks.sh "$(pre "git 'commit' -m x")"
check "unformatted crate: git 'commit' is blocked as a commit it cannot place" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre 'git "commit" -m x')"
check "unformatted crate: git \"commit\" is blocked as a commit it cannot place" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre "git \"com\\${nl}mit\" -m x")"
check "unformatted crate: git \"com, backslash-newline, mit\" is blocked as a commit it cannot place" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre "git com\"\\${nl}\"mit -m x")"
check "unformatted crate: git com\"backslash-newline\"mit is blocked as a commit it cannot place" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre 'env git commit -m x')"
check "unformatted crate: env git commit is blocked as text before the commit" 2 stderr "$runs_before"
run commit-checks.sh "$(pre "sh -c 'git commit -m x'")"
check "unformatted crate: sh -c 'git commit' is blocked as a commit it cannot place" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre 'gh pr comment 54 --body "run git commit"' "$clean")"
check "clean crate: a quoted mention of git commit is blocked with the file advice" 2 stderr "--body-file"
run commit-checks.sh "$(pre 'cargo fmt && git commit -m x')"
check "unformatted crate: cargo fmt && git commit is blocked" 2 stderr "$runs_before"
check "same command: the reason says to run cargo fmt as its own command first" 2 stderr "Run \`git add\`, \`cargo fmt\`, or anything else as its own command first"

run commit-checks.sh "$(pre "git -C \"$crate\" commit -m x" "$clean")"
check "cwd in a clean crate: git -C <unformatted crate> commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "git -C \"$crate\" 'commit' -m x" "$clean")"
check "cwd in a clean crate: git -C <unformatted crate> 'commit' is blocked" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre "cd \"$crate\" && git commit -m x" "$clean")"
check "cwd in a clean crate: cd <unformatted crate> && git commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "cd \"$crate\" && git commit -m x" "$plain")"
check "cwd outside a repository: cd <unformatted crate> && git commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "git -C \"$clean\" commit -m x")"
check "cwd in the unformatted crate: git -C <clean crate> commit passes" 0 stderr ""
run commit-checks.sh "$(pre "cd \"$clean\" && git commit -m x")"
check "cwd in the unformatted crate: cd <clean crate> && git commit passes" 0 stderr ""
run commit-checks.sh "$(pre "cd \"$clean\"; git commit -m \"Add the git commit hook\"")"
check "cwd in the unformatted crate: cd <clean crate>; git commit with git commit in the message passes" 0 stderr ""
run commit-checks.sh "$(pre "cd \"$crate\"${nl}git commit -m x" "$clean")"
check "cwd in a clean crate: cd <unformatted crate>, newline, git commit is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "cd \"$crate\" \\${nl}  && git commit -m x" "$clean")"
check "cwd in a clean crate: cd <unformatted crate>, backslash-newline, && git commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "cd \"$crate\" || exit 1; git commit -m x" "$clean")"
check "cwd in a clean crate: cd <unformatted crate> || exit 1; git commit is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre 'git commit -m x && cd ..' "$clean")"
check "clean crate: a cd after the commit is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "pushd \"$crate\" && git commit -m x" "$clean")"
check "cwd in a clean crate: pushd <unformatted crate> && git commit is blocked" 2 stderr "which can move the commit"
run commit-checks.sh "$(pre "cd \"$crate\" && popd && git commit -m x" "$clean")"
check "cwd in a clean crate: popd && git commit is blocked" 2 stderr "which can move the commit"
run commit-checks.sh "$(pre "GIT_DIR=\"$crate/.git\" GIT_WORK_TREE=\"$crate\" git commit -m x" "$clean")"
check "cwd in a clean crate: GIT_DIR=<unformatted crate> git commit is blocked" 2 stderr "which can move the commit"
run commit-checks.sh "$(pre "git --git-dir=\"$crate/.git\" commit -m x" "$clean")"
check "cwd in a clean crate: git --git-dir=<unformatted crate> commit is blocked" 2 stderr "which can move the commit"
run commit-checks.sh "$(pre "git commit -m x && git -C \"$crate\" commit -m y" "$clean")"
check "cwd in a clean crate: two commits in one command are blocked" 2 stderr "more than one commit"
run commit-checks.sh "$(pre 'git commit -m x' "$plain")"
check "cwd outside a repository: git commit is blocked" 2 stderr "is not in a git repository"
run commit-checks.sh "$(pre "cd \"\$TARGET\" && git commit -m x" "$clean")"
check "cd to a directory only the shell can expand: git commit is blocked" 2 stderr "cannot be resolved"

run commit-checks.sh "$(pre "( cd \"$clean\" && cargo fmt ) && git commit -m x")"
check "cwd in the unformatted crate: ( cd <clean crate> ) && git commit is blocked" 2 stderr "opens a subshell"
run commit-checks.sh "$(pre "( cd \"$clean\" && git commit -m x )")"
check "cwd in the unformatted crate: a commit inside ( ) is blocked" 2 stderr "opens a subshell"
run commit-checks.sh "$(pre "v=\$(cd \"$clean\") && git commit -m x")"
check "cwd in the unformatted crate: \$( cd ) before git commit is blocked" 2 stderr "opens a subshell"
run commit-checks.sh "$(pre "true | cd \"$clean\" && git commit -m x")"
check "cwd in the unformatted crate: a cd after | is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "false || cd \"$clean\" && git commit -m x")"
check "cwd in the unformatted crate: a cd after || is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "false && cd \"$clean\"; git commit -m x")"
check "cwd in the unformatted crate: a cd after && that may not run is blocked" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "cd \"$work\" && cd clean && git commit -m x")"
check "cwd in the unformatted crate: cd <dir> && cd <subdir> && git commit checks the clean crate" 0 stderr ""
run commit-checks.sh "$(pre "GIT_INDEX_FILE=/tmp/i git commit -m x" "$clean")"
check "clean crate: GIT_INDEX_FILE= git commit is blocked" 2 stderr "which can move the commit"

echo "-- nothing runs between the hook and the commit"
make_crate b-passes
printf 'pub fn two() -> u8 {\n    "x"\n}\n' >>src/a.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "clean index, broken working tree: git commit passes, since it stores the index" 0 stderr ""
out=
err=
cargo check --all-targets --locked >/dev/null 2>&1 && code=0 || code=1
check "same state, after the hook passed: cargo check in the working tree still fails" 1 stderr ""
for c in 'git add -A && git commit -m x' 'git add . ; git commit -m x' "git add -A${nl}git commit -m x" 'cargo fmt && git add -A && git commit -m x' "printf 'broken(' > src/lib.rs && git commit -am x" "cd \"$crate\" && git add -A && git commit -m x" 'true; git commit -m x' 'X=1 git commit -m x'; do
  run commit-checks.sh "$(pre "$c")"
  label=${c//$nl/<newline>}
  check "same state: ${label//$crate/<crate>} is blocked" 2 stderr "$runs_before"
done
run commit-checks.sh "$(pre "bash <<'EOF'${nl}git add -A${nl}git commit -m x${nl}EOF")"
check "same state: a commit inside a here-document that bash runs is blocked" 2 stderr "only inside a quoted string"
run commit-checks.sh "$(pre "cd \"$crate\";git commit -m x" "$clean")"
check "cwd in another crate: cd <crate>;git commit passes" 0 stderr ""

echo "-- the tree the commit stores"
make_crate b-passes
printf 'pub fn  three()->u8{3}\n' >>src/a.rs
git add src/a.rs
cargo fmt
index=$(git rev-parse --git-path index)
before_sum=$(cksum <"$index")
run commit-checks.sh "$(pre 'git commit -m x')"
check "staged code unformatted, working tree formatted: git commit is blocked" 2 stderr "cargo fmt --check"
check "same state: the output names the repository, not the temporary folder" 2 stderr "$crate/src/a.rs"
check_tmp_empty "same state: the temporary folder is removed after a block"
run commit-checks.sh "$(pre 'git commit -m "fix -a flag"')"
check "same state: -a inside the message is not -a" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'git commit -m "fix; tidy"')"
check "same state: ; inside the message, no -a: git commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'git commit -m "fix; tidy" -a')"
check "same state: ; inside the message does not hide a later -a" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -am x')"
check "same state: git commit -am checks the working tree it commits" 0 stderr ""
run commit-checks.sh "$(pre 'git commit --all -m x')"
check "same state: git commit --all checks the working tree it commits" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -sam x')"
check "same state: git commit -sam checks the working tree it commits" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -ma')"
check "same state: in -ma the a is the message, not -a" 2 stderr "cargo fmt --check"
out=
err=
[ "$(cksum <"$index")" = "$before_sum" ] && code=0 || code=1
check "same state: the real index is byte for byte the same after the hook runs" 0 stderr ""
[ "$(git diff --cached --name-only)" = "src/a.rs" ] && code=0 || code=1
check "same state: the staged set is unchanged after -a runs" 0 stderr ""
git add src/a.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "formatted code staged again: git commit passes" 0 stderr ""
check_tmp_empty "same state: the temporary folder is removed after a pass"

make_crate b-passes
printf 'pub fn three() -> u8 {\n    3\n}\n' >>src/a.rs
git add src/a.rs
printf 'pub fn  four()->u8{4}\n' >>src/a.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "staged code formatted, working tree unformatted: git commit passes" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -am x')"
check "same state: git commit -am is blocked" 2 stderr "cargo fmt --check"
mkdir -p tests
printf 'fn broken( {\n' >tests/scratch.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "same state plus an untracked test that does not compile: git commit passes, the file is not stored" 0 stderr ""
git worktree add --quiet "$work/wt" HEAD
printf 'pub fn  six()->u8{6}\n' >>"$work/wt/src/a.rs"
run commit-checks.sh "$(pre 'git commit -am x' "$work/wt")"
check "linked worktree with an unformatted tracked file: git commit -am is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'git commit -m x' "$work/wt")"
check "same worktree: git commit stores its index, which is formatted" 0 stderr ""

make_crate b-passes
printf 'pub mod a;\npub mod b;\npub mod c;\n' >src/lib.rs
printf 'pub fn three() -> u8 {\n    3\n}\n' >src/c.rs
git add src/lib.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "module declared in a staged file, src/c.rs untracked: git commit is blocked" 2 stderr "\`cargo fmt --check\` failed"
check "same state: the output names the missing file in the repository" 2 stderr "$crate/src/c.rs does not exist"
check "same state: the reason says to stage a file that does not exist" 2 stderr "If the output says a file does not exist"
run commit-checks.sh "$(pre 'git commit -am x')"
check "same state: git commit -am is blocked too, since -a adds no untracked file" 2 stderr "$crate/src/c.rs does not exist"
git add src/c.rs
printf 'pub fn  wip()->u8{\n' >>src/c.rs
run commit-checks.sh "$(pre 'git commit -s -m "Add c"')"
check "src/c.rs staged, then broken in the working tree: the sound partial commit passes" 0 stderr ""

make_crate b-passes
printf 'pub mod a;\npub mod b;\npub const F: &str = include_str!("f.txt");\n' >src/lib.rs
printf 'text\n' >src/f.txt
git add src/lib.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "include_str! file untracked: git commit is blocked" 2 stderr "cargo check --all-targets --locked"
git add src/f.txt
rm src/f.txt
run commit-checks.sh "$(pre 'git commit -m x')"
check "include_str! file staged, then deleted from the working tree: git commit passes" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -am x')"
check "same state: git commit -am stores the deletion and is blocked" 2 stderr "cargo check --all-targets --locked"

make_crate b-passes
printf 'pub fn two() -> u8 {\n    missing()\n}\n' >>src/a.rs
git add src/a.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "crate that does not compile: git commit is blocked" 2 stderr "cargo check --all-targets --locked"

echo "-- forms whose stored tree the hook cannot build"
make_crate b-passes
for c in 'git commit -m x src/lib.rs' 'git commit -m x -- src/lib.rs' 'git commit -m x "src/lib.rs"' 'git commit -o -m x src/lib.rs' 'git commit --only -m x src/lib.rs' 'git commit -i -m x src/lib.rs' 'git commit --include -m x src/lib.rs' 'git commit -ai -m x' 'git commit -p -m x' 'git commit --patch -m x' 'git commit --interactive' 'git commit --pathspec-from-file=paths -m x' 'git commit --pathspec-from-file paths -m x' 'git commit --al -m x' 'git commit -S key -m x'; do
  run commit-checks.sh "$(pre "$c")"
  check "clean crate: $c is blocked" 2 stderr "cannot build the tree the commit stores"
done
for c in 'git commit -mx' 'git commit -s -m x' 'git commit --message=x' 'git commit --author "A B <a@example.invalid>" -m x' "git commit --author='A B <a@example.invalid>' -m x" 'git commit -F msg.txt' 'git commit -C HEAD' 'git commit -c HEAD' 'git commit --fixup HEAD' 'git commit --squash=HEAD' 'git commit --amend --no-edit' 'git commit -S -m x' 'git commit -Skey -m x' 'git commit --trailer "Key: v" -m x' 'git commit --date "2026-12-06 10:00" -m x' 'git commit -m x 2>&1 | tail -1' 'git commit -m x >/dev/null' 'git commit -m x > out.txt' 'git commit -m x # note' 'git commit -u -v -m x'; do
  run commit-checks.sh "$(pre "$c")"
  check "clean crate: $c passes" 0 stderr ""
done
run commit-checks.sh "$(pre "git commit -F - <<'EOF'${nl}Add a${nl}EOF")"
check "clean crate: git commit -F - with a heredoc passes" 0 stderr ""

echo "-- messages"
run commit-checks.sh "$(pre "git commit -s -F - <<'EOF'${nl}Fix the cd handling; git commit it with pushd's help${nl}EOF")"
check "clean crate: a here-document body that mentions cd, git commit, ;, and pushd is not read" 0 stderr ""
run commit-checks.sh "$(pre "git commit -s -F - <<-\"EOF\"${nl}${tab}Fix the cd handling${nl}${tab}EOF")"
check "clean crate: <<- with a quoted delimiter and tabs passes" 0 stderr ""
run commit-checks.sh "$(pre "git commit -s -F - <<\\EOF${nl}Fix the cd handling${nl}EOF")"
check "clean crate: a delimiter quoted with a backslash passes" 0 stderr ""
run commit-checks.sh "$(pre "git commit -s -F - <<'EOF'${nl}Fix it${nl}EOF${nl}git commit -m y")"
check "clean crate: a commit after the here-document is still read" 2 stderr "more than one commit"
run commit-checks.sh "$(pre "git commit -s -F - <<'EOF'${nl}Fix it${nl}EOF${nl}cd ..")"
check "clean crate: a cd after the here-document is still read" 2 stderr "changes directory in a form the hook does not follow"
run commit-checks.sh "$(pre "git commit -s -F - <<'EOF'${nl}Fix it")"
check "clean crate: a here-document with no end line passes" 0 stderr ""
run commit-checks.sh "$(pre "git commit -s -F - <<EOF${nl}\$(git add -A)${nl}EOF")"
check "clean crate: a here-document with an unquoted delimiter is blocked" 2 stderr "delimiter is not quoted"
run commit-checks.sh "$(pre "git commit -m x && cat <<'EOF'${nl}git commit -m y${nl}EOF")"
check "clean crate: a here-document read by another command is blocked" 2 stderr "here-document that the commit does not read"
run commit-checks.sh "$(pre "cat >msg <<'EOF'${nl}x${nl}EOF${nl}git commit -F msg")"
check "clean crate: a here-document written before the commit is blocked" 2 stderr "$runs_before"
run commit-checks.sh "$(pre "git commit -s -m 'Don'\\''t break'")"
check "clean crate: '\\'' inside a single-quoted message passes" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -s -m "Say \"cd\" here"')"
check "clean crate: escaped double quotes inside a message pass" 0 stderr ""
run commit-checks.sh "$(pre "git commit -s -m Fix\\ it")"
check "clean crate: an escaped space in a message passes" 0 stderr ""
run commit-checks.sh "$(pre "git commit -m x # don't")"
check "clean crate: an apostrophe in a comment passes" 0 stderr ""

echo "-- cost"
TIMEFORMAT=%R
# fastest <command>: the shortest of three runs of the hook on the command, in seconds, in $fastest. The shortest run is the one least slowed by other work on a shared machine.
fastest() {
  fastest=
  for _ in 1 2 3; do
    { time run commit-checks.sh "$(pre "$1")"; } 2>"$work/time"
    fastest=$(awk -v a="$fastest" -v b="$(cat "$work/time")" 'BEGIN { print (a == "" || b + 0 < a + 0) ? b : a }')
  done
}
# timed <name> <n> <make>: "<make> n" prints a command that is not a commit. The hook passes it, and its cost is compared with its cost at a quarter of the length, both timed on the same machine, so the check does not depend on how fast the machine is.
# Cost that grows with the length gives at most 4 times; cost that grows with the square of the length gives about 16 times, so the limit is 8 times, plus 0.1 seconds so that jitter in a run of a few milliseconds is not read as growth.
# The hook must also end within 10 seconds, about 15 times its slowest run on a recent Mac and 3 times the slowest seen on a GitHub macOS runner, so a large slowdown that grows with the length still fails. A hook that never ends is stopped by the job's timeout.
timed() {
  fastest "$($3 $(($2 / 4)))"
  small=$fastest
  fastest "$($3 "$2")"
  big=$fastest
  check "clean crate: $1 is not a commit" 0 stderr ""
  out=
  err="took $big seconds, and $small seconds at a quarter of the length"
  awk -v b="$big" -v s="$small" 'BEGIN { exit !(b <= 10 && b <= 8 * s + 0.1) }' && code=0 || code=1
  check "same command: the hook ends within 10 seconds, and 4 times the length costs less than 8 times as much ($err)" 0 stderr "took"
}
# json_lines <key> <n>: n lines of JSON whose keys start with the key.
json_lines() {
  i=0
  while [ "$i" -lt "$2" ]; do
    printf '  "%s%d": "value", "k": "v",\n' "$1" "$i"
    i=$((i + 1))
  done
}
quoted_doc() { printf "cat > fixture.json <<'EOF'\n{\n%s\n}\nEOF" "$(json_lines key "$1")"; }
unquoted_doc() { printf 'cat > fixture.json <<EOF\n{\n%s\n}\nEOF' "$(json_lines "$2" "$1")"; }
plain_keys() { unquoted_doc "$1" key; }
commit_keys() { unquoted_doc "$1" commit; }
marked_words() { printf 'echo '; i=0; while [ "$i" -lt "$1" ]; do printf 'x#y \\< commit '; i=$((i + 1)); done; }
script_doc() { printf "cat > setup.sh <<'EOF'\n# release commit\n%s\nEOF" "$(i=0; while [ "$i" -lt "$1" ]; do printf 'run_step_%04d --flag value --other-flag value2 \\\n' "$i"; i=$((i + 1)); done)"; }
echo_continued() { printf 'echo commit %s' "$(i=0; while [ "$i" -lt "$1" ]; do printf 'a\\\n'; i=$((i + 1)); done)"; }
timed "a 30 KB here-document full of double quotes" 1000 quoted_doc
# The next three are sized so that a reading whose cost grows with the square of the length takes over 4 seconds on a recent Mac, far past the limit.
timed "a 46 KB here-document with an unquoted delimiter" 1500 plain_keys
timed "42 KB of plain text with comment marks, escapes, and the word commit" 3000 marked_words
timed "a 51 KB unquoted here-document whose keys say commit" 1500 commit_keys
# These two are sized so that a pattern substitution over the whole command for each backslash-newline takes over 4 seconds on a recent Mac, far past the limit.
timed "a 44 KB quoted here-document that mentions a commit, with 900 backslash-newlines" 900 script_doc
timed "echo commit with 6000 backslash-newlines" 6000 echo_continued

run commit-checks.sh 'not json'
check "input that is not JSON: the hook fails, so onFailure blocks" 1 stderr "parse error"

echo
echo "Stop hook (stop-checks.sh)"
# The stop hook cases put a stand-in for cargo first on PATH. It logs each clippy and test run to $CARGO_LOG ("start" and "end" lines for clippy, "test" and "testend" lines for the tests, a "leak" line when the lock's file descriptor 9 is open in a run, an "early" line when a clippy run starts before the file $RELEASED exists, if that variable is set, and an "incremental" line when a run may write incremental files), takes $CARGO_SLOW seconds over a clippy run, and then runs the real cargo. The hook gets its own runtime folder and a short wait, so these cases never touch the lock that the builders use.
# CARGO_INCREMENTAL=1 stands for a caller that wants incremental files, so a hook that does not turn them off shows.
export CARGO_INCREMENTAL=1
export REAL_CARGO CARGO_LOG CARGO_SLOW TEST_SLOW RELEASED XDG_RUNTIME_DIR BAGANG_CARGO_LOCK_WAIT BAGANG_STOP_BUILD_LIMIT
REAL_CARGO=$(command -v cargo)
CARGO_LOG="$work/cargo.log"
CARGO_SLOW=
TEST_SLOW=
RELEASED=
XDG_RUNTIME_DIR="$work/runtime"
lock="$XDG_RUNTIME_DIR/bagang-cargo.lock"
mkdir -m 700 "$XDG_RUNTIME_DIR"
BAGANG_CARGO_LOCK_WAIT=120
BAGANG_STOP_BUILD_LIMIT=1200
shim="$work/shim"
mkdir -p "$shim"
cat >"$shim/cargo" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
  "clippy --all-targets")
    printf 'start %s\n' "$PWD" >>"$CARGO_LOG"
    [ ! -e /proc/self/fd/9 ] || printf 'leak %s\n' "$PWD" >>"$CARGO_LOG"
    [ "$CARGO_INCREMENTAL" = 0 ] || printf 'incremental %s\n' "$PWD" >>"$CARGO_LOG"
    [ -z "$RELEASED" ] || [ -e "$RELEASED" ] || printf 'early %s\n' "$PWD" >>"$CARGO_LOG"
    [ -z "$CARGO_SLOW" ] || sleep "$CARGO_SLOW"
    "$REAL_CARGO" "$@"
    rc=$?
    printf 'end %s\n' "$PWD" >>"$CARGO_LOG"
    exit $rc
    ;;
  "test --locked")
    printf 'test %s\n' "$PWD" >>"$CARGO_LOG"
    [ ! -e /proc/self/fd/9 ] || printf 'leak %s\n' "$PWD" >>"$CARGO_LOG"
    [ "$CARGO_INCREMENTAL" = 0 ] || printf 'incremental %s\n' "$PWD" >>"$CARGO_LOG"
    [ -z "$TEST_SLOW" ] || sleep "$TEST_SLOW"
    "$REAL_CARGO" "$@"
    rc=$?
    printf 'testend %s\n' "$PWD" >>"$CARGO_LOG"
    exit $rc
    ;;
esac
exec "$REAL_CARGO" "$@"
EOF
chmod +x "$shim/cargo"
PATH="$shim:$PATH"

# expect_runs <name> <word> <n>: the cargo log holds n lines that start with the word.
expect_runs() {
  seen=$(grep -c "^$2 " "$CARGO_LOG")
  [ "$seen" = "$3" ] && code=0 || code=1
  out=
  err="seen $seen $2 lines, expected $3"
  check "$1" 0 stderr "seen"
}

make_crate b-fails
run stop-checks.sh "$(stop false)"
check "no change against origin/main: nothing runs" 0 stdout ""
printf 'notes\n' >README.md
run stop-checks.sh "$(stop false)"
check "change with no Rust code: nothing runs" 0 stdout ""
printf '// changed\n' >>src/a.rs
run stop-checks.sh "$(stop false)"
# Without flock (macOS) a stop that passes still says that there was no lock.
command -v flock >/dev/null 2>&1 && passed= || passed="work without the build lock"
check "change to module a: only a's tests run, b's failing test is not run" 0 stdout "$passed"
printf '// changed\n' >>src/b.rs
run stop-checks.sh "$(stop false)"
check "change to modules a and b: b's failing test blocks the stop" 0 stdout '"decision": "block"'
check "change to modules a and b: the tests are scoped to both" 0 stdout "cargo test --locked -- a:: b::"
check "change to modules a and b: the reason ends with the reviewer sentence" 0 stdout 'A reviewer or the verifier never changes the branch and reports this failure as a finding instead (ADR-0027 decision 1)."'
run stop-checks.sh "$(subagent_stop)"
check "same failure on SubagentStop: the subagent's stop is blocked" 0 stdout '"decision": "block"'
run stop-checks.sh "$(stop true)"
check "same failure with stop_hook_active true: stop is allowed" 0 stdout '"systemMessage"'
case "$out" in *'"decision"'*) echo "FAIL  stop_hook_active true still blocks" && failures=$((failures + 1)) ;; esac
printf '// changed\n' >>src/lib.rs
run stop-checks.sh "$(stop false)"
check "change to lib.rs: every test runs" 0 stdout "\`cargo test --locked\` failed"

make_crate b-fails
mkdir .cargo
printf '[build]\n' >.cargo/config.toml
run stop-checks.sh "$(stop false)"
check "change under .cargo: every test runs" 0 stdout "\`cargo test --locked\` failed"

make_crate b-fails
printf '' >.clippy.toml
run stop-checks.sh "$(stop false)"
check "change to .clippy.toml: every test runs" 0 stdout "\`cargo test --locked\` failed"

# The file names the toolchain already in use, so rustup installs nothing.
toolchain=$(rustup show active-toolchain 2>/dev/null)
make_crate b-fails
printf '%s\n' "${toolchain%% *}" >rust-toolchain
run stop-checks.sh "$(stop false)"
check "change to rust-toolchain: every test runs" 0 stdout "\`cargo test --locked\` failed"

make_crate b-passes
printf 'pub fn two() -> u8 {\n    let unused = 3;\n    2\n}\n' >>src/a.rs
run stop-checks.sh "$(stop false)"
check "clippy warning in module a: the stop is blocked" 0 stdout "cargo clippy --all-targets --locked -- -D warnings"

# A stand-in for cargo that runs no build: it runs the shell text in $FAKE.
fake="$work/fake"
mkdir -p "$fake"
printf '#!/usr/bin/env bash\neval "$FAKE"\n' >"$fake/cargo"
chmod +x "$fake/cargo"
export FAKE work
FAKE='echo the first line; head -c 200000 /dev/zero | tr "\0" x; echo; exit 101'
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "a failure with a line of 200000 characters: the stop is blocked" 0 stdout '"decision": "block"'
PATH="$fake:$PATH" run stop-checks.sh "$(stop true)"
check "same failure with stop_hook_active true: the message says the checks fail" 0 stdout "Stop checks fail, and the agent was already sent back once"

# path_without <command>: sets $path to the directories of PATH, with a copy of each one that holds the command that has no such command in it.
copies=0
path_without() {
  local d dirs
  path=
  IFS=: read -r -a dirs <<<"$PATH"
  for d in "${dirs[@]}"; do
    if [ -x "$d/$1" ]; then
      copies=$((copies + 1))
      mkdir -p "$work/without$copies"
      ln -s "$d"/* "$work/without$copies/"
      rm "$work/without$copies/$1"
      d="$work/without$copies"
    fi
    path="$path:$d"
  done
  path=${path#:}
}

# bump: a change to module a that was not made before.
changes=0
bump() {
  changes=$((changes + 1))
  printf '// change %s\n' "$changes" >>src/a.rs
}

if command -v flock >/dev/null 2>&1; then
  echo "-- one build at a time"
  make_crate b-passes
  bump
  crate2="$work/crate2"
  rm -rf "$crate2"
  cp -R "$crate" "$crate2"
  : >"$CARGO_LOG"
  for d in "$crate" "$crate2"; do
    stop false "$d" | CARGO_SLOW=1 TEST_SLOW=1 bash "$here/stop-checks.sh" >/dev/null 2>&1 &
  done
  wait
  order=$(awk '{ printf "%s ", $1 }' "$CARGO_LOG")
  [ "$order" = "start end test testend start end test testend " ] && code=0 || code=1
  out=
  err="order: $order"
  check "two stops at once: the second build starts after the first ended" 0 stderr "order"
  expect_runs "two stops at once: cargo does not inherit the lock's file descriptor" leak 0
  expect_runs "two stops at once: no run writes incremental files" incremental 0

  echo "-- a process that outlives its parent"
  # The left process keeps the output of cargo open. The hook must end without it, and the lock must be free.
  make_crate b-passes
  bump
  FAKE='sleep 300 & echo $! >>"$work/left.pids"; exit 0'
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  flock -n "$lock" true && code=0 || code=1
  while read -r pid; do kill "$pid" || code=1; done <"$work/left.pids"
  out=
  err="left behind"
  check "a check leaves a process behind: the hook ends without it and the lock is free" 0 stderr "left behind"

  if command -v timeout >/dev/null 2>&1; then
    # A cancelled hook: the build it leaves behind keeps the lock until it ends.
    FAKE='printf "%s\n" "$$" >"$work/fake.pid"; exec sleep 60'
    rm -f "$work/fake.pid"
    stop false | TMPDIR="$work" PATH="$fake:$PATH" bash "$here/stop-checks.sh" >/dev/null 2>&1 &
    hook=$!
    for _ in $(seq 100); do [ ! -s "$work/fake.pid" ] || break; sleep 0.1; done
    kill -KILL "$hook"
    wait "$hook" 2>/dev/null
    flock -n "$lock" true && code=1 || code=0
    out=
    err="lock taken"
    check "the hook is killed during a build: the build still holds the lock" 0 stderr "lock taken"
    kill "$(cat "$work/fake.pid")"
    flock -w 10 "$lock" true && code=0 || code=1
    check "same build: the lock is free after it ends" 0 stderr "lock taken"
  fi

  # hold <seconds>: another process takes the lock for that long, in the background as $holder. Just before it lets go it makes the file $RELEASED, if that variable is set.
  hold() {
    flock -o "$lock" sh -c 'sleep "$1"; [ -z "$RELEASED" ] || : >"$RELEASED"' sh "$1" &
    holder=$!
    for _ in $(seq 300); do flock -n "$lock" true || break; sleep 0.1; done
  }
  echo "-- the wait for the lock"
  make_crate b-passes
  bump
  : >"$CARGO_LOG"
  BAGANG_CARGO_LOCK_WAIT=1
  # Another process holds the lock until the file is gone, but at most 5 minutes.
  : >"$work/held"
  flock -o "$lock" sh -c 'for _ in $(seq 1500); do [ -e "$1" ] || break; sleep 0.2; done' sh "$work/held" &
  holder=$!
  for _ in $(seq 300); do flock -n "$lock" true || break; sleep 0.1; done
  # This stand-in for flock notes how it is called.
  real_flock=$(command -v flock)
  export real_flock
  mkdir -p "$work/waits"
  printf '#!/usr/bin/env bash\necho "$*" >>"$work/waits/calls"\nexec "$real_flock" "$@"\n' >"$work/waits/flock"
  chmod +x "$work/waits/flock"
  PATH="$work/waits:$PATH" run stop-checks.sh "$(stop false)"
  check "lock held past the wait: the stop is blocked" 0 stdout '"decision": "block"'
  check "same stop: the reason says the checks did not run" 0 stdout "did not run"
  check "same stop: the reason names the held lock" 0 stdout "another build held $lock for 1 seconds"
  check "same stop: the reason says what to do about a held lock" 0 stdout "the next stop is allowed even when they fail. If this session holds the lock itself, release it first."
  expect_runs "same stop: clippy does not run" start 0
  expect_runs "same stop: the tests do not run" test 0
  flock -n "$lock" true && code=1 || code=0
  out=
  err="lock held"
  check "same stop: the wait ends after the limit, not when the lock is free" 0 stderr "lock held"
  err="flock was called with: $(cat "$work/waits/calls")"
  [ "$err" = "flock was called with: -w 1 -E 200 9" ] && code=0 || code=1
  check "same stop: the hook waits once, and exactly as long as the limit" 0 stderr "flock was called"
  run stop-checks.sh "$(stop true)"
  check "same lock, stop_hook_active true: the message says the checks did not run" 0 stdout "did not run"
  check "same lock, stop_hook_active true: the message names the held lock" 0 stdout "another build held $lock for 1 seconds"
  check "same lock, stop_hook_active true: the stop is allowed" 0 stdout '"systemMessage"'
  case "$out" in *'"decision"'*) echo "FAIL  stop_hook_active true still blocks when the wait ran out" && failures=$((failures + 1)) ;; esac
  rm "$work/held"
  wait "$holder"
  BAGANG_CARGO_LOCK_WAIT=120
  run stop-checks.sh "$(stop false)"
  check "lock free again: the stop is allowed" 0 stdout ""
  expect_runs "lock free again: the tests run, the wait that ran out left no pass behind" test 1

  bump
  RELEASED="$work/released"
  rm -f "$RELEASED"
  hold 3
  run stop-checks.sh "$(stop false)"
  check "lock freed within the wait: the stop is allowed" 0 stdout ""
  expect_runs "lock freed within the wait: the checks run" test 2
  expect_runs "same stop: clippy started only after the other process let go of the lock" early 0
  wait "$holder"
  RELEASED=

  bump
  hold 7
  FAKE=:
  BAGANG_STOP_BUILD_LIMIT=5 PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a wait longer than the build limit: the build still gets its whole limit" 0 stdout ""
  wait "$holder"

  echo "-- the lock cannot be taken"
  # not_run_cases <name> <cause>: the stop hook runs no check, says so, names the cause, and does not promise that another stop runs them; the retry is allowed.
  not_run_cases() {
    bump
    : >"$CARGO_LOG"
    run stop-checks.sh "$(stop false)"
    check "$1: the stop is blocked" 0 stdout '"decision": "block"'
    check "$1: the reason says the checks did not run" 0 stdout "did not run"
    check "$1: the reason names the cause" 0 stdout "$2"
    check "$1: the reason says that stopping again does not help" 0 stdout "Stopping again does not run them"
    run stop-checks.sh "$(stop true)"
    check "$1, stop_hook_active true: the message says the checks did not run" 0 stdout "did not run"
    check "$1, stop_hook_active true: the message names the cause" 0 stdout "$2"
    check "$1, stop_hook_active true: the stop is allowed" 0 stdout '"systemMessage"'
    case "$out" in *'"decision"'*) echo "FAIL  $1, stop_hook_active true: the stop is still blocked" && failures=$((failures + 1)) ;; esac
    expect_runs "$1: clippy does not run" start 0
    expect_runs "$1: the tests do not run" test 0
  }
  mkdir -p "$work/badflock"
  printf '#!/bin/sh\nexit 1\n' >"$work/badflock/flock"
  chmod +x "$work/badflock/flock"
  PATH="$work/badflock:$PATH" not_run_cases "flock fails" "flock failed on $lock"
  XDG_RUNTIME_DIR="$work/no-such-folder" not_run_cases "the runtime folder does not exist" "no-such-folder/bagang-cargo.lock cannot be opened"
  hooktmp="$work/no-such-folder" not_run_cases "no temporary file" "no temporary file can be made in $work/no-such-folder"
  BAGANG_STOP_BUILD_LIMIT=20m not_run_cases "a build limit that is no number" "must be whole numbers of seconds"
  BAGANG_CARGO_LOCK_WAIT=5m not_run_cases "a wait that is no number" "must be whole numbers of seconds"

  # A pipe has no writer, so an open that waits for one would never end; the time limit, where the system has `timeout`, turns that into a failed case.
  limit60=()
  ! command -v timeout >/dev/null 2>&1 || limit60=(timeout 60)
  rm -f "$lock"
  mkfifo "$lock"
  bump
  : >"$CARGO_LOG"
  out=$(stop false | ${limit60[@]+"${limit60[@]}"} bash "$here/stop-checks.sh" 2>"$work/err")
  code=$?
  err=$(cat "$work/err")
  drop_reason
  check "a named pipe at the lock path: the hook does not hang" 0 stdout ""
  expect_runs "a named pipe at the lock path: the checks run" test 1
  rm -f "$lock"

  echo "-- no runtime folder"
  bump
  : >"$CARGO_LOG"
  out=$(stop false | env -u XDG_RUNTIME_DIR bash "$here/stop-checks.sh" 2>"$work/err")
  code=$?
  err=$(cat "$work/err")
  check "no XDG_RUNTIME_DIR: the message says there was no lock" 0 stdout "work without the build lock: XDG_RUNTIME_DIR is not set"
  case "$out" in *'"decision"'*) echo "FAIL  no XDG_RUNTIME_DIR: the stop is blocked" && failures=$((failures + 1)) ;; esac
  expect_runs "no XDG_RUNTIME_DIR: the checks run without a lock" test 1

else
  echo "-- no flock command here: the cases for the lock are skipped"
fi

if command -v timeout >/dev/null 2>&1; then
  echo "-- the build limit"
  make_crate b-passes
  bump
  : >"$CARGO_LOG"
  BAGANG_STOP_BUILD_LIMIT=1
  CARGO_SLOW=120
  SECONDS=0
  run stop-checks.sh "$(stop false)"
  secs=$SECONDS
  check "a build past its limit: the stop is blocked" 0 stdout '"decision": "block"'
  check "same stop: the reason says the checks did not run" 0 stdout "did not run"
  check "same stop: the reason names the limit" 0 stdout "did not end within the limit of 1 seconds"
  check "same stop: the reason says that the tests did not run either" 0 stdout "no check after it ran"
  [ "$secs" -le 100 ] && code=0 || code=1
  out=
  err="ended after $secs seconds"
  check "same stop: the hook ends at the limit, not with the build" 0 stderr "ended after"
  expect_runs "same stop: the tests do not run" test 0
  run stop-checks.sh "$(stop true)"
  check "same build, stop_hook_active true: the message says the code is unchecked" 0 stdout "The code is unchecked"
  case "$out" in *'"decision"'*) echo "FAIL  stop_hook_active true still blocks at the build limit" && failures=$((failures + 1)) ;; esac
  CARGO_SLOW=

  # clippy uses 4 of the 100 seconds, so the tests get at most 96. This stand-in for timeout notes the limit it gets, and ends the tests after 2 seconds. The time limit of the key, the only one for bash, is not a part of this.
  BAGANG_STOP_BUILD_LIMIT=100
  FAKE='case $1 in clippy) sleep 4 ;; *) echo the test that hangs; sleep 60 ;; esac'
  real_timeout=$(command -v timeout)
  export real_timeout
  mkdir -p "$work/notes"
  printf '#!/usr/bin/env bash\n[ "$4" != bash ] || exec "$real_timeout" "$@"\necho "$3" >>"$work/limits"\necho "$1 $2" >>"$work/kills"\n[ "$(wc -l <"$work/limits")" -eq 1 ] || set -- "$1" "$2" 2 "${@:4}"\nexec "$real_timeout" "$@"\n' >"$work/notes/timeout"
  chmod +x "$work/notes/timeout"
  PATH="$work/notes:$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "clippy and the tests together pass the limit: the stop is blocked" 0 stdout '"decision": "block"'
  check "same stop: the reason names the tests" 0 stdout "cargo test --locked -- a::"
  check "same stop: the reason shows the last output" 0 stdout "the test that hangs"
  [ "$(tail -n 1 "$work/limits")" -le 96 ] && code=0 || code=1
  out=
  err="limits: $(tr '\n' ' ' <"$work/limits")"
  check "same stop: clippy and the tests share one limit" 0 stderr "limits: 100 "
  err="timeout was called with: $(sort -u "$work/kills")"
  [ "$err" = "timeout was called with: -k 10" ] && code=0 || code=1
  check "same stop: a build that ignores the stop signal is killed after exactly 10 seconds" 0 stderr "timeout was called"

  # A limit of 0 means no limit to the timeout command.
  BAGANG_STOP_BUILD_LIMIT=0
  FAKE='echo ran >"$work/fake.ran"'
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "no time left: the stop is blocked" 0 stdout "did not end within the limit of 0 seconds"
  [ ! -e "$work/fake.ran" ] && code=0 || code=1
  out=
  err="cargo started"
  check "no time left: cargo does not start" 0 stderr "cargo started"

  BAGANG_STOP_BUILD_LIMIT=1
  FAKE='trap "" TERM; for _ in $(seq 120); do sleep 1; done'
  SECONDS=0
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  secs=$SECONDS
  check "a build that ignores the stop signal: the stop is blocked" 0 stdout "did not end within the limit of 1 seconds"
  [ "$secs" -le 100 ] && code=0 || code=1
  out=
  err="ended after $secs seconds"
  check "same build: it is killed soon after the limit" 0 stderr "ended after"

  # The first two bytes of a character of four, and then the limit.
  FAKE='printf "cut here \360\237"; exec sleep 60'
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "the limit cuts the output inside a character: the stop is blocked with the output" 0 stdout "cut here"

  # This stand-in for timeout lets clippy end well after the limit, so no time is left for the tests.
  mkdir -p "$work/slowtimeout"
  printf '#!/usr/bin/env bash\nshift 3\nexec "$@"\n' >"$work/slowtimeout/timeout"
  chmod +x "$work/slowtimeout/timeout"
  FAKE='echo output of clippy; sleep 2.5'
  PATH="$work/slowtimeout:$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "clippy uses up the limit and passes: the stop is blocked because of the tests" 0 stdout "cargo test --locked -- a::\` did not end within the limit"
  case "$out" in *"output of clippy"*) echo "FAIL  same stop: the reason shows the output of clippy as that of the tests" && failures=$((failures + 1)) ;; esac
  BAGANG_STOP_BUILD_LIMIT=1200
fi

echo "-- limits with a leading zero"
make_crate b-passes
bump
FAKE='echo "$1" >>"$work/fake.log"'
: >"$work/fake.log"
BAGANG_CARGO_LOCK_WAIT=08 BAGANG_STOP_BUILD_LIMIT=08 PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "limits of 08 seconds: the stop is allowed" 0 stdout "$passed"
[ "$(paste -sd' ' "$work/fake.log")" = "clippy test" ] && code=0 || code=1
out=
err="ran: $(paste -sd' ' "$work/fake.log")"
check "limits of 08 seconds: both checks run" 0 stderr "ran"

echo "-- no timeout command"
path_without timeout
FAKE='echo "$1" >>"$work/fake.log"; [ ! -e /proc/self/fd/9 ] || echo leak >>"$work/fake.log"; [ "$CARGO_INCREMENTAL" = 0 ] || echo incremental >>"$work/fake.log"; [ "$1" != "$FAILS" ] || { echo output of "$1"; exit 101; }'
export FAILS
for FAILS in clippy test none; do
  : >"$work/fake.log"
  PATH="$fake:$path" run stop-checks.sh "$(stop false)"
  case $FAILS in
    none) check "no timeout command, both checks pass: the stop is allowed" 0 stdout "$passed" ;;
    *)
      check "no timeout command, $FAILS fails: the stop is blocked" 0 stdout '"decision": "block"'
      check "no timeout command, $FAILS fails: the reason shows its output" 0 stdout "output of $FAILS"
      ;;
  esac
done
[ "$(paste -sd' ' "$work/fake.log")" = "clippy test" ] && code=0 || code=1
out=
err="ran: $(paste -sd' ' "$work/fake.log")"
check "no timeout command: both checks run, without the lock's file descriptor and without incremental files" 0 stderr "ran"

echo "-- changes that are hard to see"
# Every name git would quote, that holds a line end, or that is a pattern matching a module.
FAKE='echo "ran: $*"; [ "$1" != test ] || exit 101'
all="ran: test --locked\n"
for name in é 'a"b' 'a\b' $'a\tb' $'a\nb' '*' '?' '[ab]' --skip=b; do
  make_crate b-passes
  # git can be set up to print such a name as it is.
  git config core.quotePath false
  mkdir docs
  printf 'notes\n' >"docs/$name.md"
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a new document named $(printf '%q' "$name"): nothing runs" 0 stdout ""
  git add docs
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a tracked document named $(printf '%q' "$name"): nothing runs" 0 stdout ""
  printf '// new\n' >"src/$name.rs"
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a new Rust file named $(printf '%q' "$name"): every test runs, and the failure blocks the stop" 0 stdout "$all"
  git add src
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a tracked Rust file named $(printf '%q' "$name"): every test runs, and the failure blocks the stop" 0 stdout "$all"
done
# Some versions of bash skip the end of a name that ends in half a character, and take the next name for a part of it. macOS refuses such a name.
for name in $'x\351' $'x\303' $'x\360\237'; do
  make_crate b-passes
  mkdir docs
  : 2>/dev/null >"docs/$name" || continue
  git add docs
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a document named $(printf '%q' "$name"): nothing runs" 0 stdout ""
  bump
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a document named $(printf '%q' "$name") and a changed module: its checks run, and the failure blocks the stop" 0 stdout "ran: test --locked -- a::\n"
done
for path in src/lib.rs src/main.rs src/bin/x.rs src/bin/x.txt build.rs tests/x.rs tests/x.txt benches/x.rs examples/x.rs Cargo.toml Cargo.lock rust-toolchain.toml rust-toolchain clippy.toml .clippy.toml .cargo/config.toml; do
  make_crate b-passes
  mkdir -p "$(dirname "$path")"
  echo >>"$path"
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "only $path changed: every test runs, and the failure blocks the stop" 0 stdout "$all"
done
for setting in GIT_LITERAL_PATHSPECS GIT_GLOB_PATHSPECS GIT_NOGLOB_PATHSPECS; do
  make_crate b-passes
  mkdir src/n
  printf '// new\n' >src/n/c.rs
  export "$setting=1"
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  unset "$setting"
  check "$setting is set and a module changed: its checks run, and the failure blocks the stop" 0 stdout "ran: test --locked -- n::c::\n"
done
make_crate b-passes
bump
real_bash=$(command -v bash)
export real_bash
mkdir -p "$work/option"
printf '#!/bin/sh\nexec env SHELLOPTS="$shell_option" "$real_bash" "$@"\n' >"$work/option/bash"
chmod +x "$work/option/bash"
export shell_option=keyword
PATH="$work/option:$fake:$PATH" run stop-checks.sh "$(stop false)"
check "bash starts with -k and a module changed: its checks run, and the failure blocks the stop" 0 stdout "ran: test --locked -- a::\n"
shell_option=errexit
PATH="$work/option:$fake:$PATH" run stop-checks.sh "$(stop true)"
check "bash starts with -e and a check fails on the second stop: the user gets a message" 0 stdout '"systemMessage"'
check "same stop: the message says the checks fail" 0 stdout "Stop checks fail, and the agent was already sent back once"
make_crate b-passes
mkdir tests
chmod 000 tests
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
chmod 755 tests
check "git warns about a folder it cannot read: every test runs, and the failure blocks the stop" 0 stdout "$all"
make_crate b-passes
printf 'notes\n' >notes.md
hooktmp="$work/no-such-folder" PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "a new document, and no temporary file can be made: nothing runs" 0 stdout ""
make_crate b-passes
mkdir docs
git mv src/b.rs docs/b.txt
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "a module moved out of src: its checks run, and the failure blocks the stop" 0 stdout "ran: test --locked -- b::\n"
make_crate b-passes
mkdir tests
printf '%s\n' '#[test]' 'fn holds() {' '    assert_eq!(1 + 1, 2);' '}' >tests/c.rs
git add tests
git -c user.name=t -c user.email=t@t.invalid commit -q -m tests
git update-ref refs/remotes/origin/main HEAD
git mv tests/c.rs src/c.rs
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "a file moved from tests to src: every test runs, and the failure blocks the stop" 0 stdout "$all"
make_crate b-passes
bump
real_git=$(command -v git)
export real_git
mkdir -p "$work/losesfolder"
printf '#!/usr/bin/env bash\n"$real_git" "$@" || exit\ncase " $* " in *" ls-files "*) mv "$TMPDIR" "$TMPDIR.moved" ;; esac\n' >"$work/losesfolder/git"
chmod +x "$work/losesfolder/git"
for active in false true; do
  PATH="$work/losesfolder:$fake:$PATH" run stop-checks.sh "$(stop "$active")"
  check "the temporary folder is lost while git lists the changes, stop_hook_active $active: the message says so" 0 stdout "no temporary file can be made in $work/hooktmp"
  case "$active$out" in
    false*'"decision": "block"'* | true*"The code is unchecked."*) ;;
    *) echo "FAIL  the temporary folder is lost while git lists the changes, stop_hook_active $active: wrong decision" && failures=$((failures + 1)) ;;
  esac
  rm -r "$work/hooktmp.moved"
  mkdir "$work/hooktmp"
done

echo "-- no common commit with origin/main"
mkdir -p "$work/badgit"
cat >"$work/badgit/git" <<'EOF2'
#!/usr/bin/env bash
case " $* " in
  *" $refused "*)
    [ -z "$partly" ] || "$real_git" "$@"
    echo "fatal: detected dubious ownership in repository" >&2
    exit 128
    ;;
esac
exec "$real_git" "$@"
EOF2
chmod +x "$work/badgit/git"
export refused partly
partly=
refused=merge-base
for cause in missing broken "not readable"; do
  make_crate b-passes
  nogit=
  case "$cause" in
    missing) rm .git/refs/remotes/origin/main ;;
    broken) printf 'broken' >.git/refs/remotes/origin/main ;;
    *) nogit="$work/badgit:" ;;
  esac
  PATH="$nogit$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "origin/main is $cause, and nothing else changed: every test runs, and the failure blocks the stop" 0 stdout "$all"
  bump
  PATH="$nogit$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "origin/main is $cause, and a module changed: every test runs, and the failure blocks the stop" 0 stdout "$all"
done
for format in sha1 sha256; do
  make_crate b-passes
  rm -rf .git
  git init --quiet --object-format="$format" .
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a new $format repository with no commit: every test runs, and the failure blocks the stop" 0 stdout "$all"
  git add -A
  git -c user.name=t -c user.email=t@t.invalid commit -q -m base
  PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "a $format repository with a commit and no origin/main: every test runs, and the failure blocks the stop" 0 stdout "$all"
done

echo "-- git refuses the repository or cannot list the changes"
FAKE='touch "$built"'
built="$work/built"
export built
# expect_no_build <name> <text of git>: the stop is blocked once with git's own message, the next one is allowed as unchecked, and no cargo starts.
expect_no_build() {
  PATH="$nogit$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "$1: the stop is blocked" 0 stdout '"decision": "block"'
  check "$1: the reason holds the message of git" 0 stdout "$2"
  PATH="$nogit$fake:$PATH" run stop-checks.sh "$(stop true)"
  check "$1, stop_hook_active true: the stop is allowed, and the message says that the code is unchecked" 0 stdout "The code is unchecked."
  case "$out" in *'"decision"'*) echo "FAIL  $1: stop_hook_active true still blocks" && failures=$((failures + 1)) ;; esac
  [ ! -e "$built" ] && code=0 || code=1
  out=
  err="cargo log"
  check "$1: no cargo starts" 0 stderr "cargo log"
  rm -f "$built"
}
nogit=
for broken in .git/index .git/HEAD; do
  make_crate b-passes
  bump
  printf 'broken' >"$broken"
  expect_no_build "git cannot read $broken" "git cannot list the changes: "
done
nogit="$work/badgit:"
for refused in diff ls-files; do
  for partly in "" 1; do
    make_crate b-passes
    printf 'notes\n' >notes.md
    expect_no_build "git $refused fails${partly:+ after its list}, and no Rust file changed" "fatal: detected dubious ownership in repository"
    bump
    expect_no_build "git $refused fails${partly:+ after its list}" "fatal: detected dubious ownership in repository"
  done
done
nogit=
make_crate b-passes
bump
# Without the git config of the machine: it can trust every folder (`safe.directory = *`), and git then refuses none.
export GIT_TEST_ASSUME_DIFFERENT_OWNER=1 GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
expect_no_build "git refuses the repository of another account" "dubious ownership"
unset GIT_TEST_ASSUME_DIFFERENT_OWNER GIT_CONFIG_NOSYSTEM GIT_CONFIG_GLOBAL
FAKE='echo "ran: $*"; [ "$1" != test ] || exit 101'
make_crate b-passes
bump
PATH="$fake:$PATH" run stop-checks.sh "$(stop false "$PWD/src/gone")"
check "the folder of the session is gone: the checks run, and the failure blocks the stop" 0 stdout "ran: test --locked -- a::\n"
mkdir -p "$work/no-repository"
PATH="$fake:$PATH" run stop-checks.sh "$(stop false "$work/no-repository")"
check "a session outside every repository: the stop is allowed" 0 stdout ""

# A failed check must never end in a stop that passes because the decision could not be written. Exit status 2 blocks a stop, but Claude Code takes it for a missing script, and lets the stop pass, when standard output is empty and standard error holds "No such file", which this jq prints.
echo "-- the decision cannot be written"
mkdir -p "$work/badjq"
printf '#!/bin/sh\necho "jq: libjq.so.1: cannot open shared object file: No such file or directory" >&2\nexit 127\n' >"$work/badjq/jq"
chmod +x "$work/badjq/jq"
path_without jq
not_written="could not write its decision"
for broken in "jq always fails=$work/badjq:$PATH" "no jq command=$path"; do
  name=${broken%%=*}
  make_crate b-fails
  PATH="${broken#*=}" run stop-checks.sh "$(stop false)"
  check "$name, no change: the stop is allowed" 0 stdout ""
  printf '// changed\n' >>src/a.rs
  printf '// changed\n' >>src/b.rs
  PATH="${broken#*=}" run stop-checks.sh "$(stop false)"
  check "$name, a test fails: the stop is blocked" 2 stderr "$not_written"
  check "$name, a test fails: standard output is not empty" 2 stdout "$not_written"
  PATH="${broken#*=}" run stop-checks.sh "$(subagent_stop)"
  check "$name, a test fails on SubagentStop: the subagent's stop is blocked" 2 stderr "$not_written"
  PATH="${broken#*=}" run stop-checks.sh "$(stop true)"
  check "$name, a test fails and stop_hook_active true: the stop is allowed with a message" 1 stderr "$not_written"
  make_crate b-passes
  bump
  PATH="${broken#*=}" run stop-checks.sh "$(stop false)"
  # Without flock a stop that passes has a note to write, and the note cannot be written.
  [ -z "$passed" ] && want=0 || want=1
  check "$name, every check passes: the stop is allowed" "$want" stdout ""
done
bump
FAKE='exit 101'
input='{"last_assistant_message": "\"stop_hook_active\": true", "stop_hook_active": false}'
PATH="$work/badjq:$fake:$PATH" run stop-checks.sh "$input"
check "jq always fails, the agent's message names the flag: the stop is blocked" 2 stderr "$not_written"
# bash reads this file first, so the function stands in for flock and ends the hook.
printf 'flock() { exit 1; }\n' >"$work/ends-early"
BASH_ENV="$work/ends-early" PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "the hook ends before its decision: the stop is blocked" 2 stderr "$not_written"
# jq writes a valid but empty decision when its input is lost, so the hook must notice an input that did not arrive whole.
real_jq=$(command -v jq)
export real_jq
mkdir -p "$work/cutjq"
cat >"$work/cutjq/jq" <<'EOF'
#!/usr/bin/env bash
[ "$1" = -Rs ] || exec "$real_jq" "$@"
text=$(cat)
printf '%s' "${text:0:$((${#text} * KEEP / 100))}" | "$real_jq" "$@"
EOF
chmod +x "$work/cutjq/jq"
export KEEP
for KEEP in 0 50 99; do
  PATH="$work/cutjq:$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "jq gets $KEEP% of its input, a check fails: the stop is blocked" 2 stderr "$not_written"
  PATH="$work/cutjq:$fake:$PATH" run stop-checks.sh "$(stop true)"
  check "jq gets $KEEP% of its input, a check fails and stop_hook_active true: the stop is allowed with a message" 1 stderr "$not_written"
  BAGANG_STOP_BUILD_LIMIT=no PATH="$work/cutjq:$fake:$PATH" run stop-checks.sh "$(stop false)"
  check "jq gets $KEEP% of its input, the checks did not run: the stop is blocked" 2 stderr "$not_written"
done
FAKE='printf "a\036b"; exit 101'
PATH="$work/cutjq:$fake:$PATH" run stop-checks.sh "$(stop false)"
check "jq gets 99% of its input and the output holds the control character 036: the stop is blocked" 2 stderr "$not_written"
KEEP=100
PATH="$work/cutjq:$fake:$PATH" run stop-checks.sh "$(stop false)"
check "same output and the whole input: the stop is blocked with the output, without that character" 0 stdout 'output:\nab\nA reviewer'
mkdir -p "$work/emptyjq"
printf '#!/usr/bin/env bash\n[ "$1" = -Rs ] || exec "$real_jq" "$@"\n' >"$work/emptyjq/jq"
chmod +x "$work/emptyjq/jq"
PATH="$work/emptyjq:$fake:$PATH" run stop-checks.sh "$(stop false)"
check "jq succeeds and writes nothing: the stop is blocked" 2 stderr "$not_written"
crate=$PWD
odd="$work/odd"$'\036'"name"
mv "$crate" "$odd"
PATH="$fake:$PATH" run stop-checks.sh "$(jq -nc --arg d "$odd" '{cwd: $d, stop_hook_active: false}')"
check "the control character 036 in the folder name: the stop is blocked with its reason" 0 stdout '"reason": "`cargo clippy'
PATH="$fake:$PATH" run stop-checks.sh "$(jq -nc --arg d "$odd" '{cwd: $d, stop_hook_active: true}')"
check "same folder and stop_hook_active true: the stop is allowed with a message" 0 stdout "Stop checks fail, and the agent was already sent back once"
case "$out" in *'"decision"'*) code=1 ;; *) code=0 ;; esac
err="no decision"
check "same stop: nothing sends the agent back again" 0 stderr "no decision"
mv "$odd" "$crate"
cd "$crate"
# The output is cut to its last 100000 bytes. These 5 bytes after the two-byte characters put the cut inside a character.
FAKE='printf "\303\251%.0s" $(seq 60000); echo " end"; exit 101'
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "long output cut inside a character: the stop is blocked with the end of the output" 0 stdout 'éé end\nA reviewer'
[ "$(printf '%s' "$out" | jq -r .reason | wc -c)" -le 101000 ] && code=0 || code=1
out=
err="the reason is short enough"
check "same stop: the reason holds at most 100000 bytes of output" 0 stderr "short enough"
FAKE='exit 101'
long=$(printf 'n%.0s' $(seq 200))
for i in $(seq 700); do : >"src/$long$i.rs"; done
FAKE='[ "$1" != test ]'
PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "a failure with 140000 characters of module names: the stop is blocked with its reason" 0 stdout '"decision": "block"'
PATH="$fake:$PATH" run stop-checks.sh "$(stop true)"
check "same failure with stop_hook_active true: the message says the checks fail" 0 stdout "Stop checks fail, and the agent was already sent back once"

check_tmp_empty "the stops so far leave no temporary file behind"
echo "-- the output file is lost between the checks"
FAKE='[ "$1" != clippy ] || mv "$TMPDIR" "$TMPDIR.moved"' PATH="$fake:$PATH" run stop-checks.sh "$(stop false)"
check "clippy passes and the output file is gone: the stop is blocked, and the reason names the file" 0 stdout "cannot be written"
rm -r "$work/hooktmp.moved"
mkdir "$work/hooktmp"

# At its timeout Claude Code cancels a Stop hook, discards its output and lets the stop pass, so the timeout must be longer than the hook's own two limits.
echo "-- the hook timeout"
limits=$(sed -n 's/^[a-z]*_limit=\${[A-Z_]*:-\([0-9]*\)}$/\1/p' "$here/stop-checks.sh" | paste -sd+ -)
[ "$limits" = 300+1200 ] && code=0 || code=1
out=
err="the limits are $limits"
check "the wait is 300 seconds and the build 1200" 0 stderr "the limits are"
# A key is computed three times at most, and timeout gives each command some seconds to end: 5 for a key, 10 for each of the two checks.
key_limit=$(sed -n 's/^key_limit=\([0-9]*\)$/\1/p' "$here/stop-checks.sh")
limits="$limits+3*(${key_limit:-none}+5)+20"
for event in Stop SubagentStop; do
  t=$(jq -r --arg e "$event" '[.hooks[$e][].hooks[] | select(.args[0] | endswith("stop-checks.sh")) | .timeout // 0] | min // 0' "$here/../settings.json")
  case "$limits" in *none*) false ;; [0-9]*+[0-9]*) [ "$t" -gt $((limits)) ] ;; *) false ;; esac && code=0 || code=1
  out=
  err="$event timeout is $t seconds, the hook's own limits are $limits"
  check "$event hook: the timeout is longer than the wait, the build and the keys" 0 stderr "timeout is"
done

echo "-- no flock command"
make_crate b-fails
bump
printf '// changed\n' >>src/b.rs
rm -f "$lock"
: >"$CARGO_LOG"
path_without flock
PATH="$path" run stop-checks.sh "$(stop false)"
check "no flock command: the checks run and the failing test blocks the stop" 0 stdout '"decision": "block"'
check "no flock command: the message says there was no lock" 0 stdout "work without the build lock: this system has no flock command"
[ ! -e "$lock" ] && code=0 || code=1
out=
err="lock file taken"
check "no flock command: no lock file is made" 0 stderr "taken"
check_tmp_empty "the stop hook leaves no temporary file behind"

echo "-- a pass that is on record"
make_crate b-passes
real_sysroot=$(rustc --print sysroot)
: >clippy.toml
: >rust-toolchain.toml
git add -A
git -c user.name=t -c user.email=t@t.invalid commit -q --amend --no-edit
git update-ref refs/remotes/origin/main HEAD
bump
# These cases build nothing. The stand-in for cargo notes each run and does what the file $own/does says; only `cargo metadata` is the real one, and it fails when it could use the network. The other stand-ins make each part of the toolchain a file that a case can change. The hook runs from a copy, so a case can change the hook too.
own="$work/own"
bin="$own/home/.cargo/bin"
hooks_dir=$here
here="$own/hooks"
mkdir -p "$bin" "$here" "$own/sysroot/bin" "$own/sysroot/lib" "$own/far"
cp "$hooks_dir/stop-checks.sh" "$here/"
: >"$own/sysroot/lib/librustc.so"
printf '#!/usr/bin/env bash\nown="%s"\n[ "$1" != metadata ] || [[ " $* " == *" --offline "* ]] || exit 1\n[ "$1" != metadata ] || RUSTC="%s/bin/rustc" exec "%s/bin/cargo" "$@"\necho "$*" >>"$own/runs"\n. "$own/does"\n' "$own" "$real_sysroot" "$real_sysroot" >"$own/sysroot/bin/cargo"
printf '#!/usr/bin/env bash\nown="%s"\ncase "$*" in "--print sysroot") echo "$own/sysroot" ;; *) exit 1 ;; esac\n' "$own" >"$own/sysroot/bin/rustc"
printf '#!/bin/sh\n' | tee "$own/sysroot/bin/rustdoc" "$own/sysroot/bin/cargo-clippy" "$own/sysroot/bin/clippy-driver" >"$bin/cc"
# On the PATH the programs are links to rustup. It takes a program that the toolchain does not have from another one, here far.
printf '#!/bin/sh\np=${0##*/}\nfor d in "%s" "%s"; do [ ! -x "$d/$p" ] || exec "$d/$p" "$@"; done\nexit 1\n' "$own/sysroot/bin" "$own/far" >"$bin/rustup"
chmod +x "$own/sysroot/bin"/* "$bin/cc" "$bin/rustup"
for p in cargo rustc rustdoc cargo-clippy clippy-driver; do ln -s rustup "$bin/$p"; done
: >"$own/does"
# The hook gives no key while a variable is set that it does not know, so these cases run with a few known ones only, whatever is set where this file runs.
old_exports=$(export -p)
while IFS= read -r v; do
  case $v in PATH | HOME | XDG_RUNTIME_DIR | BAGANG_CARGO_LOCK_WAIT | BAGANG_STOP_BUILD_LIMIT) ;; *) export -n "${v?}" ;; esac
done < <(compgen -e)
known_variables=1
# These programs of this system are foreign to the stand-in for the toolchain.
for p in cargo rustc rustdoc cargo-clippy clippy-driver; do
  path_without "$p"
  PATH=$path
done
PATH="$bin:$PATH"
unset CARGO_HOME
HOME="$own/home"

# stops <name> <n> [text]: the stop is allowed, cargo ran n times (2 is clippy and the tests, 0 is a skip), and the hook says the text. Without a text, a skip says when the state passed, and a run says nothing, or that there was no lock.
stops() {
  : >"$own/runs"
  run stop-checks.sh "$(stop false)"
  ran=$(wc -l <"$own/runs")
  [ "$code" -eq 0 ] && [ $((ran)) -eq "$2" ] && code=0 || code=1
  case "$out" in *'"decision"'*) code=1 ;; esac
  want=${3-$passed}
  [ "$2" -ne 0 ] || want=${3-"Stop checks skipped: the same state passed at 20"}
  check "$1: cargo runs $2 times" 0 stdout "$want"
}
# covered <name> <change>: after the change the checks run again, and then its repeat is skipped, so the next case starts from a pass on record.
covered() {
  eval "$2"
  stops "$1" 2
  stops "$1, repeated" 0
}
# refused <name> <change> <undo> <reason>: with the change nothing is skipped, not even a repeat, and the hook says why. After the undo a stop is skipped again, at the latest after one more run: a file that is put back has a new change time.
refused() {
  eval "$2"
  stops "$1" 2 "$4"
  stops "$1, repeated" 2 "$4"
  eval "$3"
  run stop-checks.sh "$(stop false)"
  stops "$1, undone" 0
}
# not_recorded <name> <what cargo does> [undo]: a run in which cargo does this leaves no pass behind.
not_recorded() {
  bump
  printf '%s\n' "$2" >"$own/does"
  run stop-checks.sh "$(stop false)"
  : >"$own/does"
  eval "${3-}"
  stops "$1: the next stop on the same state" 2
}

# With GNU find the hook gives a key only when there is a timeout command, and the cases set times that only some versions of touch can read.
if find --version 2>/dev/null | grep -q GNU && command -v timeout >/dev/null 2>&1 && touch -d '1 minute ago' "$own/does" 2>/dev/null; then
  printf '*.local\n' >>.git/info/exclude
  # The index is up to date with files older than it, so git itself has no reason to write it again.
  find . -path ./.git -prune -o -type f -exec touch -d '1 minute ago' {} +
  git update-index -q --refresh
  index() { sha256sum .git/index && stat -c '%z %i' .git/index; }
  index >"$work/index.before"
  find .git/objects | sort >"$work/objects.before"
  stops "a first stop" 2
  stops "the same state" 0
  index | cmp -s - "$work/index.before" && find .git/objects | sort | cmp -s - "$work/objects.before" && code=0 || code=1
  out=
  err="git store compared"
  check "both stops: the index and the object store of git are unchanged" 0 stderr "compared"
  # cargo decides from the time of a file whether it builds again.
  covered "a file with a new time and the same content" 'touch src/a.rs'
  covered "a file with an old time and the same content" 'touch -d "2 hours ago" src/a.rs'
  git -c user.name=t -c user.email=t@t.invalid commit -q -a -m change
  stops "the same files, committed" 0
  CLAUDE_TEST=1 TERM_NEW=1 COLUMNS=1 SHLVL=7 SSH_AUTH_SOCK=1 stops "other variables of the session" 0
  bump
  echo 'env >>"$own/env"' >"$own/does"
  CLAUDE_TEST=1 AI_AGENT=1 INVOCATION_ID=1 OLDPWD=/ SHLVL=7 TERM=1 TERM_NEW=1 COLUMNS=1 LINES=1 SSH_CLIENT=1 SSH_AUTH_SOCK=1 DBUS_SESSION_BUS_ADDRESS=1 GIT_EDITOR=1 BUN_ENABLE_CRASH_REPORTING=1 BAGANG_CARGO_LOCK_WAIT=30 BAGANG_STOP_BUILD_LIMIT=90 stops "a run with variables of the session" 2
  : >"$own/does"
  seen=$(grep -E '^(CLAUDE|AI_AGENT|INVOCATION_ID|OLDPWD|SHLVL=[5-9]|TERM|COLUMNS|LINES|SSH_|DBUS_|GIT_|BUN_|BAGANG_)' "$own/env")
  grep -q '^HOME=' "$own/env" && [ -z "$seen" ] && code=0 || code=1
  out=
  err="variables that reach the checks: $seen"
  check "a run with variables of the session: they do not reach the checks" 0 stderr "variables that"
  out=$(stop false | env CLAUDE-X=1 TMPDIR="$hooktmp" bash "$here/stop-checks.sh" 2>&1)
  code=$?
  check "a variable of the session with a name that the shell cannot remove: nothing is skipped" 0 stdout "the variable CLAUDE-X"
  run stop-checks.sh "$(stop true)"
  check "the same state, stop_hook_active true: the stop is allowed" 0 stdout "Stop checks skipped"

  echo "-- files"
  covered "a changed tracked file" 'printf "// more\n" >>src/a.rs'
  covered "a new file" 'mkdir docs && : >docs/new.md'
  covered "a file with another name" 'mv docs/new.md docs/other.md'
  covered "a file that may be run" 'chmod +x docs/other.md'
  covered "a deleted file" 'rm docs/other.md'
  covered "a changed file that git is told to take as unchanged" 'git update-index --assume-unchanged src/b.rs && printf "// hidden\n" >>src/b.rs'
  covered "a new file that git ignores" 'echo 1 >docs/x.local'
  covered "a changed file that git ignores" 'echo 2 >docs/x.local'
  covered "a repository inside the worktree" 'git init -q docs/inner && echo 1 >docs/inner/x'
  covered "a changed file in it" 'echo 2 >docs/inner/x'
  covered "a new file in a folder named target below the top one" 'mkdir docs/target && echo 1 >docs/target/x'
  covered "a changed file in it" 'echo 2 >docs/target/x'

  echo "-- environment"
  for v in LANG LC_NEW SHELL; do
    covered "$v is set" "export $v=1"
    covered "$v has another value" "export $v=2"
    covered "$v is gone" "unset $v"
  done
  for v in RUSTC RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER RUSTFLAGS CARGO_TARGET_X_LINKER CARGO_TARGET_DIR CLIPPY_CONF_DIR LD_PRELOAD CC AR CFLAGS CC_x86_64_unknown_linux_gnu HOST_CC CMAKE TAR_OPTIONS PROPTEST_CASES NAME_NOBODY_KNOWS; do
    refused "$v is set" "export $v=" "unset $v" "the variable $v"
  done
  refused "a function is exported" 'cc() { :; } && export -f cc' 'unset -f cc' "the variable BASH_FUNC_cc"

  echo "-- toolchain"
  for p in cargo rustc rustdoc cargo-clippy clippy-driver; do
    covered "another $p" 'printf "# other\n" >>"$own/sysroot/bin/$p"'
    refused "a toolchain without its own $p" 'mv "$own/sysroot/bin/$p" "$own/far/"' 'mv "$own/far/$p" "$own/sysroot/bin/"' "the toolchain has no $p of its own"
    refused "a foreign $p, last on the PATH" 'cp "$own/sysroot/bin/$p" "$own/far/" && PATH="$PATH:$own/far"' 'rm "$own/far/$p" && PATH=${PATH%:*}' "the hook does not cover the program $own/far/$p, which is not the rustup of $bin"
  done
  # The program that runs finds others beside the end of its links.
  refused "a cargo-clippy of the toolchain that is a link to another folder" 'mv "$own/sysroot/bin/cargo-clippy" "$own/far/" && ln -s "$own/far/cargo-clippy" "$own/sysroot/bin/"' 'mv "$own/far/cargo-clippy" "$own/sysroot/bin/"' "the toolchain has no cargo-clippy of its own"
  refused "the folder of the toolchain on the PATH" 'PATH="$own/sysroot/bin:$PATH"' 'PATH=${PATH#*:}' "$own/sysroot/bin/cargo, which is not the rustup of $bin"
  covered "another cc" 'printf "# other\n" >>"$bin/cc"'
  covered "another rustup" 'printf "# other\n" >>"$bin/rustup"'
  covered "the cargo-clippy of rustup is gone" 'rm "$bin/cargo-clippy"'
  covered "the cargo-clippy of rustup is back" 'ln -s rustup "$bin/cargo-clippy"'
  # A folder name is one argument of find, whatever it holds.
  odd_name="$own/odd"$'\n-delete\n-o\n-name\n'
  mkdir "$odd_name"
  covered "rustup in a folder with line breaks in its name" 'ln -s "$bin/rustdoc" "$odd_name/" && PATH="$PATH:$odd_name"'
  covered "that folder is off the PATH" 'PATH=${PATH%:*}'
  refused "a foreign rustc in it" 'cp "$own/sysroot/bin/rustc" "$odd_name/" && PATH="$PATH:$odd_name"' 'rm "$odd_name/rustc" && PATH=${PATH%:*}' "/rustc, which is not the rustup of $bin"
  refused "a CARGO_HOME with a colon" 'export CARGO_HOME="$own/a:b" && PATH="$own/a:b/bin:$PATH"' 'unset CARGO_HOME && PATH=${PATH#*:*:}' "without its full path: b/bin"
  refused "no rustup in the program folder of cargo" 'export CARGO_HOME="$own/other" && PATH="$PATH:$own/other/bin"' 'unset CARGO_HOME && PATH=${PATH%:*}' "$bin/cargo, which is not the rustup of $own/other/bin"
  # rustup would put this folder on the PATH, and with it a cc that the hook does not see.
  mkdir "$own/links" && ln -s "$bin"/* "$own/links/"
  refused "the program folder of cargo is not on the PATH" 'PATH="$own/links:${PATH#*:}"' 'PATH="$bin:${PATH#*:}"' "the program folder of cargo, $bin, is not on the PATH"
  # Bash replaces the ~ when it looks for a program, and cargo does not.
  for f in ../own/far "" "~/far"; do
    refused "the folder '$f' on the PATH" 'PATH="$PATH:$f"' 'PATH=${PATH%:*}' "without its full path: $f"
  done
  covered "another program in the toolchain" 'echo 2 >"$own/sysroot/bin/rustfmt"'
  covered "another library in the toolchain" 'echo 2 >"$own/sysroot/lib/librustc.so"'
  mkdir -p "$own/sysroot/lib/rustlib/x/lib"
  covered "a library deeper in the toolchain" 'echo 1 >"$own/sysroot/lib/rustlib/x/lib/libstd.rlib"'
  covered "that library changed" 'echo 2 >"$own/sysroot/lib/rustlib/x/lib/libstd.rlib"'
  covered "another version of the hook" 'printf "# other\n" >>"$here/stop-checks.sh"'
  covered "the hook behind a symbolic link" 'mv "$here/stop-checks.sh" "$own/linked" && ln -s "$own/linked" "$here/stop-checks.sh"'
  covered "another version of the hook behind the link" 'printf "# other\n" >>"$own/linked"'
  covered "the hook without the link" 'mv "$own/linked" "$here/stop-checks.sh"'

  echo "-- outside the worktree"
  # clippy and rustup take these files from a parent folder only when the repository has none.
  for f in clippy.toml .clippy.toml rust-toolchain.toml rust-toolchain; do
    echo 1 >"$work/$f"
    stops "$f in a parent folder, which nothing reads" 0
    rm "$work/$f"
  done
  own_files="without its own clippy and toolchain files"
  refused "no clippy file" 'mv clippy.toml "$work/kept.toml"' 'mv "$work/kept.toml" clippy.toml' "$own_files"
  refused "no toolchain file" 'mv rust-toolchain.toml "$work/kept.toml"' 'mv "$work/kept.toml" rust-toolchain.toml' "$own_files"
  covered "both files with their other names" 'mv clippy.toml .clippy.toml && mv rust-toolchain.toml rust-toolchain'
  covered "both files with their usual names" 'mv .clippy.toml clippy.toml && mv rust-toolchain rust-toolchain.toml'
  for f in config config.toml; do
    refused "cargo $f in the worktree" 'mkdir .cargo && : >.cargo/$f' 'rm -r .cargo' "cargo configuration"
    refused "cargo $f in a parent folder" 'mkdir "$work/.cargo" && : >"$work/.cargo/$f"' 'rm -r "$work/.cargo"' "cargo configuration"
    refused "cargo $f in the home folder" ': >"$HOME/.cargo/$f"' 'rm "$HOME/.cargo/$f"' "cargo configuration"
  done
  covered "CARGO_HOME is set" 'mkdir -p "$own/cargo/bin" && ln "$bin/rustup" "$own/cargo/bin/" && export CARGO_HOME="$own/cargo" && PATH="$own/cargo/bin:$PATH"'
  covered "a cargo-clippy in the program folder of CARGO_HOME" 'ln -s rustup "$CARGO_HOME/bin/cargo-clippy"'
  refused "cargo config.toml in CARGO_HOME" ': >"$CARGO_HOME/config.toml"' 'rm "$CARGO_HOME/config.toml"' "cargo configuration"
  covered "CARGO_HOME is gone" 'unset CARGO_HOME && PATH=${PATH#*:}'
  refused "neither HOME nor CARGO_HOME is set" 'unset HOME' 'export HOME="$own/home"' "neither CARGO_HOME nor HOME"
  cp Cargo.lock "$work/Cargo.lock.kept"
  cp Cargo.toml "$work/Cargo.toml.kept"
  packages="cannot list the packages"
  kept='cp "$work/Cargo.lock.kept" Cargo.lock; cp "$work/Cargo.toml.kept" Cargo.toml'
  mkdir -p "$work/dep/src"
  : >"$work/dep/src/lib.rs"
  printf '[package]\nname = "dep"\nversion = "0.0.0"\n' >"$work/dep/Cargo.toml"
  with_dep() { printf '\n[dependencies]\ndep = { path = "%s" }\n' "${1:-../dep}" >>Cargo.toml && "$real_sysroot/bin/cargo" generate-lockfile --quiet --offline; }
  refused "a path dependency" with_dep "$kept" "$packages"
  refused "a path dependency, its header in Cargo.lock indented" 'with_dep && sed "s/^\[\[/  [[/" Cargo.lock >"$work/lock" && cp "$work/lock" Cargo.lock' "$kept" "$packages"
  refused "a source file of a target outside the folder" 'printf "\n[[test]]\nname = \"far\"\npath = \"../dep/src/lib.rs\"\n" >>Cargo.toml' "$kept" "$packages"
  mkdir -p target
  for d in target .git; do
    cp -R "$work/dep" "$d/dep"
    refused "a path dependency in $d" "with_dep $d/dep" "$kept" "$packages"
    refused "a source file of a target in $d" 'printf "\n[[test]]\nname = \"far\"\npath = \"%s/dep/src/lib.rs\"\n" "$d" >>Cargo.toml' "$kept" "$packages"
    rm -r "$d/dep"
  done
  git init -q "$work/dep"
  git -C "$work/dep" add -A
  git -C "$work/dep" -c user.name=t -c user.email=t@t.invalid commit -q -m dep
  refused "a dependency from a git repository" 'printf "\n[dependencies]\ndep = { git = \"file://%s\" }\n" "$work/dep" >>Cargo.toml; RUSTC="$real_sysroot/bin/rustc" "$real_sysroot/bin/cargo" fetch --quiet' "$kept" "$packages"
  refused "no Cargo.lock" 'rm Cargo.lock' "$kept" "$packages"
  refused "a Cargo.lock that does not fit Cargo.toml" 'printf "\n[dependencies]\ndep = { path = \"../dep\" }\n" >>Cargo.toml' "$kept" "$packages"
  # The parent has a Cargo.lock that fits, so only the place of the workspace is left to refuse.
  refused "a workspace in a parent folder" 'printf "[workspace]\nmembers = [\"%s\"]\n" "${PWD##*/}" >"$work/Cargo.toml" && cp Cargo.lock "$work/Cargo.lock"' 'rm "$work/Cargo.toml" "$work/Cargo.lock"' "$packages"
  refused "a workspace in a parent folder, its name with an escape" 'printf "[\"work\\\\u0073pace\"]\nmembers = [\"%s\"]\n" "${PWD##*/}" >"$work/Cargo.toml" && cp Cargo.lock "$work/Cargo.lock"' 'rm "$work/Cargo.toml" "$work/Cargo.lock"' "$packages"
  covered "a workspace of this folder alone" 'printf "\n[workspace]\n" >>Cargo.toml'
  covered "that workspace is gone" "$kept"
  refused "a symbolic link" 'ln -s /etc/hostname docs/link' 'rm docs/link' "docs/link"
  refused "a worktree inside this one" 'mkdir -p .claude/worktrees/x' 'rm -r .claude' ".claude/worktrees/x"

  echo "-- the key cannot be computed"
  if [ "$(id -u)" -ne 0 ]; then
    refused "a folder that cannot be read" 'chmod u-rx docs/inner' 'chmod u+rx docs/inner' "cannot read"
  fi
  for p in find sha256sum sort env rustc; do
    mkdir -p "$own/broken-$p"
    # It gives its whole output and then fails.
    printf '#!/usr/bin/env bash\n"%s" "$@"\nexit 1\n' "$(command -v "$p")" >"$own/broken-$p/$p"
    chmod +x "$own/broken-$p/$p"
    refused "$p fails" 'PATH="$own/broken-$p:$PATH"' 'PATH=${PATH#*:}' "the hook cannot"
  done
  mkdir "$own/slow"
  printf '#!/bin/sh\nsleep 20\n' >"$own/slow/find"
  chmod +x "$own/slow/find"
  cp "$here/stop-checks.sh" "$own/hook.kept"
  sed 's/^key_limit=.*/key_limit=1/' "$own/hook.kept" >"$here/stop-checks.sh"
  covered "a hook with a short limit for the key" :
  refused "the key takes too long" 'PATH="$own/slow:$PATH"' 'PATH=${PATH#*:}' "longer than 1 seconds"
  cp "$own/hook.kept" "$here/stop-checks.sh"
  covered "the usual limit" :
  path_without timeout
  before=$PATH
  refused "no timeout command" 'PATH=$path' 'PATH=$before' "no timeout command"
  refused "no jq that works" 'mkdir -p "$own/nojq"; printf "#!/bin/sh\n[ \"\$1\" != -e ] || exit 1\nexec \"%s\" \"\$@\"\n" "$(command -v jq)" >"$own/nojq/jq"; chmod +x "$own/nojq/jq"; PATH="$own/nojq:$PATH"' 'PATH=$before' "$packages"
  record=$(git rev-parse --absolute-git-dir)/bagang-stop-pass
  cp "$record" "$work/record.kept"
  refused "an empty record and no key" ': >"$record"; ln -s /etc/hostname docs/link' 'rm docs/link; cp "$work/record.kept" "$record"' "docs/link"

  echo "-- which run counts"
  not_recorded "clippy failed" '[ "$1" != clippy ]'
  not_recorded "the tests failed" '[ "$1" != test ]'
  not_recorded "the build limit ran out" '[ "$1" != test ] || kill -KILL $$'
  not_recorded "a file changed during the run" '[ "$1" != clippy ] || echo 1 >docs/during'
  not_recorded "a file changed and changed back during the run" 'case $1 in clippy) cp src/a.rs "$own/a.rs"; echo broken >>src/a.rs ;; test) cp "$own/a.rs" src/a.rs ;; esac'
  not_recorded "a file was touched during the run" '[ "$1" != clippy ] || touch src/b.rs'
  not_recorded "a file came and went during the run" 'case $1 in clippy) : >docs/short ;; test) rm docs/short ;; esac'
  not_recorded "the toolchain changed during the run" '[ "$1" != clippy ] || echo 3 >"$own/sysroot/lib/librustc.so"'
  not_recorded "the toolchain changed and changed back during the run" 'case $1 in clippy) echo 4 >"$own/sysroot/lib/librustc.so" ;; test) echo 3 >"$own/sysroot/lib/librustc.so" ;; esac'
  bump
  echo '[ "$1" != test ] || ln -s /etc/hostname docs/link' >"$own/does"
  stops "something that the key does not cover came during the run, and the hook says so" 2 "docs/link"
  rm docs/link
  bump
  rm -rf target
  echo 'mkdir -p target && : >target/out' >"$own/does"
  stops "a build that makes the target folder" 2
  : >"$own/does"
  stops "the same state after that build" 0

  echo "-- commands and worktrees"
  printf '// more\n' >>src/b.rs
  git update-index --no-assume-unchanged src/b.rs
  covered "the tests of two modules" :
  git -c user.name=t -c user.email=t@t.invalid commit -q -m b src/b.rs
  git -c user.name=t -c user.email=t@t.invalid commit -q -a -m a
  covered "the same files, and fewer tests to run, because origin/main moved" 'git update-ref refs/remotes/origin/main HEAD~1'
  cp -R "$crate" "$own/copy"
  : >"$own/runs"
  run stop-checks.sh "$(stop false "$own/copy")"
  [ $(($(wc -l <"$own/runs"))) -eq 2 ] && code=0 || code=1
  check "the same files and record in another folder: the checks run" 0 stdout "$passed"

  if command -v flock >/dev/null 2>&1; then
    echo "-- two stops, one lock"
    bump
    hold 5
    BAGANG_CARGO_LOCK_WAIT=1 run stop-checks.sh "$(stop false)"
    check "the wait for the lock ran out: the stop is blocked" 0 stdout "another build held"
    wait "$holder"
    stops "the state of that stop" 2
    bump
    echo 'sleep 1' >"$own/does"
    : >"$own/runs"
    for i in 1 2; do
      stop false | TMPDIR="$hooktmp" bash "$here/stop-checks.sh" >"$work/two$i" 2>&1 &
    done
    wait
    [ $(($(wc -l <"$own/runs"))) -eq 2 ] && code=0 || code=1
    out=$(cat "$work/two1" "$work/two2")
    err=
    check "two stops at once on the same state: the second skips what the first proved" 0 stdout "Stop checks skipped"
    : >"$own/does"
    hold 5
    BAGANG_CARGO_LOCK_WAIT=1 stops "the lock is held, and the state passed" 0
    wait "$holder"
    bump
    cp src/a.rs "$work/a.kept"
    hold 5
    { sleep 2; printf '// late\n' >>src/a.rs; } &
    stops "a file changes during the wait for the lock" 2
    wait
    stops "the state after that wait" 0
    cp "$work/a.kept" src/a.rs
    stops "the state before that wait" 2
  fi
elif find --version 2>/dev/null | grep -q GNU; then
  echo "skip  the cases of a pass on record: they need the commands timeout and touch of a Linux system"
else
  stops "no GNU find here" 2 "Stop checks cannot be skipped"
  stops "no GNU find here, repeated" 2 "Stop checks cannot be skipped"
fi
eval "$old_exports"
known_variables=
here=$hooks_dir
check_tmp_empty "the stops with a record leave no temporary file behind"

echo
if [ "$failures" -eq 0 ]; then
  echo "All hook cases passed."
else
  echo "$failures hook case(s) failed."
  exit 1
fi
