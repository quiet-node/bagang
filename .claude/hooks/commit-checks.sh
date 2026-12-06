#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a `git commit` it builds the tree that commit will store in a temporary folder, runs `cargo fmt --check` and `cargo check --all-targets --locked` there, and blocks the commit when either fails.
# The settings set "onFailure": "block", so a crash of this script blocks the command too. The matcher is only a hint, so the script reads the command itself and lets every other command through.
# It places a commit in three plain forms only: `git commit`, `git -C <dir> commit`, and `cd <dir> && git commit` (or `;`). It refuses a `git commit` it cannot place, and one whose stored tree it cannot build: a commit that names paths, or uses `-i`, `-o`, `-p`, `--interactive`, or `--pathspec-from-file`.
# Other commands that create a commit (merge, cherry-pick, revert, pull, am, rebase) are not checked. The hook guards against an honest mistake, not against a command written to evade it; the CI check is the gate that binds.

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
mover_re="(^|[^[:alnum:]_-])(pushd|popd)([^[:alnum:]_-]|$)|GIT_DIR=|GIT_WORK_TREE=|GIT_INDEX_FILE=|--git-dir|--work-tree"
if [[ "$s" =~ $mover_re ]]; then
  block "the command uses \`pushd\`, \`popd\`, \`GIT_DIR\`, \`GIT_WORK_TREE\`, \`GIT_INDEX_FILE\`, \`--git-dir\`, or \`--work-tree\`, which can move the commit to another repository or index. $plain"
fi
# A subshell, written with ( or a backtick, can undo a `cd` before the commit runs.
case "$before$match" in
  *[\(\`]*) block "the command opens a subshell before the commit, which can undo a directory change. $plain" ;;
esac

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

# The commit runs in the input cwd, moved by each `cd <dir> &&` or `cd <dir>;` before it that starts the command, a line, or follows `;` or an earlier such `cd`, then by each `git -C <dir>`, as git applies them. Any other `cd` blocks, including one after `|`, `||`, or `&&`, which may not run in the shell that commits.
dir=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
[ -n "$dir" ] || block "the hook input has no cwd, so the repository the commit targets is unknown."
cd_re="(^|;|$nl)[[:blank:]]*cd[[:blank:]]+($arg)[[:blank:]]*(&&|;)"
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

# The words after `commit`, up to the end of that command. Any word that is not an option or an option's value blocks, since it names paths. A redirection and its target are not words of the commit.
segment=$after
case "$match" in
  *[\;\&\|\)\`"$nl"]) segment= ;;
esac
segment=${segment%%[;&|)\`"$nl"]*}
cannot="the commit names paths, or uses an option that stores a tree other than the index (or, with -a, the tracked files as they are in the working tree), so the hook cannot build the tree the commit stores. Stage what the commit should hold with \`git add\`, then commit without paths, \`--\`, \`-i\`, \`-o\`, \`-p\`, \`--interactive\`, or \`--pathspec-from-file\`. $plain"
long_values=" --message --file --reedit-message --reuse-message --author --date --fixup --squash --template --trailer --cleanup --unified --inter-hunk-context "
long_flags=" --all --signoff --no-signoff --amend --no-verify --verify --quiet --verbose --reset-author --allow-empty --allow-empty-message --edit --no-edit --status --no-status --gpg-sign --no-gpg-sign --dry-run --untracked-files --no-post-rewrite --post-rewrite --short --branch --porcelain --long --null "
redirect_re="^[0-9]*(<<<|<<-?|>>|<|>)"
all=0
value=0
set -f
for w in $segment; do
  if [ "$value" -eq 1 ]; then
    value=0
    continue
  fi
  if [[ "$w" =~ $redirect_re ]]; then
    [ "$w" != "${BASH_REMATCH[0]}" ] || value=1
    continue
  fi
  case "$w" in
    \#*) break ;;
    --*=*)
      case "$long_values--gpg-sign --untracked-files " in *" ${w%%=*} "*) ;; *) block "$cannot" ;; esac
      ;;
    --*)
      case "$long_values" in *" $w "*)
        value=1
        continue
        ;;
      esac
      case "$long_flags" in *" $w "*) ;; *) block "$cannot" ;; esac
      [ "$w" != --all ] || all=1
      ;;
    -?*)
      # A bundle of short options, such as -am. After m, F, c, C, t, or U, the rest of the word, or else the next word, is its value; after S or u, the rest of the word is.
      flags=${w#-}
      while [ -n "$flags" ]; do
        c=${flags:0:1}
        flags=${flags:1}
        case "$c" in
          a) all=1 ;;
          [snvqez]) ;;
          [mFcCtU])
            [ -n "$flags" ] || value=1
            break
            ;;
          [Su]) break ;;
          *) block "$cannot" ;;
        esac
      done
      ;;
    *) block "$cannot" ;;
  esac
done
set +f

# The checks run on the tree the commit stores, exported from a copy of the index, so the real index and the working tree are never touched. With -a, the tracked files are first added to the copy from the working tree, as `git commit -a` does.
index=$(git rev-parse --git-path index) || exit 1
case "$index" in /*) ;; *) index=$root/$index ;; esac
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
trap 'block "the hook was interrupted."' HUP INT TERM
tmp=$(cd "$tmp" && pwd -P) || exit 1
tree=$tmp/tree
if [ -f "$index" ]; then
  cp "$index" "$tmp/index" || exit 1
fi
if [ "$all" -eq 1 ]; then
  GIT_INDEX_FILE=$tmp/index git add -u || block "\`git add -u\` on a copy of the index failed, so the hook cannot build the tree the commit stores."
fi
GIT_INDEX_FILE=$tmp/index git checkout-index -a --prefix="$tree/" || block "\`git checkout-index\` failed, so the hook cannot build the tree the commit stores."
cd "$tree" || exit 1
export CARGO_TARGET_DIR=$root/target

# Paths in the output name the repository, not the temporary folder.
fail() {
  block "\`$1\` failed on the tree the commit stores, in $root. $2
Last lines of its output:
$(printf '%s\n' "${3//"$tree"/$root}" | tail -n 20)"
}

if ! out=$(cargo fmt --check 2>&1); then
  fail "cargo fmt --check" "Run \`cargo fmt\` as its own command, stage the result with \`git add\`, then commit again. If the output says a file does not exist, the commit does not store it: stage it with \`git add\`." "$out"
fi
if ! out=$(cargo check --all-targets --locked 2>&1); then
  fail "cargo check --all-targets --locked" "Fix the errors below, stage the fix with \`git add\`, then commit again." "$out"
fi
exit 0
