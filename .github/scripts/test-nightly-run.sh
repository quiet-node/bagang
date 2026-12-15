#!/usr/bin/env bash
# Tests .github/scripts/nightly-run.sh against a stand-in `cargo` that prints a canned test log. Run: bash .github/scripts/test-nightly-run.sh

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

mkdir -p "$work/bin"
cat > "$work/bin/cargo" <<'SHIM'
#!/usr/bin/env bash
cat "$FIXTURE"
exit "$FIXTURE_RC"
SHIM
chmod +x "$work/bin/cargo"

# A cargo test log in which the test named by $1 fails with the panic text $2, then the summary list of failed tests.
failing_log() {
  printf 'running 1 test\ntest %s ... FAILED\n\nfailures:\n\n---- %s stdout ----\n\nthread %s panicked at src/x.rs:1:1:\n%s\n\nfailures:\n    %s\n\ntest result: FAILED. 0 passed; 1 failed\n' "$1" "$1" "'$1'" "$2" "$1"
}

# run_case <name> <log file> <exit code>: runs the script in a fresh folder with the stand-in cargo and sets rc, dir. A folder named plain-* has no proptest-regressions folder, as after a plain test failure; any other folder has one, as after a property failure.
run_case() {
  dir="$work/$1"
  mkdir -p "$dir"
  case "$1" in
    plain*) ;;
    *) mkdir -p "$dir/proptest-regressions" && echo "cc 00 # shrinks to n = 1" > "$dir/proptest-regressions/x.txt" ;;
  esac
  FIXTURE="$2" FIXTURE_RC="$3" PATH="$work/bin:$PATH" bash -c "cd '$dir' && bash -eo pipefail '$here/nightly-run.sh'" >/dev/null 2>&1
  rc=$?
}

expect() {
  if [ "$2" != "$3" ]; then
    echo "FAIL $1: expected '$3', got '$2'"
    failures=$((failures + 1))
  fi
}

has_label() { [ -f "$dir/report/money-loss" ] && echo label || echo none; }
body_closed() { [ "$(tail -n 1 "$dir/report/body.md" 2>/dev/null)" = '```' ] && echo closed || echo cut; }

# A passing run writes no report.
printf 'test result: ok. 3 passed\n' > "$work/pass.log"
run_case pass "$work/pass.log" 0
expect "a passing run exits 0" "$rc" 0
expect "a passing run writes no body" "$([ -f "$dir/report/body.md" ] && echo body || echo none)" none

# A plain test failure, with no proptest-regressions folder, still gives a complete body and the test's exit code.
failing_log storage::overview::tests::the_total_is_right 'assertion `left == right` failed: wrong total' > "$work/plain.log"
run_case plain-test "$work/plain.log" 101
expect "a plain failure keeps the exit code" "$rc" 101
expect "a plain failure gives a complete body" "$(body_closed)" closed
expect "a plain failure in a counting module is labeled" "$(has_label)" label

# A failure that is not a wrong count gets no label, whatever words its text holds.
failing_log storage::accounts::tests::an_account_is_named 'assertion failed: served.chars().count() <= 200' > "$work/other.log"
run_case other "$work/other.log" 101
expect "a failure outside the counting modules is not labeled" "$(has_label)" none

# A wrong total whose value sits on a continuation line is labeled.
failing_log storage::overview::tests::every_line_matches 'assertion `left == right` failed
  left: 4
 right: 2' > "$work/continued.log"
run_case continued "$work/continued.log" 101
expect "a wrong total on a continuation line is labeled" "$(has_label)" label

# A money-module failure is labeled.
failing_log money::tests::checked_add_matches_wide_arithmetic 'assertion failed: left == right' > "$work/money.log"
run_case money "$work/money.log" 101
expect "a money failure is labeled" "$(has_label)" label

# A very large log still gets its label.
{
  failing_log storage::overview::tests::each_transaction_is_counted_once 'Test failed: counted 30 times'
  for _ in $(seq 1 3000); do
    printf "thread 'storage::overview::tests::each_transaction_is_counted_once' panicked at src/x.rs:1:1:\nTest failed: counted 30 times; minimal failing input: v = [0, 0]\n"
  done
} > "$work/large.log"
run_case large "$work/large.log" 101
expect "a large log is labeled" "$(has_label)" label

# A failure in each other module that holds an amount, a row count, or a journal entry is labeled.
for name in \
  plaid::transactions::tests::any_amount_in_cents_is_read_exactly \
  import::csv::tests::stray_quotes_in_descriptions_never_lose_a_row \
  import::ofx::tests::an_amount_is_read_exactly \
  storage::journal::tests::every_change_has_its_journal_entry; do
  failing_log "$name" 'Test failed: a row is lost' > "$work/module.log"
  run_case module "$work/module.log" 101
  expect "a failure in $name is labeled" "$(has_label)" label
done

# Every module that holds a property test is either in the label list or named here as holding no money, count, or journal rule, so a new property module is never left out unseen.
unlabeled='bank_text|storage::(accounts|category_requests|rules)'
root=$(cd "$here/../.." && pwd)
while IFS= read -r file; do
  module=${file#"$root"/src/}
  module=${module%/tests.rs}
  module=${module//\//::}
  if printf '    %s::x\n' "$module" | grep -qEf "$here/nightly-money-modules.txt"; then
    continue
  fi
  if printf '%s\n' "$module" | grep -qE "^($unlabeled)\$"; then
    continue
  fi
  echo "FAIL $module holds a property test and is in neither the label list nor the unlabeled list"
  failures=$((failures + 1))
done < <(grep -rl 'proptest!' "$root/src" --include=tests.rs)

if [ "$failures" -ne 0 ]; then
  echo "$failures nightly-run test(s) failed." >&2
  exit 1
fi
echo "The nightly-run tests passed."
