#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a `git commit` it builds the tree that commit will store in a temporary folder, runs `cargo fmt --check` and `cargo check --all-targets --locked` there, and blocks the commit when either fails.
# The settings set "onFailure": "block", so a crash of this script blocks the command too. The matcher is only a hint, so the script reads the command itself and lets every other command through.
# It places a commit in three plain forms only: `git commit`, `git -C <dir> commit`, and `cd <dir> && git commit` (or `;`), with nothing else before the commit in the same command, since a command there would run after the checks. It refuses a `git commit` it cannot place, and one whose stored tree it cannot build: a commit that names paths, or uses `-i`, `-o`, `-p`, `--interactive`, or `--pathspec-from-file`.
# Other commands that create a commit (merge, cherry-pick, revert, pull, am, rebase) are not checked. The hook guards against an honest mistake, not against a command written to evade it; the CI check is the gate that binds.

input=$(cat)
# Bash 5.2 replaces an & in the replacement of ${var//pattern/replacement} with the match unless this is off. Older versions lack the option.
shopt -u patsub_replacement 2>/dev/null
# String operations work byte by byte: under a multibyte locale, bash 3.2 counts characters from the start of the string at every step.
export LC_ALL=C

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
nl=$'\n'

block() {
  echo "Commit blocked: $1" >&2
  exit 2
}
plain="Commit with one of the plain forms the hook can place: \`git commit\`, \`git -C <dir> commit\`, or \`cd <dir> && git commit\`, with one commit per command."

