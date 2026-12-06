#!/usr/bin/env bash
# Tries the commit hook and the stop hook against a small throwaway crate, by feeding each hook the JSON input Claude Code sends it. Run: bash .claude/hooks/test-hooks.sh

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
crate="$work/crate"
failures=0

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

# Runs a hook with the given JSON on stdin and keeps its exit code, stdout, and stderr.
run() {
  printf '%s' "$2" | bash "$here/$1" >"$work/out" 2>"$work/err"
  code=$?
  out=$(cat "$work/out")
  err=$(cat "$work/err")
}

pre() {
  jq -cn --arg c "$1" --arg d "$crate" '{session_id: "test", cwd: $d, permission_mode: "default", hook_event_name: "PreToolUse", tool_name: "Bash", tool_input: {command: $c}, tool_use_id: "toolu_test"}'
}

stop() {
  jq -cn --argjson a "$1" --arg d "$crate" '{session_id: "test", cwd: $d, permission_mode: "default", hook_event_name: "Stop", stop_hook_active: $a, last_assistant_message: "done"}'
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
run commit-checks.sh "$(pre 'git commit -s -m "Add a"')"
check "clean crate: git commit passes" 0 stderr ""

printf 'pub fn  one()->u8{1}\n' >>src/a.rs
run commit-checks.sh "$(pre 'ls -la')"
check "unformatted crate: ls is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git status && git log --oneline -3')"
check "unformatted crate: git status and log are not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'echo commit')"
check "unformatted crate: echo commit is not a commit" 0 stderr ""
run commit-checks.sh "$(pre 'git commit -s -m "Add a"')"
check "unformatted crate: git commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'git -C . commit -m x')"
check "unformatted crate: git -C . commit is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre "sh -c 'git commit -m x'")"
check "unformatted crate: sh -c 'git commit' is blocked" 2 stderr "cargo fmt --check"
run commit-checks.sh "$(pre 'cargo fmt && git commit -m x')"
check "unformatted crate: cargo fmt && git commit is blocked" 2 stderr "Run \`cargo fmt\` as its own command"

make_crate b-passes
printf 'pub fn two() -> u8 {\n    missing()\n}\n' >>src/a.rs
run commit-checks.sh "$(pre 'git commit -m x')"
check "crate that does not compile: git commit is blocked" 2 stderr "cargo check --all-targets --locked"

run commit-checks.sh 'not json'
check "input that is not JSON: the hook fails, so onFailure blocks" 1 stderr "parse error"

echo
echo "Stop hook (stop-checks.sh)"
make_crate b-fails
run stop-checks.sh "$(stop false)"
check "no change against origin/main: nothing runs" 0 stdout ""
printf 'notes\n' >README.md
run stop-checks.sh "$(stop false)"
check "change with no Rust code: nothing runs" 0 stdout ""
printf '// changed\n' >>src/a.rs
run stop-checks.sh "$(stop false)"
check "change to module a: only a's tests run, b's failing test is not run" 0 stdout ""
printf '// changed\n' >>src/b.rs
run stop-checks.sh "$(stop false)"
check "change to modules a and b: b's failing test blocks the stop" 0 stdout '"decision": "block"'
check "change to modules a and b: the tests are scoped to both" 0 stdout "cargo test --locked -- a:: b::"
run stop-checks.sh "$(stop true)"
check "same failure with stop_hook_active true: stop is allowed" 0 stdout '"systemMessage"'
case "$out" in *'"decision"'*) echo "FAIL  stop_hook_active true still blocks" && failures=$((failures + 1)) ;; esac
printf '// changed\n' >>src/lib.rs
run stop-checks.sh "$(stop false)"
check "change to lib.rs: every test runs" 0 stdout "\`cargo test --locked\` failed"

make_crate b-passes
printf 'pub fn two() -> u8 {\n    let unused = 3;\n    2\n}\n' >>src/a.rs
run stop-checks.sh "$(stop false)"
check "clippy warning in module a: the stop is blocked" 0 stdout "cargo clippy --all-targets --locked -- -D warnings"

echo
if [ "$failures" -eq 0 ]; then
  echo "All hook cases passed."
else
  echo "$failures hook case(s) failed."
  exit 1
fi
