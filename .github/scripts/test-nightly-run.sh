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

if [ "$failures" -ne 0 ]; then
  echo "$failures nightly-run test(s) failed." >&2
  exit 1
fi
echo "The nightly-run tests passed."
