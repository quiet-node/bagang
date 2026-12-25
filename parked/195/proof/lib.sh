# Helpers of the throwaway README proof (#195). Sourced by each script. Works with bash 3.2.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$HERE/../.." && pwd)"
README="$REPO_DIR/README.md"
OS="$(uname -s)"
if [ "$OS" = Darwin ]; then
  DEFAULT_DATA="$HOME/Library/Application Support/bagang"
else
  DEFAULT_DATA="$HOME/.local/share/bagang"
fi
INSTALL='curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh'

fail() { echo "PROOF FAIL $*"; echo "::error::$*"; exit 1; }
pass() { echo "PROOF OK   $*"; }
# The command given must stand in the README as it is run here.
in_readme() { grep -qF -- "$1" "$README" || fail "not in the README: $1"; }
# Runs a README command word for word in the current shell.
readme() { in_readme "$1"; echo "\$ $1"; eval "$1"; }
has() { printf '%s\n' "$1" | grep -qF -- "$2" || fail "$3: expected '$2' in: $1"; }
field() { python3 -I "$HERE/json_field.py" "$1"; }
wait_status() {
  for _ in $(seq 40); do if "$1" status >/dev/null 2>&1; then return 0; fi; sleep 0.5; done
  fail "no answer to status from $1 with BAGANG_DATA_DIR=${BAGANG_DATA_DIR:-unset}"
}
# Creates a key and sets KEY, which the log never shows.
new_key() {
  KEY="$("$1" key create "$2" --kind "$3" | field data.key)"
  echo "::add-mask::$KEY"
}
dump() { python3 -I "$HERE/db.py" dump "$1" "$2"; }
compare() { python3 -I "$HERE/db.py" compare "$1" "$2"; }
# Stops one server that this script started, by its process number, and waits for its end.
stop_pid() { kill "$1"; for _ in $(seq 60); do kill -0 "$1" 2>/dev/null || return 0; sleep 0.5; done; fail "server $1 did not stop"; }
# Gives the installed server a data folder of its own, which a development build needs.
service_env() {
  if [ "$OS" = Darwin ]; then launchctl setenv BAGANG_DATA_DIR "$1"; else systemctl --user set-environment BAGANG_DATA_DIR="$1"; fi
}
# install.sh, unchanged, with main's program in place of the release's, through the two addresses the script itself reads. A development build needs a data folder and a port of its own, so the service gets them from its environment.
install_main() {
  case "$OS-$(uname -m)" in
    Darwin-arm64) target=aarch64-apple-darwin ;;
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    *) fail "unexpected machine" ;;
  esac
  name="bagang-v0.0.2-$target"
  mkdir -p "stage/$name" serve/v0.0.2
  cp "$1" "stage/$name/bagang"
  tar -czf "serve/v0.0.2/$name.tar.gz" -C stage "$name"
  sum="$( (sha256sum "serve/v0.0.2/$name.tar.gz" 2>/dev/null || shasum -a 256 "serve/v0.0.2/$name.tar.gz") | cut -d ' ' -f 1)"
  echo "$sum  $name.tar.gz" > "serve/v0.0.2/$name.tar.gz.sha256"
  echo '[{"tag_name": "v0.0.2"}]' > serve/releases.json
  python3 -m http.server 8900 --bind 127.0.0.1 --directory serve > web.log 2>&1 &
  web=$!
  for _ in $(seq 40); do curl -fs -o /dev/null http://127.0.0.1:8900/releases.json && break; sleep 0.5; done
  out="$(BAGANG_INSTALL_BASE_URL=http://127.0.0.1:8900 BAGANG_INSTALL_API_URL=http://127.0.0.1:8900/releases.json sh -c "$INSTALL" 2>&1)" || { printf '%s\n' "$out"; fail "install of main"; }
  kill "$web"
  printf '%s\n' "$out"
}
# The README's install command word for word, into out. GitHub allows 60 anonymous requests an hour for each internet address, and macOS runners share theirs. When the list of releases is refused for that, the README's form for a given version runs instead, and the log says so.
install_newest() {
  if out="$(eval "$INSTALL" 2>&1)"; then printf '%s\n' "$out"; return 0; fi
  printf '%s\n' "$out"
  has "$out" "could not read the list of releases" "$1"
  echo "NOTE $1: the list of releases was refused, so the README's form with v0.0.2 runs"
  in_readme '| sh -s -- v0.0.2'
  out="$(curl -fsSL https://raw.githubusercontent.com/quiet-node/bagang/main/install.sh | sh -s -- v0.0.2 2>&1)" || { printf '%s\n' "$out"; fail "$1"; }
  printf '%s\n' "$out"
}
# Runs the restart command that install.sh printed into out.
printed_restart() {
  has "$out" "the server was already running, and keeps the program it started with" "install over a running server"
  restart="$(printf '%s\n' "$out" | sed -n 's/^bagang install:   //p' | head -n 1)"
  echo "\$ $restart"
  eval "$restart"
  sleep 2
}