# Reads the command as the shell splits it, so a separator, a flag, or a directory change inside a message cannot mislead the reading below. Each quoted string, and each character escaped with a backslash, becomes a token QSTR<n>Q; the originals are kept for a quoted directory. A backslash before a newline continues the line. A comment is dropped. The body of a here-document whose delimiter is quoted is dropped and its operator becomes <<QHDQ; such a body is not expanded by the shell, so it runs nothing.
sq="'"
plain_re="^[^\"$sq\\\\#<$nl]+"
dq_re="^\"([^\"\\\\]|\\\\.)*\""
sq_re="^${sq}[^${sq}]*${sq}"
hd_re="^<<(-?)[[:blank:]]*($sq([[:alnum:]_.-]+)$sq|\"([[:alnum:]_.-]+)\"|\\\\([[:alnum:]_.-]+))"
quoted=()
bodies=()
stripped=0
s=
r=$cmd
while [ -n "$r" ]; do
  if [[ "$r" =~ $plain_re ]] || [[ "$r" =~ $sq_re ]] || [[ "$r" =~ $dq_re ]]; then
    m=${BASH_REMATCH[0]}
    r=${r:${#m}}
    case "$m" in
      [\"\']*)
        quoted+=("$m")
        s+="QSTR$((${#quoted[@]} - 1))Q"
        ;;
      *) s+=$m ;;
    esac
    continue
  fi
  c=${r:0:1}
  r=${r:1}
  case "$c" in
    \\)
      e=${r:0:1}
      r=${r:1}
      if [ "$e" = "$nl" ]; then
        s+=" "
      elif [ -n "$e" ]; then
        if [ "$e" = "$sq" ]; then quoted+=("\"$e\""); else quoted+=("$sq$e$sq"); fi
        s+="QSTR$((${#quoted[@]} - 1))Q"
      fi
      ;;
    '#')
      case "${s: -1}" in
        '' | [[:space:]\;\&\|\(\)\<\>])
          r=${r#"${r%%"$nl"*}"}
          ;;
        *) s+=$c ;;
      esac
      ;;
    '<')
      if [ "${r:0:2}" = "<<" ]; then
        s+="<<<"
        r=${r:2}
      elif [[ "<$r" =~ $hd_re ]]; then
        # A body entry is 1 or 0, for <<- or <<, then the delimiter.
        bodies+=("${#BASH_REMATCH[1]}${BASH_REMATCH[3]}${BASH_REMATCH[4]}${BASH_REMATCH[5]}")
        r=${r:${#BASH_REMATCH[0]}-1}
        s+="<<QHDQ"
        stripped=$((stripped + 1))
      else
        s+=$c
      fi
      ;;
    "$nl")
      s+=$c
      # Each pending here-document body ends at a line that holds only its delimiter, after leading tabs for <<-, or at the end of the command.
      for b in ${bodies[@]+"${bodies[@]}"}; do
        while [ -n "$r" ]; do
          line=${r%%"$nl"*}
          r=${r:${#line}}
          r=${r#"$nl"}
          if [ "${b:0:1}" = 1 ]; then
            while [ "${line:0:1}" = $'\t' ]; do line=${line:1}; done
          fi
          [ "$line" != "${b:1}" ] || break
        done
      done
      bodies=()
      ;;
    *) s+=$c ;;
  esac
done

# A git invocation whose subcommand is commit, after optional global options such as `-C <dir>`, `-c k=v`, and `--no-pager`.
ws='[[:space:]]'
arg='[^[:space:];&|()`]+'
opt="(-C$ws+$arg|-c$ws+$arg|--(git-dir|work-tree|namespace|exec-path)$ws+$arg|--[[:alnum:]-]+(=$arg)?|-[[:alpha:]])"
commit_re="(^|[^[:alnum:]_.-])git($ws+$opt)*$ws+commit([[:space:];&|)\`]|$)"
if ! [[ "$s" =~ $commit_re ]]; then
  flat=${cmd//\\$nl/ }
  flat=$(printf '%s' "$flat" | tr -d "\"'")
  if [[ "$flat" =~ $commit_re ]]; then
    block "the command names a git commit only inside a quoted string, so the hook cannot tell where it runs. $plain Text that only mentions a commit goes in a file, for example with \`--body-file\`."
  fi
  exit 0
fi
match=${BASH_REMATCH[0]}
before=${s%%"$match"*}
after=${s#*"$match"}
# The character the match starts with, when it is not git itself, belongs to the text before the commit.
lead=${match%%git*}
before=$before$lead
if [[ "$after" =~ $commit_re ]]; then
  block "the command holds more than one commit. $plain"
fi
mover_re="(^|[^[:alnum:]_-])(pushd|popd)([^[:alnum:]_-]|$)|GIT_DIR=|GIT_WORK_TREE=|GIT_INDEX_FILE=|--git-dir|--work-tree"
if [[ "$s" =~ $mover_re ]]; then
  block "the command uses \`pushd\`, \`popd\`, \`GIT_DIR\`, \`GIT_WORK_TREE\`, \`GIT_INDEX_FILE\`, \`--git-dir\`, or \`--work-tree\`, which can move the commit to another repository or index. $plain"
fi
# A subshell, written with ( or a backtick, can undo a `cd` before the commit runs.
case "$before" in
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

# The commit runs in the input cwd, moved by each `cd <dir> &&` or `cd <dir>;` that starts the command or follows an earlier such `cd`, then by each `git -C <dir>`, as git applies them. Any other `cd` blocks, including one after `|`, `||`, or `&&`, which may not run in the shell that commits.
dir=$(printf '%s' "$input" | jq -r '.cwd // empty') || exit 1
[ -n "$dir" ] || block "the hook input has no cwd, so the repository the commit targets is unknown."
cd_re="^[[:space:]]*cd[[:blank:]]+($arg)[[:blank:]]*(&&|;)"
resolved=0
lead_text=$before
while [[ "$lead_text" =~ $cd_re ]]; do
  join_dir "${BASH_REMATCH[1]}" || block "the directory in \`cd ${BASH_REMATCH[1]}\` cannot be resolved without running the shell. Commit with a literal directory."
  resolved=$((resolved + 1))
  lead_text=${lead_text:${#BASH_REMATCH[0]}}
done
cd_word_re="(^|[^[:alnum:]_./-])cd([^[:alnum:]_./-]|$)"
words=0
rest=$s
while [[ "$rest" =~ $cd_word_re ]]; do
  words=$((words + 1))
  rest=${rest#*"${BASH_REMATCH[0]}"}
done
[ "$words" -eq "$resolved" ] || block "the command changes directory in a form the hook does not follow, such as \`cd\` before a newline or \`||\`, or after the commit. $plain"
# The hook runs before the whole command, so any other command before the commit would run after the checks and before git stores the tree.
[[ "$lead_text" =~ ^[[:space:]]*$ ]] || block "the command runs other text before the commit, which would run after the hook checked the tree and before git stores it. Run \`git add\`, \`cargo fmt\`, or anything else as its own command first, then commit. $plain"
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
# The hook reads past a here-document body only when the commit itself reads it, so a body that another command runs is never skipped unread.
others=${segment//<<QHDQ/}
[ $(((${#segment} - ${#others}) / 6)) -eq "$stripped" ] || block "the command holds a here-document that the commit does not read, and the hook does not read its body. Run that command on its own. $plain"
# The shell expands a here-document whose delimiter is not quoted, so a command in its body would run before git stores the tree.
case "${others//<<</}" in
  *'<<'*) block "the commit reads a here-document whose delimiter is not quoted, so the shell expands its body before git runs. Quote the delimiter, as in <<'EOF', or write the message to a file and commit with \`-F <file>\`." ;;
esac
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
# A target folder of its own, so the build of the exported tree never stands in for a build of the working tree.
export CARGO_TARGET_DIR=$root/target/commit-checks

# Paths in the output name the repository, not the temporary folder.
fail() {
  last=$(printf '%s\n' "$3" | tail -n 20)
  block "\`$1\` failed on the tree the commit stores, in $root. $2
Last lines of its output:
${last//"$tree"/$root}"
}

if ! out=$(cargo fmt --check 2>&1); then
  fail "cargo fmt --check" "Run \`cargo fmt\` as its own command, stage the result with \`git add\`, then commit again. If the output says a file does not exist, the commit does not store it: stage it with \`git add\`." "$out"
fi
if ! out=$(cargo check --all-targets --locked 2>&1); then
  fail "cargo check --all-targets --locked" "Fix the errors below, stage the fix with \`git add\`, then commit again." "$out"
fi
exit 0
