#!/usr/bin/env bash
# Tests .github/scripts/nightly-run.sh against a stand-in `cargo` that prints a canned test log. Run: bash .github/scripts/test-nightly-run.sh

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

mkdir -p "$work/bin"
cat > "$work/bin/cargo" <<'SHIM'
#!/usr/bin/env bash
echo "PROPTEST_CASES=$PROPTEST_CASES args=$*" > "$CALLED"
cat "$FIXTURE"
exit "$FIXTURE_RC"
SHIM
chmod +x "$work/bin/cargo"

# A stand-in `gh`: it logs each call to $GHLOG and answers the three reads the issue script makes from fixture files. `issue list` runs the script's own --jq filter over $ISSUES, so the filter is the real one.
cat > "$work/bin/gh" <<'SHIM'
#!/usr/bin/env bash
echo "$*" >> "$GHLOG"
for arg in "$@"; do
  if [ "$prev" = "--body-file" ]; then cat "$arg" >> "$GHLOG"; fi
  prev=$arg
done
case "$1 $2" in
  "issue list")
    while [ $# -gt 0 ]; do
      if [ "$1" = "--jq" ]; then jq -r "$2" "$ISSUES"; fi
      shift
    done
    ;;
  "api --paginate") cat "$EVENTS" ;;
esac
SHIM
chmod +x "$work/bin/gh"

# A cargo test log in which the test named by $1 fails with the panic text $2, then the summary list of failed tests.
failing_log() {
  printf 'running 1 test\ntest %s ... FAILED\n\nfailures:\n\n---- %s stdout ----\n\nthread %s panicked at src/x.rs:1:1:\n%s\n\nfailures:\n    %s\n\ntest result: FAILED. 0 passed; 1 failed\n' "$1" "$1" "'$1'" "$2" "$1"
}

# run_case <name> <log file> <exit code> [seeds]: runs the script in a fresh folder with the stand-in cargo and sets rc and dir. With a fourth argument the folder holds a proptest-regressions file with that seed line, as after a property failure; without it the folder is missing, as after a plain test failure.
run_case() {
  dir=$(mktemp -d "$work/case.XXXXXX")
  if [ -n "$4" ]; then
    mkdir -p "$dir/proptest-regressions"
    echo "$4" > "$dir/proptest-regressions/x.txt"
  fi
  CALLED="$dir/called" FIXTURE="$2" FIXTURE_RC="$3" PATH="$work/bin:$PATH" bash -c "cd '$dir' && bash -eo pipefail '$here/nightly-run.sh'" >/dev/null 2>&1
  rc=$?
}

expect() {
  if [ "$2" != "$3" ]; then
    echo "FAIL $1: expected '$3', got '$2'"
    failures=$((failures + 1))
  fi
}

body_has() { grep -qF -- "$1" "$dir/report/body.md" 2>/dev/null && echo yes || echo no; }
body_closed() { [ "$(tail -n 1 "$dir/report/body.md" 2>/dev/null)" = '```' ] && echo closed || echo cut; }

# A passing run exits 0, runs the suite at 10,000 cases, and writes no report body.
printf 'test result: ok. 3 passed\n' > "$work/pass.log"
run_case pass "$work/pass.log" 0
expect "a passing run exits 0" "$rc" 0
expect "the suite runs at 10,000 cases" "$(cat "$dir/called")" "PROPTEST_CASES=10000 args=test --locked -- --color never"
expect "a passing run writes no body" "$([ -f "$dir/report/body.md" ] && echo body || echo none)" none

# A property failure gives a complete body with the failing test, its input, and the seed, and keeps the test's exit code.
failing_log storage::overview::tests::the_total_is_right 'Test failed: wrong total; minimal failing input: v = [0, 0]' > "$work/prop.log"
run_case prop "$work/prop.log" 101 'cc 0a1b # shrinks to v = [0, 0]'
expect "a property failure keeps the exit code" "$rc" 101
expect "the body names the failing test" "$(body_has 'storage::overview::tests::the_total_is_right')" yes
expect "the body holds the failing input" "$(body_has 'minimal failing input: v = [0, 0]')" yes
expect "the body holds the seed" "$(body_has 'cc 0a1b # shrinks to v = [0, 0]')" yes
expect "the body is complete" "$(body_closed)" closed

# A plain test failure, with no proptest-regressions folder, still gives a complete body and the test's exit code.
failing_log storage::accounts::tests::a_plain_test 'assertion failed' > "$work/plain.log"
run_case plain "$work/plain.log" 101
expect "a plain failure keeps the exit code" "$rc" 101
expect "a plain failure gives a complete body" "$(body_closed)" closed

# A very large log still gives a complete body of bounded size and the test's exit code, whatever the log holds.
{
  failing_log storage::overview::tests::each_transaction_is_counted_once 'Test failed: counted 30 times'
  for _ in $(seq 1 3000); do
    printf "thread 'x' panicked at src/x.rs:1:1:\nTest failed: counted 30 times; minimal failing input: v = [0, 0]\n"
  done
} > "$work/large.log"
run_case large "$work/large.log" 101 'cc 0a1b # shrinks to v = [0, 0]'
expect "a large log keeps the exit code" "$rc" 101
expect "a large log gives a complete body" "$(body_closed)" closed
expect "a large log gives a bounded body" "$([ "$(wc -l < "$dir/report/body.md")" -lt 120 ] && echo bounded || echo long)" bounded
expect "a large log keeps the seed" "$(body_has 'cc 0a1b')" yes

