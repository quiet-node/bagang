#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a git commit it runs `cargo fmt --check` and `cargo check --all-targets --locked`, and blocks the commit when either fails.
# The settings set "onFailure": "block", so a crash of this script blocks the command too. The matcher is only a hint, so the script reads the command itself and lets every other command through.

input=$(cat)

if ! command -v jq >/dev/null 2>&1; then
  case "$input" in
    *commit*)
      echo "Commit blocked: the commit hook needs jq to read its input. Install jq, then commit again." >&2
      exit 2
      ;;
  esac
  exit 0
fi

cmd=$(printf '%s' "$input" | jq -r '.tool_input.command // empty') || exit 1

block() {
  echo "Commit blocked: $1" >&2
  exit 2
}

# A git invocation whose subcommand is commit, after optional global options: `git commit`, `git -C dir commit`, `git -c k=v commit`, `git 'commit'`, `sh -c 'git commit'`, `env git commit`, `/usr/bin/git commit`.
ws='[[:space:]]'
arg="(\"[^\"]*\"|'[^']*'|[^[:space:];&|\"']+)"
opt="(-C$ws+$arg|-c$ws+$arg|--(git-dir|work-tree|namespace|exec-path)$ws+$arg|--[[:alnum:]-]+(=$arg)?|-[[:alpha:]])"
commit_re="(^|[^[:alnum:]_.-])git[\"']?($ws+$opt)*$ws+[\"']?commit[\"']?([[:space:];&|)\`]|$)"
if ! [[ "$cmd" =~ $commit_re ]]; then
  exit 0
fi
match=${BASH_REMATCH[0]}
before=${cmd%%"$match"*}
after=${cmd#*"$match"}

# Joins a directory written in the command onto the directory it is relative to. Fails for a directory that only the shell can expand.
join_dir() {
  d=$2
  case "$d" in
    \"*\" | \'*\') d=${d:1:${#d}-2} ;;
  esac
  case "$d" in
    *'$'* | *'`'* | '~'[!/]*) return 1 ;;
    '~') d=$HOME ;;
    \~/*) d=$HOME/${d#\~/} ;;
  esac
  case "$d" in
    /*) dir=$d ;;
    *) dir=$1/$d ;;
  esac
}

# The commit runs in the input cwd, moved by each `cd <dir> &&` or `cd <dir>;` before it, then by each `git -C <dir>`, as git applies them.
dir=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
[ -n "$dir" ] || block "the hook input has no cwd, so the repository the commit targets is unknown."
nl=$'\n'
cd_re="(^|[;&|(\`'\"$nl])$ws*cd$ws+$arg$ws*(&&|;)"
rest=$before
while [[ "$rest" =~ $cd_re ]]; do
  join_dir "$dir" "${BASH_REMATCH[2]}" || block "the directory in \`cd ${BASH_REMATCH[2]}\` cannot be resolved without running the shell. Commit with a literal directory."
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
case "$match" in
  *--git-dir* | *--work-tree*) block "\`--git-dir\` and \`--work-tree\` are not supported by the commit hook. Commit with \`git -C <dir> commit\` instead." ;;
esac
c_re="-C$ws+$arg"
rest=$match
while [[ "$rest" =~ $c_re ]]; do
  join_dir "$dir" "${BASH_REMATCH[1]}" || block "the directory in \`git -C ${BASH_REMATCH[1]}\` cannot be resolved without running the shell. Commit with a literal directory."
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
root=$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null) || block "$dir does not exist or is not in a git repository, so the checks cannot run. Commit from inside the repository."
[ -f "$root/Cargo.toml" ] || exit 0
cd "$root" || exit 1

# Without -a or --all, the commit stores the index, so a Rust or Cargo file with unstaged changes would make the checks below test something other than the commit.
segment=$after
case "$match" in
  *[\;\&\|\)\`]) segment= ;;
esac
segment=${segment%%[;&|]*}
quoted_re="(\"[^\"]*\"|'[^']*')"
while [[ "$segment" =~ $quoted_re ]]; do
  segment=${segment/"${BASH_REMATCH[0]}"/ }
done
all_re="(^|$ws)(--all|-[snvqe]*a[[:alpha:]]*)($ws|$)"
if ! [[ "$segment" =~ $all_re ]]; then
  unstaged=$(git diff --name-only | while IFS= read -r f; do
    case "$f" in
      (*.rs | Cargo.toml | */Cargo.toml | Cargo.lock | */Cargo.lock) printf ' %s' "$f" ;;
    esac
  done)
  if [ -n "$unstaged" ]; then
    block "these files in $root have changes that are not staged, so the checks would not test what the commit stores:$unstaged. Stage the files again with \`git add\`, then commit again."
  fi
fi

fail() {
  block "\`$1\` failed in $root. $2
Last lines of its output:
$(printf '%s\n' "$3" | tail -n 20)"
}

if ! out=$(cargo fmt --check 2>&1); then
  fail "cargo fmt --check" "Run \`cargo fmt\` as its own command, stage the result with \`git add\`, then commit again." "$out"
fi
if ! out=$(cargo check --all-targets --locked 2>&1); then
  fail "cargo check --all-targets --locked" "Fix the errors below, then commit again." "$out"
fi
exit 0
