#!/usr/bin/env bash
# Tests .github/scripts/nightly-run.sh and nightly-issue.sh against a stand-in `cargo` and a stand-in `gh`. Run: bash .github/scripts/test-nightly-run.sh

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
workflow="$here/../workflows/nightly-properties.yml"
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
echo "$PROPTEST_RNG_SEED" > "$CALLED.seed"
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
# What the screen holds while the tests still run.
if [ -n "$HANG" ]; then sleep 0.5; cp "$CALLED.screen" "$CALLED.live"; sleep 60; fi
exit "$FIXTURE_RC"
SHIM
chmod +x "$work/bin/cargo"

# A stand-in `timeout`: it notes the limit it was given and runs the real one, with a limit of one second when $HANG makes the stand-in cargo hang.
cat > "$work/bin/timeout" <<SHIM
#!/usr/bin/env bash
echo "\$1" > "\$CALLED.limit"
shift
exec "$(command -v timeout)" "\${HANG:-60}" "\$@"
SHIM
chmod +x "$work/bin/timeout"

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

# run_case <name> <log file> <exit code> [seeds]: runs the script in a fresh folder with the stand-in cargo and sets rc and dir. PART, PARTS, SHARE, SHARES, LIST, LIST2 and SKIP set the part and what the stand-in cargo holds; HANG=1 makes it hang until the time limit. With a fourth argument the folder holds a proptest-regressions file with that seed line, as after a property failure; without it the folder is missing, as after a plain test failure.
run_case() {
  dir=$(mktemp -d "$work/case.XXXXXX")
  if [ -n "$4" ]; then
    mkdir -p "$dir/proptest-regressions"
    echo "$4" > "$dir/proptest-regressions/x.txt"
  fi
  CALLED="$dir/called" FIXTURE="$2" FIXTURE_RC="$3" INDEX="$((SHARE * PARTS + PART))" JOBS="$((PARTS * SHARES))" SHARES="$SHARES" LIST="$LIST" LIST2="$LIST2" SKIP="$SKIP" HANG="$HANG" PATH="$work/bin:$PATH" bash -c "cd '$dir' && bash '$here/nightly-run.sh'" > "$dir/called.screen" 2>&1
  rc=$?
  # No report calls a test that ended unfinished, anywhere in its body. A line of the log that ends a test may hold how it is run after the name.
  local ended
  ended="$(sed -nE 's/^test (.*) [.][.][.] .*/\1/p' "$2" | sed -E 's/ - (should panic|compile fail|compile)$//; s/$/ had not ended/')"
  if [ -n "$ended" ]; then
    expect "$1: the body calls no ended test unfinished" "$(grep -F -- "$ended" "$dir/report/body.md" 2>/dev/null)" ''
  fi
}

expect() {
  if [ "$2" != "$3" ]; then
    echo "FAIL $1: expected '$3', got '$2'"
    failures=$((failures + 1))
  fi
}

body_has() { grep -qF -- "$1" "$dir/report/body.md" 2>/dev/null && echo yes || echo no; }
# The lines of one section of the report: those after the line that begins with $1, up to the next non-empty line that is not indented, so a blank line does not end it. The log tail repeats much of the report, so a check for a text that the tail may repeat names the section it means, and a check that expects a text to be absent reads the whole body.
section() { awk -v head="$1" 'index($0, head) == 1 { on = 1; next } on && /^[^ ]/ { exit } on' "$dir/report/body.md" 2>/dev/null; }
section_has() { section "$1" | grep -qF -- "$2" && echo yes || echo no; }
unfinished_has() { section_has 'Tests of a test program' "$1"; }

# A complete report holds the heading of the saved seeds and ends with them, or with the heading when proptest saved none.
body_closed() {
  local last
  grep -q '^Seeds that proptest saved' "$dir/report/body.md" 2>/dev/null || { echo cut; return; }
  last="$(grep -v '^$' "$dir/report/body.md" | tail -n 1)"
  if [ -d "$dir/proptest-regressions" ]; then
    [[ $last == '    cc '* ]] && echo closed || echo cut
  else
    [[ $last == 'Seeds that proptest saved'* ]] && echo closed || echo cut
  fi
}
fences() { grep -cE '^ {0,3}(```|~~~)' "$1" | tr -d ' '; }

