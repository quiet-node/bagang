#!/usr/bin/env bash
# Prints one hash of what the stop checks read, for the crate in the current folder, the root of its worktree. Its arguments are the test filters. On an input that it cannot read or does not cover it ends with the reason, and the stop hook runs the checks.
# In the hash: the arguments, the variables, the versions that cargo, rustc, clippy and cc report, both scripts of the stop hook, and the kind, write and execute bit and content of every entry of the worktree except .git and target.
# Not in the hash: downloaded crates, files outside the worktree that the code or a test reads, git's own data, the clock, and a program that changes and still reports the same version.
set -euo pipefail

hooks=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$PWD

not_covered() { echo "$1" >&2; exit 1; }

# A variable can name a program, a file or flags that the build reads, so a name must be on this list of names that it reads none of these from. The values are in the hash.
while IFS= read -r -d '' entry; do
  case ${entry%%=*} in
    HOME | USER | LOGNAME | PATH | SHELL | PWD | OLDPWD | SHLVL | _ | TMPDIR | LANG | LANGUAGE | LC_* | TERM | TERM_PROGRAM | TERM_PROGRAM_VERSION | COLORTERM | COLUMNS | LINES | TMUX | TMUX_PANE) ;;
    SSH_* | XDG_* | DBUS_SESSION_BUS_ADDRESS | INVOCATION_ID | JOURNAL_STREAM | DEBUGINFOD_URLS | BROWSER | GIT_EDITOR | COREPACK_ENABLE_AUTO_PIN | NoDefaultCurrentDirectoryInExePath | AI_AGENT | CLAUDECODE | CLAUDE_*) ;;
    CARGO_HOME | CARGO_TARGET_DIR | CARGO_INCREMENTAL | CARGO_TERM_* | RUSTUP_HOME | RUSTUP_TOOLCHAIN | BAGANG_*) ;;
    *) not_covered "the variable ${entry%%=*} is not on the list of the variables that a skip allows" ;;
  esac
done < <(env -0)

# A cargo configuration can name programs and flags, so the hash covers none. clippy reads the settings of a parent folder only when the root has none.
[ -n "${CARGO_HOME:-}${HOME:-}" ] || not_covered "neither CARGO_HOME nor HOME is set"
cargo_home=${CARGO_HOME:-$HOME/.cargo}
for f in "$cargo_home/config" "$cargo_home/config.toml" .cargo/config .cargo/config.toml; do
  [ ! -e "$f" ] || not_covered "$f is a cargo configuration"
done
names=(.cargo/config .cargo/config.toml)
[ -f clippy.toml ] || [ -f .clippy.toml ] || names+=(clippy.toml .clippy.toml)
folder=$root
while [ -n "$folder" ]; do
  folder=${folder%/*}
  for f in "${names[@]}"; do
    [ ! -e "$folder/$f" ] || not_covered "$folder/$f is outside the worktree"
  done
done

walk() { find . \( -path ./.git -o -path ./target \) -prune -o "$@"; }
sorted() { walk "$@" -print0 | LC_ALL=C sort -z; }

# Each of these is taken by itself first, so that an error of find or git ends the script.
special=$(walk ! -type f ! -type d -print)
[ -z "$special" ] || not_covered "the worktree holds a link or another special file: $special"
inner=$(walk -name .git -print)
[ -z "$inner" ] || not_covered "the worktree holds another repository: $inner"
built=$(git -c core.fsmonitor=false ls-files -- target)
[ -z "$built" ] || not_covered "git tracks files under target"

# Every package that cargo builds on this host and that is not downloaded, with its sources, must be in the worktree.
host=$(rustc -vV | sed -n 's/^host: //p')
cargo metadata --format-version 1 --locked --offline --filter-platform "$host" |
  jq -e --arg root "$root" '.workspace_root == $root and ([.packages[] | select(.source == null) | .manifest_path, .targets[].src_path] | all(startswith($root + "/") and (contains("/../") | not) and (startswith($root + "/target/") | not)))' >/dev/null ||
  not_covered "cargo cannot describe the crate, or it builds a file outside the worktree or under target"

# git hash-object writes nothing without -w, and --no-filters starts no program that the settings of the repository name. An empty entry ends each list.
{
  printf '%s\0' "$@" ''
  env -0 | LC_ALL=C sort -z
  printf '\0'
  cargo -vV
  rustc -vV
  cargo clippy -V
  cc --version
  git hash-object --no-filters -- "$hooks/stop-checks.sh" "$hooks/stop-state.sh"
  for is in "-type d" "-type f" "-perm -u+w" "-perm -u+x"; do
    # shellcheck disable=SC2086 # $is holds a test of find and its value.
    sorted $is
    printf '\0'
  done
  sorted -type f | xargs -0 git hash-object --no-filters --
} | git hash-object --stdin
