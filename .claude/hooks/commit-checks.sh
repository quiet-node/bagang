#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a git commit it runs `cargo fmt --check` and `cargo check --all-targets --locked`, and blocks the commit when either fails.
# The settings set "onFailure": "block", so a crash of this script blocks the command too. The matcher is only a hint, so the script reads the command itself and lets every other command through.
# It places a commit in three plain forms only: `git commit`, `git -C <dir> commit`, and `cd <dir> && git commit` (or `;`). It blocks any other command that commits, because it cannot tell which repository that commit targets.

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
# A backslash before a newline continues the line, as in the shell.
nl=$'\n'
cmd=${cmd//\\$nl/ }

block() {
  echo "Commit blocked: $1" >&2
  exit 2
}
plain="Commit with one of the plain forms the hook can place: \`git commit\`, \`git -C <dir> commit\`, or \`cd <dir> && git commit\`, with one commit per command."

# Each quoted string becomes a token QSTR<n>Q, so a separator, a flag, or a directory change inside a message cannot mislead the reading below. The originals are kept for a quoted directory.
quoted=()
s=$cmd
quoted_re="(\"[^\"]*\"|'[^']*')"
while [[ "$s" =~ $quoted_re ]]; do
  quoted+=("${BASH_REMATCH[0]}")
  s=${s/"${BASH_REMATCH[0]}"/QSTR$((${#quoted[@]} - 1))Q}
done

# A git invocation whose subcommand is commit, after optional global options such as `-C <dir>`, `-c k=v`, and `--no-pager`.
ws='[[:space:]]'
arg='[^[:space:];&|()`]+'
opt="(-C$ws+$arg|-c$ws+$arg|--(git-dir|work-tree|namespace|exec-path)$ws+$arg|--[[:alnum:]-]+(=$arg)?|-[[:alpha:]])"
commit_re="(^|[^[:alnum:]_.-])git($ws+$opt)*$ws+commit([[:space:];&|)\`]|$)"
if ! [[ "$s" =~ $commit_re ]]; then
  flat=${cmd//[\"\']/}
  if [[ "$flat" =~ $commit_re ]]; then
    block "the command names a git commit only inside a quoted string, so the hook cannot tell where it runs. $plain Text that only mentions a commit goes in a file, for example with \`--body-file\`."
  fi
  exit 0
fi
match=${BASH_REMATCH[0]}
before=${s%%"$match"*}
after=${s#*"$match"}
if [[ "$after" =~ $commit_re ]]; then
  block "the command holds more than one commit. $plain"
fi
mover_re="(^|[^[:alnum:]_-])(pushd|popd)([^[:alnum:]_-]|$)|GIT_DIR=|GIT_WORK_TREE=|--git-dir|--work-tree"
if [[ "$s" =~ $mover_re ]]; then
  block "the command uses \`pushd\`, \`popd\`, \`GIT_DIR\`, \`GIT_WORK_TREE\`, \`--git-dir\`, or \`--work-tree\`, which can move the commit to another repository. $plain"
fi

# Joins a directory written in the command onto $dir. Fails for a directory that only the shell can expand.
join_dir() {
  d=$1
  case "$d" in
    QSTR*Q)
      i=${d#QSTR}
      i=${i%Q}
      case "$i" in '' | *[!0-9]*) return 1 ;; esac
      d=${quoted[i]}
      case "$d" in \"*[\$\`]*) return 1 ;; esac
      d=${d:1:${#d}-2}
      ;;
    *QSTR* | *'$'* | *'`'* | '~'[!/]*) return 1 ;;
    '~') d=$HOME ;;
    \~/*) d=$HOME/${d#\~/} ;;
  esac
  case "$d" in
    /*) dir=$d ;;
    *) dir=$dir/$d ;;
  esac
}

# The commit runs in the input cwd, moved by each `cd <dir> &&` or `cd <dir>;` before it, then by each `git -C <dir>`, as git applies them. Any other `cd` blocks.
dir=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
[ -n "$dir" ] || block "the hook input has no cwd, so the repository the commit targets is unknown."
cd_re="(^|[;&|(\`$nl])[[:blank:]]*cd[[:blank:]]+($arg)[[:blank:]]*(&&|;)"
resolved=0
rest=$before
while [[ "$rest" =~ $cd_re ]]; do
  join_dir "${BASH_REMATCH[2]}" || block "the directory in \`cd ${BASH_REMATCH[2]}\` cannot be resolved without running the shell. Commit with a literal directory."
  resolved=$((resolved + 1))
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
cd_word_re="(^|[^[:alnum:]_./-])cd([^[:alnum:]_./-]|$)"
words=0
rest=$s
while [[ "$rest" =~ $cd_word_re ]]; do
  words=$((words + 1))
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
[ "$words" -eq "$resolved" ] || block "the command changes directory in a form the hook does not follow, such as \`cd\` before a newline or \`||\`, or after the commit. $plain"
c_re="-C$ws+($arg)"
rest=$match
while [[ "$rest" =~ $c_re ]]; do
  join_dir "${BASH_REMATCH[1]}" || block "the directory in \`git -C ${BASH_REMATCH[1]}\` cannot be resolved without running the shell. Commit with a literal directory."
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
root=$(git -C "$dir" rev-parse --show-toplevel 2>/dev/null) || block "$dir does not exist or is not in a git repository, so the checks cannot run. Commit from inside the repository."
[ -f "$root/Cargo.toml" ] || exit 0
cd "$root" || exit 1

# The checks below test the working tree, so it must hold what the commit stores. An untracked Rust or Cargo file is never stored; without -a or --all, a tracked one with unstaged changes is stored as staged.
rust_files() {
  while IFS= read -r f; do
    case "$f" in
      (*.rs | Cargo.toml | */Cargo.toml | Cargo.lock | */Cargo.lock) printf ' %s' "$f" ;;
    esac
  done
}
untracked=$(git ls-files --others --exclude-standard | rust_files)
[ -z "$untracked" ] || block "these files in $root are not tracked, so the commit would not store them, but the checks would test them:$untracked. Stage each with \`git add\` or remove it, then commit again."
segment=$after
case "$match" in
  *[\;\&\|\)\`"$nl"]) segment= ;;
esac
segment=${segment%%[;&|)\`"$nl"]*}
all_re="(^|$ws)(--all|-[snvqe]*a[[:alpha:]]*)($ws|$)"
if ! [[ "$segment" =~ $all_re ]]; then
  unstaged=$(git diff --name-only | rust_files)
  [ -z "$unstaged" ] || block "these files in $root have changes that are not staged, so the checks would not test what the commit stores:$unstaged. Stage the files again with \`git add\`, then commit again."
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
