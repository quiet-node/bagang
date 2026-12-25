#!/usr/bin/env bash
# One part of the nightly property run: runs every PARTS-th test of the whole suite, beginning at PART (0 to PARTS - 1), with PROPTEST_CASES=10000. The parts 0 to PARTS - 1 together run every test once. On every failure it writes report/body.md (what went wrong with the part, the failing tests, their minimal failing steps, and the seeds proptest saved) and exits with the test run's code, or with 1 when the part held or ran the wrong tests. It also writes the empty file report/money-loss when a property test failed, which is the run's only labeling decision (nightly-issue.sh reads it). Run from the repository root by .github/workflows/nightly-properties.yml.
set -eo pipefail

: "${PART:?}" "${PARTS:?}"
mkdir -p report
rc=0
reason="failed."
cargo test --locked -- --list > report/list.txt 2> report/test.log || rc=$?
if [ "$rc" -ne 0 ]; then
  cat report/test.log
else
  # Neighbours in the sorted list go to different parts, because the long tests of a module stand together. A name that two test programs share stays in one part, because the names below select it in both.
  sed -n 's/: test$//p' report/list.txt | LC_ALL=C sort | awk -v part="$PART" -v parts="$PARTS" '$0 != last { count++; last = $0 } count % parts == part' > report/part.txt
  mapfile -t names < report/part.txt
  # With no name, cargo test would run the whole suite.
  if [ "${#names[@]}" -eq 0 ]; then
    rc=1
    reason="holds no test."
  else
    # A failed test program does not stop the later ones, so every test of the part has a result. The log goes to the screen while the tests run, so it shows when each test ended. The time limit is below the one of the job, so a part that reaches it ends as a failure (code 124) with its report written.
    PROPTEST_CASES=10000 timeout 310m cargo test --locked --no-fail-fast -- --color never --exact "${names[@]}" 2>&1 | tee report/test.log || rc=$?
    ran="$(awk '/^running [0-9]+ tests?$/ { sum += $2 } END { print sum + 0 }' report/test.log)"
    if [ "$rc" -eq 124 ]; then
      reason="was cut off by its time limit. A failed test below has no reason, because the tests print it only at the end."
    elif [ "$rc" -eq 0 ] && [ "$ran" -ne "${#names[@]}" ]; then
      rc=1
      reason="holds ${#names[@]} tests and ran $ran."
    fi
  fi
fi
if [ "$rc" -eq 0 ]; then
  exit 0
fi
# The number is the one in the name of the job: the matrix counts from 1.
reason="Part $((PART + 1)) of $PARTS $reason"
echo "::error::$reason"
# A failed property is what proptest reports with a minimal failing input: a property over money, counts, matching, or the journal. A plain test failure, a build failure, or a time-out is not one, so it gets no label. In a part that was cut off, the log ends before the reason of a failed test, so any failed test there gets the label. The log is searched as a file, so no pipe closes early under pipefail.
if grep -q 'minimal failing input' report/test.log || { [ "$rc" -eq 124 ] && grep -qE '^test .* \.\.\. FAILED$' report/test.log; }; then
  touch report/money-loss
fi
# Each step reads a file, never a pipe that closes early, so a large log cannot make a step fail under pipefail.
grep -E '^---- |panicked at|Test failed|minimal failing input|^failures:|^    [A-Za-z0-9_:]+$' report/test.log > report/failed.txt || true
if [ "$rc" -eq 124 ]; then
  grep -E '^test .* \.\.\. FAILED$' report/test.log >> report/failed.txt || true
  awk '/^test .* has been running for over/ { long[$2] } /^test .* \.\.\. / { ended[$2] } END { for (name in long) if (!(name in ended)) print name " had not ended" }' report/test.log | LC_ALL=C sort >> report/failed.txt
fi
{
  echo "$reason"
  echo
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
