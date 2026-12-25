#!/usr/bin/env bash
# Tests .github/scripts/nightly-run.sh and nightly-issue.sh against a stand-in `cargo` and a stand-in `gh`. Run: bash .github/scripts/test-nightly-run.sh

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

mkdir -p "$work/bin"
cat > "$work/bin/cargo" <<'SHIM'
#!/usr/bin/env bash
if [ "$*" = "test --locked -- --list" ]; then
  [ -n "$LIST" ] || { cat "$FIXTURE" >&2; exit "$FIXTURE_RC"; }
  cat "$LIST" ${LIST2:+"$LIST2"}
  exit 0
fi
echo "PROPTEST_CASES=$PROPTEST_CASES args=$*" > "$CALLED"
fail_fast=yes
# The names after --exact, one on each line, as the script passed them.
while [ "$1" != "--exact" ]; do
  if [ "$1" = "--no-fail-fast" ]; then fail_fast=no; fi
  shift
done
shift
printf '%s\n' "$@" > "$CALLED.names"
# Like cargo test, each test program runs the names it holds, and without --no-fail-fast a failed program is the last one; $SKIP is a test it leaves out.
for program in "$LIST" "$LIST2"; do
  [ -n "$program" ] || continue
  echo "running $(sed -n 's/: test$//p' "$program" | grep -vxF -- "${SKIP:-no test has this name}" | grep -cxFf "$CALLED.names") tests"
  if [ "$FIXTURE_RC" -ne 0 ] && [ "$fail_fast" = yes ]; then break; fi
done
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