has_marker() { [ -f "$dir/report/money-loss" ] && echo marked || echo unmarked; }

# The money-loss marker follows a failed property (proptest's "minimal failing input"), never a plain test failure or a run that wrote no test log.
run_case prop "$work/prop.log" 101 'cc 0a1b # shrinks to v = [0, 0]'
expect "a failing property is marked" "$(has_marker)" marked
run_case plain "$work/plain.log" 101
expect "a plain test failure is not marked" "$(has_marker)" unmarked
run_case large "$work/large.log" 101
expect "a failing property in a large log is marked" "$(has_marker)" marked
echo 'error: could not compile the package' > "$work/build.log"
run_case build "$work/build.log" 101
expect "a build failure is not marked" "$(has_marker)" unmarked

# run_issue <name> <marker: yes|no> <issues json> <events json>: runs nightly-issue.sh in a fresh folder with the stand-in gh and sets rc, dir; the gh calls are in $dir/gh.log.
run_issue() {
  dir=$(mktemp -d "$work/issue.XXXXXX")
  mkdir "$dir/report"
  echo body > "$dir/report/body.md"
  [ "$2" = yes ] && touch "$dir/report/money-loss"
  echo "$3" > "$dir/issues.json"
  echo "$4" > "$dir/events-fixture.json"
  (cd "$dir" && GHLOG="$dir/gh.log" ISSUES="$dir/issues.json" EVENTS="$dir/events-fixture.json" GH_TOKEN=x OWNER=quiet-node REPO=o/r RUN_URL=u COMMIT=c PATH="$work/bin:$PATH" bash -eo pipefail "$here/nightly-issue.sh" >/dev/null 2>&1)
  rc=$?
}
calls() { grep -c -- "$1" "$dir/gh.log" 2>/dev/null; }
none='[]'
ours='[{"number":7,"title":"Nightly property run failed","author":{"login":"app/github-actions"}}]'
theirs='[{"number":9,"title":"Nightly property run failed","author":{"login":"someone"}}]'
cleared='[[{"event":"unlabeled","actor":{"login":"quiet-node"},"label":{"name":"money-loss"}}]]'
clearedbyother='[[{"event":"unlabeled","actor":{"login":"someone"},"label":{"name":"money-loss"}}]]'
othertitle='[{"number":8,"title":"Dependabot alert","author":{"login":"app/github-actions"}}]'
nothing='[[]]'

run_issue new-prop yes "$none" "$nothing"
expect "a failed property opens a labeled issue" "$(calls 'issue create.*--label money-loss')" 1
expect "a new issue has the exact title" "$(calls 'issue create .*--title Nightly property run failed --body-file')" 1
expect "a new issue says no agent acts on it" "$(calls 'No agent acts on this issue until the owner adopts it')" 1
run_issue new-plain no "$none" "$nothing"
expect "a plain failure opens an unlabeled issue" "$(calls 'issue create')" 1
expect "a plain failure opens no labeled issue" "$(calls 'money-loss')" 0
run_issue foreign yes "$theirs" "$nothing"
expect "an issue by another author gets no comment" "$(calls 'issue comment')" 0
expect "an issue by another author gets no label" "$(calls 'issue edit')" 0
expect "the report opens its own issue" "$(calls 'issue create')" 1
run_issue later-prop yes "$ours" "$nothing"
expect "a failed property comments on the open issue" "$(calls 'issue comment 7')" 1
expect "a failed property labels an open issue that lacks the label" "$(calls 'issue edit 7 .*--add-label money-loss')" 1
expect "a comment says no agent acts on the issue" "$(calls 'No agent acts on this issue until the owner adopts it')" 1
run_issue later-plain no "$ours" "$nothing"
expect "a plain failure comments on the open issue" "$(calls 'issue comment 7')" 1
expect "a plain failure adds no label" "$(calls 'issue edit')" 0
run_issue cleared yes "$ours" "$cleared"
expect "a label the owner cleared is not put back" "$(calls 'issue edit')" 0
expect "a cleared issue still gets the comment" "$(calls 'issue comment 7')" 1
run_issue cleared-other yes "$ours" "$clearedbyother"
expect "a label someone but the owner removed is put back" "$(calls 'issue edit 7 .*--add-label money-loss')" 1
run_issue other-title yes "$othertitle" "$nothing"
expect "an open issue with another title gets no comment" "$(calls 'issue comment')" 0
expect "an open issue with another title gets no label" "$(calls 'issue edit')" 0
expect "the report opens its own issue beside another title" "$(calls 'issue create')" 1

if [ "$failures" -ne 0 ]; then
  echo "$failures nightly-run test(s) failed." >&2
  exit 1
fi
echo "The nightly-run tests passed."