printf 'a::one: test\na::two: test\na::three: test\n\n3 tests, 0 benchmarks\n' > "$work/three.list"
PART=0 PARTS=1 SHARE=0 SHARES=1 LIST="$work/three.list" LIST2='' SKIP='' HANG=''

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

# The whole run of the workflow: its list of jobs and its number of shares, so a change to either that leaves out a test or a case fails here.
jobs="$(sed -n 's/^        job: \[\(.*\)\]$/\1/p' "$workflow" | tr -d ' ' | tr ',' '\n' | grep -c .)"
shares="$(sed -n 's/^          SHARES: //p' "$workflow")"
# Each job has a time limit, so the run keeps at least 8 parts as a margin under it.
expect "the workflow has at least 8 parts" "$([ "$((jobs / shares))" -ge 8 ] && echo yes || echo no)" yes
: > "$work/played.txt"
: > "$work/seeds.txt"
if [ "$jobs" -gt 0 ] && [ -n "$shares" ]; then
  SHARES=$shares PARTS=$((jobs / shares))
  for index in $(seq 0 $((jobs - 1))); do
    PART=$((index % PARTS)) SHARE=$((index / PARTS))
    run_case whole "$work/pass.log" 0
    [ "$rc" -eq 0 ] || echo "job $index exits $rc"
    cases="$(sed -n 's/^PROPTEST_CASES=\([0-9]*\) .*/\1/p' "$dir/called")"
    sort -u "$dir/called.names" | sed "s/\$/\t$cases/" >> "$work/played.txt"
    cat "$dir/called.seed" >> "$work/seeds.txt"
  done
fi
awk -F '\t' '{ cases[$1] += $2 } END { for (name in cases) print name "\t" cases[name] }' "$work/played.txt" | LC_ALL=C sort > "$work/totals.txt"
expect "the jobs of the workflow play every test with 10,000 cases" "$(sed 's/$/\t10000/' "$work/every.txt" | LC_ALL=C sort | diff - "$work/totals.txt" | grep '^[<>]')" ''
expect "every job has a seed of its own" "$(grep -xE '[0-9]+' "$work/seeds.txt" | sort -u | wc -l)" "$jobs"
expect "the workflow runs a plain list of jobs, at most 6 at once" "$(sed -n '/^    strategy:$/,/^    steps:$/p' "$workflow" | sed -E 's/\[1(, [0-9]+)+\]/[1, ...]/')" "$(printf '    strategy:\n      fail-fast: false\n      max-parallel: 6\n      matrix:\n        job: [1, ...]\n    steps:')"
expect "the workflow numbers the jobs from GitHub" "$(grep -B 5 -F 'nightly-run.sh' "$workflow" | grep -vE '^ *#' | tail -n 5)" "$(printf '        env:\n          INDEX: ${{ strategy.job-index }}\n          JOBS: ${{ strategy.job-total }}\n          SHARES: 4\n        run: bash .github/scripts/nightly-run.sh')"

# A job prints which share of which part it is, and the seed that plays it again.
PART=2 PARTS=3 SHARE=1 SHARES=4 LIST="$work/three.list" LIST2=''
run_case seeded "$work/pass.log" 0
seed="$(cat "$dir/called.seed")"
expect "a job prints its share and its seed" "$(grep -cxF "Part 3 of 3, share 2 of 4: PROPTEST_CASES=2500 PROPTEST_RNG_SEED=$seed" "$dir/called.screen")" 1
failing_log a::two 'assertion failed' > "$work/seeded.log"
run_case seeded "$work/seeded.log" 101
expect "the report holds the seed of the job" "$(body_has "PROPTEST_RNG_SEED=$(cat "$dir/called.seed") PROPTEST_CASES=2500")" yes
# A job count that the shares do not divide would leave a part out.
INDEX_ERROR="$(cd "$work" && INDEX=0 JOBS=33 SHARES=4 PATH="$work/bin:$PATH" bash "$here/nightly-run.sh" 2>&1)"
expect "a job count that the shares do not divide is refused" "$?" 2
expect "the refusal says why" "$(echo "$INDEX_ERROR" | grep -c '33 jobs do not divide into 4 shares')" 1
INDEX_ERROR="$(cd "$work" && INDEX=0 JOBS=24 SHARES=3 PATH="$work/bin:$PATH" bash "$here/nightly-run.sh" 2>&1)"
expect "a number of shares that does not divide 10,000 is refused" "$?" 2
expect "that refusal names the cases" "$(echo "$INDEX_ERROR" | grep -c '10,000 cases do not divide into 3 shares')" 1
PART=0 PARTS=1 SHARE=0 SHARES=1