# run_case <name> <log file> <exit code> [seeds]: runs the script in a fresh folder with the stand-in cargo and sets rc and dir. PART, PARTS, LIST, LIST2 and SKIP set the part and what the stand-in cargo holds. With a fourth argument the folder holds a proptest-regressions file with that seed line, as after a property failure; without it the folder is missing, as after a plain test failure.
run_case() {
  dir=$(mktemp -d "$work/case.XXXXXX")
  if [ -n "$4" ]; then
    mkdir -p "$dir/proptest-regressions"
    echo "$4" > "$dir/proptest-regressions/x.txt"
  fi
  CALLED="$dir/called" FIXTURE="$2" FIXTURE_RC="$3" PART="$PART" PARTS="$PARTS" LIST="$LIST" LIST2="$LIST2" SKIP="$SKIP" PATH="$work/bin:$PATH" bash -c "cd '$dir' && bash -eo pipefail '$here/nightly-run.sh'" >/dev/null 2>&1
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

printf 'a::one: test\na::two: test\na::three: test\n\n3 tests, 0 benchmarks\n' > "$work/three.list"
PART=0 PARTS=1 LIST="$work/three.list" LIST2='' SKIP=''

# A passing run exits 0, runs the suite at 10,000 cases, and writes no report body.
printf 'test result: ok. 3 passed\n' > "$work/pass.log"
run_case pass "$work/pass.log" 0
expect "a passing run exits 0" "$rc" 0
expect "the suite runs at 10,000 cases" "$(cat "$dir/called")" "PROPTEST_CASES=10000 args=test --locked --no-fail-fast -- --color never --exact a::one a::three a::two"
expect "a passing run writes no body" "$([ -f "$dir/report/body.md" ] && echo body || echo none)" none

# Every listed test runs in exactly one part, whatever the number of parts and of tests: the names the parts pass to cargo, put together, are the list. A documentation test, whose name holds spaces, and a name that two test programs share are in the list too.
{
  for n in $(seq 1 40); do echo "storage::tests::case_$n: test"; done
  echo "src/money.rs - money::parse (line 12): test"
  echo "main_starts: test"
  printf '\n42 tests, 0 benchmarks\n'
} > "$work/lib.list"
printf 'bank::connects: test\nmain_starts: test\n\n2 tests, 0 benchmarks\n' > "$work/engine.list"
sed -n 's/: test$//p' "$work/lib.list" "$work/engine.list" | sort -u > "$work/every.txt"
# in_exactly_one <parts>: runs that many parts and prints each test that no part ran and each that two parts ran.
in_exactly_one() {
  PARTS=$1
  : > "$work/ran.txt"
  for PART in $(seq 0 $((PARTS - 1))); do
    run_case split "$work/pass.log" 0
    [ "$rc" -eq 0 ] || echo "part $PART exits $rc"
    sort -u "$dir/called.names" >> "$work/ran.txt"
  done
  sort "$work/ran.txt" | diff "$work/every.txt" - | grep '^[<>]'
}
LIST="$work/lib.list" LIST2="$work/engine.list"
for parts in 1 3 8; do
  expect "every test runs in exactly one of $parts parts" "$(in_exactly_one "$parts")" ''
done
echo 'storage::tests::a_new_one: test' >> "$work/lib.list"
echo 'storage::tests::a_new_one' >> "$work/every.txt"
sort -o "$work/every.txt" "$work/every.txt"
expect "a new test runs in exactly one part" "$(in_exactly_one 8)" ''

# Neighbours in the list go to different parts.
PARTS=8 PART=0 LIST2=''
printf 'm::a: test\nm::b: test\nm::c: test\nm::d: test\nm::e: test\nm::f: test\nm::g: test\nm::h: test\n' > "$work/eight.list"
LIST="$work/eight.list"
run_case neighbours "$work/pass.log" 0
expect "eight neighbours go to eight parts" "$(wc -l < "$dir/called.names" | tr -d ' ')" 1

# A part that holds no test fails, and does not run the whole suite.
PARTS=9 PART=0
run_case empty "$work/pass.log" 0
expect "a part with no test fails" "$rc" 1
expect "a part with no test runs nothing" "$([ -f "$dir/called" ] && echo ran || echo nothing)" nothing

# A passing part that ran fewer tests than it holds fails.
PART=0 PARTS=1 LIST="$work/three.list" SKIP=a::two
run_case skipped "$work/pass.log" 0
expect "a part that left a test out fails" "$rc" 1
SKIP=''

# A failure in one test program does not stop the later ones of the part.
LIST="$work/lib.list" LIST2="$work/engine.list"
run_case later "$work/pass.log" 101
expect "a failure keeps the exit code" "$rc" 101
expect "both test programs ran" "$(grep -cE '^running [0-9]+ tests$' "$dir/report/test.log")" 2
LIST="$work/three.list" LIST2=''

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
LIST=''
run_case build "$work/build.log" 101
expect "a build failure keeps the exit code" "$rc" 101
expect "a build failure gives a complete body" "$(body_closed)" closed
expect "a build failure is not marked" "$(has_marker)" unmarked

# run_issue <name> <marker: yes|no> <issues json> <events json>: runs nightly-issue.sh in a fresh folder with the stand-in gh and sets rc, dir; the gh calls are in $dir/gh.log.
run_issue() {
  dir=$(mktemp -d "$work/issue.XXXXXX")
  mkdir -p "$dir/report/report-0" "$dir/report/report-5"
  echo "body of part 0" > "$dir/report/report-0/body.md"
  echo "body of part 5" > "$dir/report/report-5/body.md"
  [ "$2" = yes ] && touch "$dir/report/report-5/money-loss"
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
expect "a new issue holds the report of every part" "$(calls '^body of part [05]$')" 2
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

# A run that wrote no report, as after a time-out, still opens an issue. A very long report is cut to what GitHub takes.
dir=$(mktemp -d "$work/issue.XXXXXX")
issue_in_dir() {
  (cd "$dir" && GHLOG="$dir/gh.log" ISSUES="$work/none.json" GH_TOKEN=x OWNER=quiet-node REPO=o/r RUN_URL=u COMMIT=c PATH="$work/bin:$PATH" bash -eo pipefail "$here/nightly-issue.sh" >/dev/null 2>&1)
  rc=$?
}
echo "$none" > "$work/none.json"
issue_in_dir
expect "a run without a report exits 0" "$rc" 0
expect "a run without a report opens an issue" "$(calls 'issue create')" 1
dir=$(mktemp -d "$work/issue.XXXXXX")
mkdir -p "$dir/report/report-1"
for _ in $(seq 1 3000); do echo "a line of a very long report of a part"; done > "$dir/report/report-1/body.md"
issue_in_dir
expect "a very long report opens an issue" "$(calls 'issue create')" 1
expect "a very long report is cut" "$([ "$(wc -c < "$dir/issue.md")" -lt 65536 ] && echo cut || echo long)" cut

if [ "$failures" -ne 0 ]; then
  echo "$failures nightly-run test(s) failed." >&2
  exit 1
fi
echo "The nightly-run tests passed."
