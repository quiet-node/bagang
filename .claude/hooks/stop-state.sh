#!/usr/bin/env bash
# Prints one hash of everything the stop checks read, for the crate in the current folder, which is the root of its worktree. The stop hook skips the checks when this is the hash of their last pass.
# Its arguments are the test filters of the hook. It ends with an error that says why when it cannot read an input or does not cover one, and the hook then runs the checks. Run it by hand from that root to read the reason.
# In the hash: the arguments, both scripts of the stop hook, the environment, the versions that cargo, rustc, clippy and cc report, and the path, content and executable bit of every file in the worktree except those in .git and target.
# Not in the hash: downloaded crates, files outside the worktree that the code or a test reads, git's own data, the clock, and a program that changes and still reports the same version.
set -euo pipefail

hooks=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$PWD

not_covered() {
  echo "$1" >&2
  exit 1
}

# A variable of this kind names a program, or flags that can name a file, and the hash does not read what it names.
for v in $(compgen -e); do
  case $v in
    CARGO | RUSTC | RUSTC_* | RUSTDOC | *FLAGS* | CARGO_BUILD_RUSTC* | CARGO_BUILD_RUSTDOC* | CARGO_BUILD_TARGET | CARGO_TARGET_*_LINKER | CARGO_TARGET_*_RUNNER | CLIPPY_CONF_DIR | CC | CC_* | *_CC | CXX | CXX_* | *_CXX | AR | AR_* | *_AR | LD_* | DYLD_*) not_covered "the variable $v is set" ;;
  esac
done

# A cargo configuration can name programs, flags and folders, so there is none that the hash covers. cargo reads it from its own folder, from the root and from every parent folder. clippy reads the settings of a parent folder only when the root has none.
[ -n "${CARGO_HOME:-}${HOME:-}" ] || not_covered "neither CARGO_HOME nor HOME is set"
cargo_home=${CARGO_HOME:-$HOME/.cargo}
for f in "$cargo_home/config" "$cargo_home/config.toml" .cargo/config .cargo/config.toml; do
  [ ! -e "$f" ] || not_covered "$f is a cargo configuration"
done
names=(.cargo/config .cargo/config.toml)
[ -e clippy.toml ] || [ -e .clippy.toml ] || names+=(clippy.toml .clippy.toml)
folder=$root
while [ -n "$folder" ]; do
  folder=${folder%/*}
  for f in "${names[@]}"; do
    [ ! -e "$folder/$f" ] || not_covered "$folder/$f is outside the worktree"
  done
done

# walk <find actions>: every entry of the worktree except .git and target, which hold git's data and what cargo writes.
walk() {
  find . \( -path ./.git -o -path ./target \) -prune -o "$@"
}
# sorted <find tests>: the entries that pass them, in one fixed order.
sorted() {
  walk "$@" -print0 | LC_ALL=C sort -z
}

# Each list is taken by itself first, so that an error of find or git ends the script.
special=$(walk ! -type f ! -type d -print)
[ -z "$special" ] || not_covered "the worktree holds a link or another special file: $special"
inner=$(walk -name .git -print)
[ -z "$inner" ] || not_covered "the worktree holds another repository: $inner"
built=$(git -c core.fsmonitor=false ls-files -- target)
[ -z "$built" ] || not_covered "git tracks files under target"

# Every package and source file that is not downloaded must be in the worktree. --filter-platform keeps cargo from asking for the crates of other systems, which it has not downloaded.
host=$(rustc -vV | sed -n 's/^host: //p')
cargo metadata --format-version 1 --locked --offline --filter-platform "$host" |
  jq -e --arg root "$root" '.workspace_root == $root and ([.packages[] | select(.source == null) | .manifest_path, .targets[].src_path] | all(startswith($root + "/") and (contains("/../") | not) and (startswith($root + "/target/") | not)))' >/dev/null ||
  not_covered "cargo cannot describe the crate, or it uses a file outside the worktree or under target"

# git hash-object writes nothing without -w, and --no-filters keeps it from starting a program that the settings of the repository name.
{
  printf '%s\0' "$@"
  env -0 | LC_ALL=C sort -z
  cargo -vV
  rustc -vV
  cargo clippy -V
  cc --version
  git hash-object --no-filters -- "$hooks/stop-checks.sh" "$hooks/stop-state.sh"
  sorted
  sorted -type f | xargs -0 git hash-object --no-filters --
  sorted -type f -perm -u+x
} | git hash-object --stdin