expect "the workflow tells the issue script how the jobs ended" "$(grep -cxF '          RESULT: ${{ needs.properties.result }}' "$workflow")" 1
# A failed part is reported, and so is one that the time limit of its job stopped: its result is cancelled, but the run is not. A run that a person cancels is not reported.
expect "the workflow reports failed and cut-off parts only" "$(grep -A 9 '^  report:$' "$workflow" | grep '^    if: ')" "    if: \${{ !cancelled() && (needs.properties.result == 'failure' || needs.properties.result == 'cancelled') }}"
# The report of each part has its own artifact. The report job fetches several into a folder each, and a single one into report/ itself, so no part's report or money-loss file replaces another's.
expect "the workflow keeps the report of each part" "$(sed -n '/^      - name: Keep the report$/,/^$/p' "$workflow" | sed 's/upload-artifact@.*/upload-artifact/')" "$(printf '      - name: Keep the report\n        if: failure()\n        uses: actions/upload-artifact\n        with:\n          name: report-${{ strategy.job-index }}\n          path: report/\n          if-no-files-found: ignore')"
expect "the workflow fetches the report of every part" "$(sed -n '/^      - name: Fetch the reports$/,/^      - name: Open/p' "$workflow" | sed 's/download-artifact@.*/download-artifact/')" "$(printf '      - name: Fetch the reports\n        continue-on-error: true\n        uses: actions/download-artifact\n        with:\n          pattern: report-*\n          path: report/\n      - name: Open or extend the issue')"

# Neighbours in the list go to different parts: with 16 tests in 8 parts, a part holds two that stand 8 places apart.
PARTS=8 PART=1 LIST2=''
printf 'm::%s: test\n' a b c d e f g h i j k l m n o p > "$work/sixteen.list"
LIST="$work/sixteen.list"
run_case neighbours "$work/pass.log" 0
expect "neighbours go to different parts" "$(tr '\n' ' ' < "$dir/called.names")" "m::a m::i "

# A part that holds no test fails, and does not run the whole suite.
PARTS=17 PART=0
run_case empty "$work/pass.log" 0
expect "a part with no test fails" "$rc" 1
expect "the report names the part with no test" "$(body_has 'Part 1 of 17, share 1 of 1, holds no test.')" yes
expect "a part with no test runs nothing" "$([ -f "$dir/called" ] && echo ran || echo nothing)" nothing

# A passing part that ran fewer tests than it holds fails.
PART=0 PARTS=1 LIST="$work/three.list" SKIP=a::two
run_case skipped "$work/pass.log" 0
expect "a part that left a test out fails" "$rc" 1
expect "the report says that a test was left out" "$(body_has 'Part 1 of 1, share 1 of 1, holds 3 tests and ran 2.')" yes
SKIP=''

# A failure in one test program does not stop the later ones of the part.
LIST="$work/lib.list" LIST2="$work/engine.list"
run_case later "$work/pass.log" 101
expect "a failure keeps the exit code" "$rc" 101
expect "both test programs ran" "$(grep -cE '^running [0-9]+ tests$' "$dir/report/test.log")" 2
LIST="$work/three.list" LIST2=''

