#!/usr/bin/env bash
# The deciding shell parts of scratch-tests.yml, so that test-scratch-tests.sh can run them.
#
# Usage: scratch-tests.sh check   judge the form of COMMIT, FILTERS, SUITE and TOKEN
#        scratch-tests.sh apply   apply PATCH (git diff --binary, gzip then base64, or empty)
#        scratch-tests.sh run     run the tests of SUITE that match FILTERS; the last line is `scratch-result: <word>`
set -euo pipefail

refuse() { echo "::error::$1"; exit 1; }

case ${1:-} in
  check)
    export LC_ALL=C
    [[ ${COMMIT:-} =~ ^[0-9a-f]{40}$ ]] || refuse "commit is not a full hash"
    [[ ${FILTERS:-} =~ ^[A-Za-z0-9_:\ ]+$ && ${FILTERS:-} =~ [A-Za-z0-9_] ]] || refuse "filters holds a character that no test name has, or no name"
    [[ ${SUITE:-} == lib || ${SUITE:-} == engine ]] || refuse "suite is neither lib nor engine"
    [[ ${TOKEN:-} =~ ^[A-Za-z0-9]+$ ]] || refuse "token holds more than letters and digits"
    ;;
  apply)
    if [ -n "${PATCH:-}" ]; then
      printf '%s' "$PATCH" | base64 -d | gunzip >"$RUNNER_TEMP/scratch.patch"
      # No change encodes to an empty file. git apply refuses any other text that holds no diff.
      [ ! -s "$RUNNER_TEMP/scratch.patch" ] || git apply --whitespace=nowarn "$RUNNER_TEMP/scratch.patch"
    fi
    ;;
  run)
    case $SUITE in
      lib) tests=(--lib) ;;
      engine) tests=(--test engine) ;;
      *) refuse "suite is neither lib nor engine" ;;
    esac
    read -ra names <<<"$FILTERS"
    log="$RUNNER_TEMP/scratch.log"
    rc=0
    cargo test --locked "${tests[@]}" -- --color never "${names[@]}" 2>&1 | tee "$log" || rc=$?
    ran="$(awk '/^test result:/ {n += $4 + $6} END {print n + 0}' "$log")"
    if [ "$rc" -ne 0 ]; then
      result=failed
      grep -qE '^running [0-9]+ tests?$' "$log" || result=not-built
    elif [ "$ran" -eq 0 ]; then
      result=none-ran
    else
      result=passed
    fi
    echo "scratch-result: $result"
    [ "$result" = passed ]
    ;;
  *)
    refuse "usage: scratch-tests.sh check|apply|run"
    ;;
esac
