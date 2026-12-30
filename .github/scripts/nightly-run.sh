#!/usr/bin/env bash
# One job of the nightly property run. The JOBS jobs are JOBS / SHARES parts of the suite, each run SHARES times. The job INDEX (0 to JOBS - 1) runs every PARTS-th test of the whole suite, beginning at its part, with 10,000 / SHARES cases and a random seed of its own, which it prints. The jobs together run every property test that reads PROPTEST_CASES with 10,000 cases (the `check_refused_step` tests keep their fixed 48). A job count or a case count that does not divide into the shares exits 2 before any test, with no report. On every failure it writes report/body.md (what went wrong with the job, the failing tests, their minimal failing steps, and the seeds proptest saved) and exits with the test run's code, or with 1 when the part held or ran the wrong tests. It also writes the empty file report/money-loss when a property test failed, or when a test failed in a program that ended before it gave the reason, which is the run's only labeling decision (nightly-issue.sh reads it). Run from the repository root by .github/workflows/nightly-properties.yml.
set -eo pipefail

: "${INDEX:?}" "${JOBS:?}" "${SHARES:?}"
if [ $((JOBS % SHARES)) -ne 0 ]; then
  echo "::error::$JOBS jobs do not divide into $SHARES shares."
  exit 2
fi
if [ $((10000 % SHARES)) -ne 0 ]; then
  echo "::error::10,000 cases do not divide into $SHARES shares."
  exit 2
fi
PARTS=$((JOBS / SHARES))
PART=$((INDEX % PARTS))
cases=$((10000 / SHARES))
# The numbers in words count from 1.
label="Part $((PART + 1)) of $PARTS, share $((INDEX / PARTS + 1)) of $SHARES"
seed="$(od -An -N8 -tu8 /dev/urandom | tr -d ' ')"
export PROPTEST_RNG_SEED="$seed"
echo "$label: PROPTEST_CASES=$cases PROPTEST_RNG_SEED=$seed"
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
    PROPTEST_CASES=$cases timeout 310m cargo test --locked --no-fail-fast -- --color never --exact "${names[@]}" 2>&1 | tee report/test.log || rc=$?
    ran="$(awk '/^running [0-9]+ tests?$/ { sum += $2 } END { print sum + 0 }' report/test.log)"
    if [ "$rc" -eq 124 ]; then
      reason="was cut off by its time limit."
    elif [ "$rc" -eq 0 ] && [ "$ran" -ne "${#names[@]}" ]; then
      rc=1
      reason="holds ${#names[@]} tests and ran $ran."
    fi
  fi
fi
if [ "$rc" -eq 0 ]; then
  exit 0
fi
reason="$label, $reason"
echo "::error::$reason"
# A test program prints the reasons of its failed tests only in its summary. For each program that ended without one (cut off, or killed), this lists the failed tests and the long ones that had not ended. A test is known by its whole name, because the name of a documentation test holds spaces. The way it is run stands behind the name only on the line that ends it.
awk '
  function flush() { for (name in open) print open[name]; split("", open) }
  function name_before(rest,  name) {
    name = $0
    sub(/^test /, "", name)
    sub(rest, "", name)
    sub(/ - (should panic|compile fail|compile)$/, "", name)
    return name
  }
  /^running [0-9]+ tests?$/ { flush() }
  /^test result: / { split("", open) }
  /^test .* has been running for over / { name = name_before(" has been running for over .*"); open[name] = name " had not ended" }
  /^test .* \.\.\. / { delete open[name_before(" [.][.][.] .*")] }
  /^test .* \.\.\. FAILED$/ { open[name_before(" [.][.][.] .*")] = $0 }
  END { flush() }
' report/test.log | LC_ALL=C sort > report/no-summary.txt
# A failed property is what proptest reports with a minimal failing input: a property over money, counts, matching, or the journal. A plain test failure, a build failure, or a time-out is not one, so it gets no label. A failed test without a reason may be one, so it gets the label. The logs are searched as files, so no pipe closes early under pipefail.
if grep -q 'minimal failing input' report/test.log || grep -q 'FAILED$' report/no-summary.txt; then
  touch report/money-loss
fi
# Each step reads a file, never a pipe that closes early, so a large log cannot make a step fail under pipefail.
# Test output goes into an indented block: a line of it can end a fenced block, but not an indented one. A carriage return counts as a line end, so it becomes one before the indent.
quote() { tr '\r' '\n' | sed 's/^/    /'; }
grep -E '^---- |panicked at|Test failed|minimal failing input|^failures:|^    [A-Za-z0-9_:]+$' report/test.log > report/failed.txt || true
{
  echo "$reason"
  echo
  echo "To play a failed test again: \`PROPTEST_RNG_SEED=$seed PROPTEST_CASES=$cases cargo test --locked -- --exact <test name>\`"
  echo
  if [ -s report/no-summary.txt ]; then
    echo "Tests of a test program that ended before it printed its summary, so a failure here has no reason:"
    echo
    quote < report/no-summary.txt
    echo
  fi
  if [ "$rc" -eq 124 ]; then
    echo "Job properties ($((INDEX + 1))) of the run did not finish: it proves nothing about the tests that had not ended."
    echo
  fi
  if [ -s report/failed.txt ]; then
    echo "Failing tests and their minimal failing steps:"
    echo
    head -n 80 report/failed.txt | quote
    echo
  fi
  echo "Last lines of the log:"
  echo
  tail -n 15 report/test.log | quote
  echo
  echo "Seeds that proptest saved (each \`cc\` line replays one failure):"
  echo
  if [ -d proptest-regressions ]; then
    find proptest-regressions -type f > report/seed-files.txt
    while IFS= read -r file; do
      echo "# $file"
      grep -E '^cc ' "$file" || true
    done < report/seed-files.txt | quote
  fi
} > report/body.md
exit "$rc"