# A part that reaches its time limit fails, and its report says so and names the failed tests and the long ones that had not ended. Its log ends before any reason, so a failed test counts as a money loss.
printf 'test a::one has been running for over 60 seconds\ntest a::two has been running for over 60 seconds\ntest a::one ... ok\ntest a::three ... FAILED\n' > "$work/cut.log"
HANG=1
run_case cut "$work/cut.log" 0
expect "a part that is cut off fails" "$rc" 124
job_limit="$(sed -n 's/^    timeout-minutes: //p' "$workflow" | head -n 1)"
expect "the limit is 20 minutes below the one of the job" "$(cat "$dir/called.limit")" "$((job_limit - 20))m"
expect "the screen shows the log while the tests run" "$(grep -c 'a::one ... ok' "$dir/called.live")" 1
expect "the body says which part was cut off" "$(body_has 'Part 1 of 1, share 1 of 1, was cut off by its time limit.')" yes
expect "a cut-off part says that it proves nothing" "$(body_has 'Job properties (1) of the run did not finish: it proves nothing about the tests that had not ended.')" yes
expect "a cut-off part shows the last lines of its log" "$(body_has 'Last lines of the log:')" yes
expect "the body names the failed test of a cut-off part" "$(unfinished_has 'test a::three ... FAILED')" yes
expect "the body names the test that had not ended" "$(unfinished_has 'a::two had not ended')" yes
expect "the body does not name a long test that ended" "$(body_has 'a::one had not ended')" no
expect "a failed test of a cut-off part is a money loss" "$([ -f "$dir/report/money-loss" ] && echo yes || echo no)" yes
sed -i '/FAILED/d' "$work/cut.log"
run_case cut-green "$work/cut.log" 0
expect "a cut-off part with no failed test fails" "$rc" 124
expect "a cut-off part with no failed test says that it proves nothing" "$(body_has 'it proves nothing about the tests that had not ended.')" yes
expect "a cut-off part with no failed test lists no failing test" "$(body_has 'Failing tests')" no
expect "a cut-off part with no failed test is no money loss" "$([ -f "$dir/report/money-loss" ] && echo yes || echo no)" no
# Each test program is judged by itself: a plain failure whose program printed its reason is no money loss, although a later program was cut off. However many lines the failures take, the test that had not ended stays in the report.
{
  failing_log a::one 'assertion failed'
  for _ in $(seq 1 90); do echo "thread 'a::one' panicked at src/x.rs:1:1:"; done
  printf 'running 1 test\ntest a::two has been running for over 60 seconds\n'
} > "$work/cut-later.log"
run_case cut-later "$work/cut-later.log" 0
expect "a part whose later program is cut off fails" "$rc" 124
expect "a plain failure before the cut is no money loss" "$([ -f "$dir/report/money-loss" ] && echo yes || echo no)" no
expect "a long report still names the test that had not ended" "$(unfinished_has 'a::two had not ended')" yes
HANG=''

# A test program that dies before its summary (for example for want of memory) leaves a failed test without a reason, so it counts as a money loss, whatever the later programs print.
printf 'running 2 tests\ntest a::one has been running for over 60 seconds\ntest a::three ... FAILED\nerror: test failed (signal: 9, SIGKILL: kill)\nrunning 1 test\ntest a::two ... ok\ntest result: ok. 1 passed\n' > "$work/died.log"
run_case died "$work/died.log" 101
expect "a part whose program died keeps the exit code" "$rc" 101
expect "a failed test of a program that died is a money loss" "$([ -f "$dir/report/money-loss" ] && echo yes || echo no)" yes
expect "the body names the failed test of a program that died" "$(unfinished_has 'test a::three ... FAILED')" yes
expect "the body names the test that was running when its program died" "$(unfinished_has 'a::one had not ended')" yes
expect "the body lists the unfinished tests of the program that died" "$(section 'Tests of a test program' | grep -c 'a::one had not ended')" 1
expect "the body names a test of the later program only in the lines of its log" "$(grep -F 'a::two' "$dir/report/body.md")" '    test a::two ... ok'
expect "the body does not call a test of the later program unfinished" "$(body_has 'a::two had not ended')" no

# Two documentation tests of one file differ only after the first space of their names, so each is judged by its whole name. cargo test prints how a test is run (` - should panic`) after the name when the test ends, but not while it is running.
printf 'running 5 tests\ntest src/x.rs - a (line 1) ... FAILED\ntest src/x.rs - b (line 9) ... ok\ntest src/x.rs - c (line 20) has been running for over 60 seconds\ntest src/x.rs - d (line 30) has been running for over 60 seconds\ntest src/x.rs - d (line 30) - compile fail ... ok\ntest a::one has been running for over 60 seconds\ntest a::one - should panic ... ok\n' > "$work/names.log"
run_case names "$work/names.log" 101
expect "the body names the failed documentation test" "$(unfinished_has 'test src/x.rs - a (line 1) ... FAILED')" yes
expect "a failed documentation test without a reason is a money loss" "$([ -f "$dir/report/money-loss" ] && echo yes || echo no)" yes
expect "the body names the documentation test that had not ended" "$(unfinished_has 'src/x.rs - c (line 20) had not ended')" yes
expect "the body names no test that ended as unfinished" "$(grep -c 'had not ended' "$dir/report/body.md")" 1

