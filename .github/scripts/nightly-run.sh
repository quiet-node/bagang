#!/usr/bin/env bash
# The nightly property run: runs the whole suite at 10,000 cases and, on a failure, writes report/body.md (the failing tests, their minimal failing steps, and the seeds proptest saved) and report/money-loss when a test in a module of nightly-money-modules.txt failed. Run from the repository root by .github/workflows/nightly-properties.yml.
set -eo pipefail

mkdir report
rc=0
PROPTEST_CASES=10000 cargo test --locked -- --color never > report/test.log 2>&1 || rc=$?
tail -n 40 report/test.log
if [ "$rc" -eq 0 ]; then
  exit 0
fi
{
  echo "Failing tests and their minimal failing steps:"
  echo
  echo '```text'
  grep -E '^---- |panicked at|Test failed|minimal failing input|^failures:|^    [a-z_:0-9]+$' report/test.log | head -n 80 || true
  echo '```'
  echo
  echo "Seeds that proptest saved (each \`cc\` line replays one failure):"
  echo
  echo '```text'
  if [ -d proptest-regressions ]; then
    find proptest-regressions -type f | while IFS= read -r file; do
      echo "# $file"
      grep -E '^cc ' "$file" || true
    done
  fi
  echo '```'
} > report/body.md
# The label follows what failed, not the words of the output: a failed test in a module listed in nightly-money-modules.txt, which holds money, counts, matching, undo, or the journal (the failing-test list that cargo prints last). The names are read from a file, so no pipe closes early under pipefail.
grep -E '^    [A-Za-z0-9_:]+$' report/test.log > report/failed.txt || true
if grep -qEf "$(dirname "$0")/nightly-money-modules.txt" report/failed.txt; then
  touch report/money-loss
fi
exit "$rc"
