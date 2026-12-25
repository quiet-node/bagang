#!/usr/bin/env bash
# One part of the nightly property run: runs every PARTS-th test of the whole suite, beginning at PART (0 to PARTS - 1), with PROPTEST_CASES=10000. The parts 0 to PARTS - 1 together run every test once. On a failure it writes report/body.md (the failing tests, their minimal failing steps, and the seeds proptest saved) and exits with the test run's code. It also writes the empty file report/money-loss when a property test failed, which is the run's only labeling decision (nightly-issue.sh reads it). Run from the repository root by .github/workflows/nightly-properties.yml.
set -eo pipefail

: "${PART:?}" "${PARTS:?}"
mkdir -p report
rc=0
cargo test --locked -- --list > report/list.txt 2> report/test.log || rc=$?
if [ "$rc" -ne 0 ]; then
  cat report/test.log
else
  # Neighbours in the sorted list go to different parts, because the long tests of a module stand together. A name that two test programs share stays in one part, because the names below select it in both.
  sed -n 's/: test$//p' report/list.txt | LC_ALL=C sort | awk -v part="$PART" -v parts="$PARTS" '$0 != last { count++; last = $0 } count % parts == part' > report/part.txt
  # With no name, cargo test would run the whole suite.
  if [ ! -s report/part.txt ]; then
    echo "::error::Part $PART of $PARTS holds no test."
    exit 1
  fi
  mapfile -t names < report/part.txt
  # A failed test program does not stop the later ones, so every test of the part has a result. The log goes to the screen while the tests run, so a part that is cut off still shows when each test ended and which long ones had not.
  PROPTEST_CASES=10000 cargo test --locked --no-fail-fast -- --color never --exact "${names[@]}" 2>&1 | tee report/test.log || rc=$?
fi
if [ "$rc" -eq 0 ]; then
  ran="$(awk '/^running [0-9]+ tests?$/ { sum += $2 } END { print sum + 0 }' report/test.log)"
  if [ "$ran" -ne "${#names[@]}" ]; then
    echo "::error::Part $PART of $PARTS holds ${#names[@]} tests and ran $ran."
    exit 1
  fi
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