# A property failure gives a complete body with the failing test, its input, and the seed, and keeps the test's exit code.
failing_log storage::overview::tests::the_total_is_right 'Test failed: wrong total; minimal failing input: v = [0, 0]' > "$work/prop.log"
run_case prop "$work/prop.log" 101 'cc 0a1b # shrinks to v = [0, 0]'
expect "a property failure keeps the exit code" "$rc" 101
expect "the body names the part" "$(body_has 'Part 1 of 1')" yes
expect "the body names the failing test" "$(section_has 'Failing tests' 'storage::overview::tests::the_total_is_right')" yes
expect "the body holds the failing input" "$(section_has 'Failing tests' 'minimal failing input: v = [0, 0]')" yes
expect "the body holds the seed" "$(section_has 'Seeds that proptest saved' 'cc 0a1b # shrinks to v = [0, 0]')" yes
expect "the body names the file of the seed" "$(section_has 'Seeds that proptest saved' '# proptest-regressions/x.txt')" yes
expect "the body is complete" "$(body_closed)" closed

# A plain test failure, with no proptest-regressions folder, still gives a complete body and the test's exit code.
failing_log storage::accounts::tests::a_plain_test 'assertion failed' > "$work/plain.log"
run_case plain "$work/plain.log" 101
expect "a plain failure keeps the exit code" "$rc" 101
expect "a plain failure gives a complete body" "$(body_closed)" closed

# A line of the log or of a seed file cannot end its block and be read as text of the issue, whatever its line ends are.
{
  failing_log a::one 'assertion failed'
  printf '```\n@someone\nplain\r```\n'
} > "$work/fence.log"
run_case fence "$work/fence.log" 101 'cc 0a1b'
expect "test output opens no code fence in the report" "$(fences "$dir/report/body.md")" 0
expect "test output stands in an indented block" "$(grep -cxF '    @someone' "$dir/report/body.md")" 1
expect "a carriage return starts no line outside the block" "$(tr '\r' '\n' < "$dir/report/body.md" | grep -cE '^ {0,3}```' | tr -d ' ')" 0

# Each of the four places that hold test output indents it: the unfinished tests, the failures, the last lines of the log, and the seeds.
printf 'running 1 test\ntest mark::failed ... FAILED\nthread MARK panicked at src/x.rs:1:1:\n' > "$work/marked.log"
run_case marked "$work/marked.log" 101 'cc mark'
expect "the unfinished tests and the log are indented" "$(grep -cxF '    test mark::failed ... FAILED' "$dir/report/body.md")" 2
expect "the failures and the log are indented" "$(grep -cxF '    thread MARK panicked at src/x.rs:1:1:' "$dir/report/body.md")" 2
expect "the seeds are indented" "$(grep -cxF '    cc mark' "$dir/report/body.md")" 1
expect "no line of test output stands outside a block" "$(grep -i 'mark' "$dir/report/body.md" | grep -vc '^    ')" 0

# The report names the job by its number in the run.
printf 'running 1 test\ntest a::two has been running for over 60 seconds\n' > "$work/clean.log"
PART=5 PARTS=8 LIST="$work/lib.list"
HANG=1
run_case sixth "$work/clean.log" 0
expect "the report names the job that did not finish" "$(body_has 'Job properties (6) of the run did not finish')" yes
PART=0 PARTS=1 LIST="$work/three.list" HANG=''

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
expect "a large log keeps 80 lines of the failures" "$(section 'Failing tests' | grep -c '^    ')" 80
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
expect "a build failure shows the last lines of its log" "$(section_has 'Last lines of the log' 'error: could not compile the package')" yes
expect "a build failure is not called a cut-off" "$(body_has 'did not finish')" no

