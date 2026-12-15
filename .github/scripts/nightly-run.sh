#!/usr/bin/env bash
# The nightly property run: runs the whole suite at 10,000 cases and, on a failure, writes report/body.md (the failing tests, their minimal failing steps, and the seeds proptest saved) and report/money-loss when the failure text names a count. Run from the repository root by .github/workflows/nightly-properties.yml.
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
  find proptest-regressions -type f 2>/dev/null | while IFS= read -r file; do
    echo "# $file"
    grep -E '^cc ' "$file" || true
  done
  echo '```'
} > report/body.md
if grep -E '^---- |panicked at|Test failed|minimal failing input' report/test.log | grep -qiE 'count|total|amount|cents|balance'; then
  touch report/money-loss
fi
exit "$rc"
