#!/usr/bin/env bash
# Tests of scratch-tests.sh and of the promises of scratch-tests.yml. It compiles nothing: `cargo` is a stand-in.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
script="$here/scratch-tests.sh"
workflow="$here/../workflows/scratch-tests.yml"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export RUNNER_TEMP="$work"
failed=0

expect() { # expect <name> <exit status> <command...>
  local name=$1 want=$2 got=0
  shift 2
  "$@" >"$work/out" 2>&1 || got=$?
  [ "$got" -eq "$want" ] || { echo "FAIL $name: exit $got, not $want"; cat "$work/out"; failed=1; }
}

hash=0123456789abcdef0123456789abcdef01234567
form() { expect "form $5: $1|$2|$3|$4" "$5" env COMMIT="$1" FILTERS="$2" SUITE="$3" TOKEN="$4" bash "$script" check; }
form "$hash" 'money:: a_b' lib a1 0
form "$hash" keys engine a1 0
for commit in abc "${hash}0" "${hash^^}"; do form "$commit" a lib a1 1; done
for filters in '' '  ' -x 'a;b' '$(id)' $'a\nb' '*' é; do form "$hash" "$filters" lib a1 1; done
for suite in '' doc 'lib engine'; do form "$hash" a "$suite" a1 1; done
for token in '' 'a b' a-b 'a;b'; do form "$hash" a lib "$token" 1; done

mkdir "$work/bin"
cat >"$work/bin/cargo" <<'STUB'
#!/usr/bin/env bash
echo "args: $*"
case $STUB in
  passed) printf 'running 1 test\ntest result: ok. 1 passed; 0 failed;\n' ;;
  failed) printf 'running 1 test\ntest result: FAILED. 0 passed; 1 failed;\n'; exit 101 ;;
  not-built) echo 'error[E0308]: mismatched types'; exit 101 ;;
  none-ran) printf 'running 0 tests\ntest result: ok. 0 passed; 0 failed;\n' ;;
esac
STUB
chmod +x "$work/bin/cargo"
for word in passed:0 failed:1 not-built:1 none-ran:1; do
  expect "$word" "${word#*:}" env PATH="$work/bin:$PATH" STUB="${word%:*}" SUITE=lib FILTERS='a  b::c' bash "$script" run
  grep -qx "scratch-result: ${word%:*}" "$work/out" || { echo "FAIL ${word%:*}: no result line"; failed=1; }
done
grep -qx 'args: test --locked --lib -- --color never a b::c' "$work/out" || { echo "FAIL lib arguments"; failed=1; }
expect engine 0 env PATH="$work/bin:$PATH" STUB=passed SUITE=engine FILTERS=a bash "$script" run
grep -qx 'args: test --locked --test engine -- --color never a' "$work/out" || { echo "FAIL engine arguments"; failed=1; }

git init -q "$work/tree" && cd "$work/tree" || exit 1
echo old >file && git add file
echo new >file
good="$(git diff --binary | gzip | base64 -w0)"
git checkout -q file
expect "no patch" 0 env PATCH= bash "$script" apply
expect "patch of no change" 0 env PATCH="$(printf '' | gzip | base64 -w0)" bash "$script" apply
expect "good patch" 0 env PATCH="$good" bash "$script" apply
[ "$(cat file)" = new ] || { echo "FAIL good patch: not applied"; failed=1; }
expect "broken patch" 1 env PATCH=Zm9v bash "$script" apply

has() { grep -qE -- "$1" "$workflow" || { echo "FAIL workflow: no line matches $1"; failed=1; }; }
lacks() { ! grep -qE -- "$1" "$workflow" || { echo "FAIL workflow: a line matches $1"; failed=1; }; }
has '^  contents: read$'
has '^cache-mode: read$'
has 'uses: actions/cache/restore@[0-9a-f]{40}'
lacks 'uses: actions/cache(/save)?@'
lacks 'secrets|: write$|^  (push|pull_request|schedule)'

[ "$failed" -eq 0 ] && echo ok
exit "$failed"