# run_issue <name> <marker: yes|no> <issues json> <events json>: runs nightly-issue.sh in a fresh folder with the stand-in gh and sets rc, dir; the gh calls are in $dir/gh.log.
run_issue() {
  dir=$(mktemp -d "$work/issue.XXXXXX")
  mkdir -p "$dir/report/report-0" "$dir/report/report-5"
  echo "body of part 0" > "$dir/report/report-0/body.md"
  echo "body of part 5" > "$dir/report/report-5/body.md"
  [ "$2" = yes ] && touch "$dir/report/report-5/money-loss"
  echo "$3" > "$dir/issues.json"
  echo "$4" > "$dir/events-fixture.json"
  (cd "$dir" && GHLOG="$dir/gh.log" ISSUES="$dir/issues.json" EVENTS="$dir/events-fixture.json" GH_TOKEN=x OWNER=quiet-node REPO=o/r RUN_URL=u COMMIT=c PATH="$work/bin:$PATH" bash "$here/nightly-issue.sh" >/dev/null 2>&1)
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
expect "a new issue mentions parts without a report" "$(calls 'A job that wrote no report')" 1
expect "a failed run says that it failed" "$(calls 'The nightly property run failed at commit')" 1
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
  (cd "$dir" && GHLOG="$dir/gh.log" ISSUES="$work/none.json" GH_TOKEN=x OWNER=quiet-node REPO=o/r RUN_URL=u COMMIT=c PATH="$work/bin:$PATH" bash "$here/nightly-issue.sh" >/dev/null 2>&1)
  rc=$?
}
echo "$none" > "$work/none.json"
issue_in_dir
expect "a run without a report exits 0" "$rc" 0
expect "a run without a report opens an issue" "$(calls 'issue create')" 1
expect "the issue mentions parts without a report" "$(calls 'A job that wrote no report')" 1
dir=$(mktemp -d "$work/issue.XXXXXX")
RESULT=cancelled issue_in_dir
expect "a run that did not finish says why that can be" "$(calls 'A job was stopped, by its time limit or by GitHub, or never started.')" 1
expect "a run that did not finish says so" "$(calls 'The nightly property run did not finish at commit')" 1
expect "a run that did not finish does not claim that no test failed" "$(calls 'not a failing test')" 0
expect "a run that did not finish says what it does not prove" "$(calls 'proves nothing about the tests it had not finished')" 2
expect "a run that did not finish does not say that it failed" "$(calls 'property run failed at commit')" 0
expect "a run that did not finish gets no label" "$(calls 'money-loss')" 0
# A single report lies in report/ itself.
dir=$(mktemp -d "$work/issue.XXXXXX")
mkdir -p "$dir/report"
echo "body of the only part" > "$dir/report/body.md"
touch "$dir/report/money-loss"
issue_in_dir
expect "a single report is in the issue" "$(calls '^body of the only part$')" 1
expect "a single report keeps the label" "$(calls 'issue create.*--label money-loss')" 1
# Each long report is cut to its share, so every failed part stays in the issue, and a short one stays whole.
dir=$(mktemp -d "$work/issue.XXXXXX")
mkdir -p "$dir/report/report-1" "$dir/report/report-2" "$dir/report/report-3"
for part in 1 3; do
  { echo "body of part $part"; for _ in $(seq 1 3000); do echo "    a line of a very long report of a part"; done; } > "$dir/report/report-$part/body.md"
done
echo "body of part 2" > "$dir/report/report-2/body.md"
issue_in_dir
expect "very long reports open an issue" "$(calls 'issue create')" 1
expect "very long reports are cut" "$([ "$(wc -c < "$dir/issue.md")" -lt 65536 ] && echo cut || echo long)" cut
expect "every part stays in the issue" "$(calls '^body of part [123]$')" 3
expect "a cut report says so" "$(calls 'This report was cut')" 2
expect "a cut report ends each long report with a whole line" "$(grep -c '^    a line of a very long report of a part$' "$dir/issue.md")" "$(grep -c '^    a line' "$dir/issue.md")"
expect "a cut report holds no code fence" "$(calls '^```')" 0

if [ "$failures" -ne 0 ]; then
  echo "$failures nightly-run test(s) failed." >&2
  exit 1
fi
echo "The nightly-run tests passed."
