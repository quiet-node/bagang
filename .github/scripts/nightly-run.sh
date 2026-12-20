#!/usr/bin/env bash
# The nightly property run: runs the whole suite with PROPTEST_CASES=10000 and, on a failure, writes report/body.md (the failing tests, their minimal failing steps, and the seeds proptest saved) and exits with the test run's code. It also writes the empty file report/money-loss when a property test failed, which is the run's only labeling decision (nightly-issue.sh reads it). Run from the repository root by .github/workflows/nightly-properties.yml.
set -eo pipefail

mkdir -p report
rc=0
PROPTEST_CASES=10000 cargo test --locked -- --color never > report/test.log 2>&1 || rc=$?
tail -n 40 report/test.log
if [ "$rc" -eq 0 ]; then
  exit 0
fi
# A failed property is what proptest reports with a minimal failing input: a property over money, counts, matching, or the journal. A plain test failure, a build failure, or a time-out is not one, so it gets no label. The log is searched as a file, so no pipe closes early under pipefail.
if grep -q 'minimal failing input' report/test.log; then
  touch report/money-loss
fi
# Each step reads a file, never a pipe that closes early, so a large log cannot make a step fail under pipefail.
grep -E '^---- |panicked at|Test failed|minimal failing input|^failures:|^    [A-Za-z0-9_:]+$' report/test.log > report/failed.txt || true
{
  echo "Failing tests and their minimal failing steps:"
  echo
  echo '```text'
  head -n 80 report/failed.txt
  echo '```'
  echo
  echo "Seeds that proptest saved (each \`cc\` line replays one failure):"
  echo
  echo '```text'
  if [ -d proptest-regressions ]; then
    find proptest-regressions -type f > report/seed-files.txt
    while IFS= read -r file; do
      echo "# $file"
      grep -E '^cc ' "$file" || true
    done < report/seed-files.txt
  fi
  echo '```'
} > report/body.md
exit "$rc"
