#!/usr/bin/env bash
# PreToolUse hook for Bash (ADR-0021 decision 3): before a `git commit` it builds the tree that commit will store in a temporary folder, runs `cargo fmt --check` and `cargo check --all-targets --locked` there, and blocks the commit when either fails. The second is skipped when everything that differs from `HEAD` is text that no Rust or TOML file names.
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

# Every check below needs the word commit in the command, once line continuations, backslashes, and quotes are gone, so a command without it is let through before the costlier reading.
case "$(printf '%s' "$cmd" | tr -d "\\\\\"'$nl")" in
  *commit*) ;;
  *) exit 0 ;;
esac

# Reads the command as the shell splits it, so a separator, a flag, or a directory change inside a message cannot mislead the reading below. Each quoted string, and each character escaped with a backslash, becomes a token QSTR<n>Q; the originals are kept for a quoted directory. A backslash before a newline is removed, joining the two lines, as the shell does outside single quotes. A comment is dropped. The body of a here-document whose delimiter is quoted is dropped and its operator becomes <<QHDQ; such a body is not expanded by the shell, so it runs nothing.
# The reading moves a position through the command and matches each pattern against a short window from that position, widened only while a token may run past it, so its cost grows with the length of the command, not its square.
sq="'"
plain_re="^[^\"$sq\\\\#<$nl]+"
dq_re="^\"([^\"\\\\]|\\\\.)*\""
sq_re="^${sq}[^${sq}]*${sq}"
hd_re="^<<(-?)[[:blank:]]*($sq([[:alnum:]_.-]+)$sq|\"([[:alnum:]_.-]+)\"|\\\\([[:alnum:]_.-]+))"
hd_open_re="^<<-?[[:blank:]]*([$sq\"\\\\]?[[:alnum:]_.-]*)$"
window=128
len=${#cmd}
pos=0
base=0
buf=${cmd:0:4096}
quoted=()
nq=0
bodies=()
stripped=0
parts=()
np=0
last=

add() {
  parts[np]=$1
  np=$((np + 1))
  last=${1: -1}
}

add_quoted() {
  quoted[nq]=$1
  add "QSTR${nq}Q"
  nq=$((nq + 1))
}

# Sets got to $2 bytes of the command from position $1. Bash 3.2 measures the whole string for each substring, so short reads come from a 4 KB slice that moves forward with the position.
take() {
  if [ "$1" -lt "$base" ] || { [ $(($1 + $2)) -gt $((base + 4096)) ] && [ $((base + 4096)) -lt "$len" ]; }; then
    if [ "$2" -gt 2048 ]; then
      got=${cmd:$1:$2}
      return
    fi
    base=$1
    buf=${cmd:base:4096}
  fi
  got=${buf:$1-base:$2}
}

# Matches $1 at pos, widening the window while the window ends inside the token, and sets m. With $2, a match that fills a cut window, or no match where the window is a prefix that $2 matches, widens it; without $2, a quoted string with no closing quote in a cut window does.
match_at() {
  local w=$window win
  while :; do
    take "$pos" "$w"
    win=$got
    if [[ "$win" =~ $1 ]]; then
      m=${BASH_REMATCH[0]}
      [ $((pos + w)) -lt "$len" ] && [ -n "$2" ] && [ "${#m}" -eq "${#win}" ] || return 0
    elif [ $((pos + w)) -ge "$len" ]; then
      return 1
    elif [ -n "$2" ] && ! [[ "$win" =~ $2 ]]; then
      return 1
    fi
    w=$((w * 2))
  done
}

# Sets eol to the position of the next newline at or after pos, or to len when there is none.
next_nl() {
  local w=$window win
  while :; do
    take "$pos" "$w"
    win=$got
    case "$win" in
      *"$nl"*)
        win=${win%%"$nl"*}
        eol=$((pos + ${#win}))
        return
        ;;
    esac
    if [ $((pos + w)) -ge "$len" ]; then
      eol=$len
      return
    fi
    w=$((w * 2))
  done
}

while [ "$pos" -lt "$len" ]; do
  take "$pos" 1
  c=$got
  case "$c" in
    "$sq" | \")
      if [ "$c" = "$sq" ]; then re=$sq_re; else re=$dq_re; fi
      if match_at "$re"; then
        add_quoted "$m"
        pos=$((pos + ${#m}))
        continue
      fi
      ;;
    \\ | '#' | '<' | "$nl") ;;
    *)
      take "$pos" "$window"
      [[ "$got" =~ $plain_re ]]
      m=${BASH_REMATCH[0]}
      add "$m"
      pos=$((pos + ${#m}))
      continue
      ;;
  esac
  pos=$((pos + 1))
  case "$c" in
    \\)
      take "$pos" 1
      e=$got
      pos=$((pos + 1))
      if [ "$e" != "$nl" ] && [ -n "$e" ]; then
        if [ "$e" = "$sq" ]; then add_quoted "\"$e\""; else add_quoted "$sq$e$sq"; fi
      fi
      ;;
    '#')
      case "$last" in
        '' | [[:space:]\;\&\|\(\)\<\>])
          next_nl
          pos=$eol
          ;;
        *) add "$c" ;;
      esac
      ;;
    '<')
      take "$pos" 2
      if [ "$got" = "<<" ]; then
        add "<<<"
        pos=$((pos + 2))
      else
        pos=$((pos - 1))
        if match_at "$hd_re" "$hd_open_re"; then
          # A body entry is 1 or 0, for <<- or <<, then the delimiter.
          bodies+=("${#BASH_REMATCH[1]}${BASH_REMATCH[3]}${BASH_REMATCH[4]}${BASH_REMATCH[5]}")
          pos=$((pos + ${#m}))
          add "<<QHDQ"
          stripped=$((stripped + 1))
        else
          pos=$((pos + 1))
          add "$c"
        fi
      fi
      ;;
    "$nl")
      add "$c"
      # Each pending here-document body ends at a line that holds only its delimiter, after leading tabs for <<-, or at the end of the command.
      for b in ${bodies[@]+"${bodies[@]}"}; do
        while [ "$pos" -lt "$len" ]; do
          next_nl
          take "$pos" $((eol - pos))
          line=$got
          pos=$((eol + 1))
          if [ "${b:0:1}" = 1 ]; then
            while [ "${line:0:1}" = $'\t' ]; do line=${line:1}; done
          fi
          [ "$line" != "${b:1}" ] || break
        done
      done
      bodies=()
      ;;
    *) add "$c" ;;
  esac
done
s=
[ "$np" -eq 0 ] || printf -v s '%s' "${parts[@]}"

# A git invocation whose subcommand is commit, after optional global options such as `-C <dir>`, `-c k=v`, and `--no-pager`.
ws='[[:space:]]'
arg='[^[:space:];&|()`]+'
opt="(-C$ws+$arg|-c$ws+$arg|--(git-dir|work-tree|namespace|exec-path)$ws+$arg|--[[:alnum:]-]+(=$arg)?|-[[:alpha:]])"
commit_re="(^|[^[:alnum:]_.-])git($ws+$opt)*$ws+commit([[:space:];&|)\`]|$)"
if ! [[ "$s" =~ $commit_re ]]; then
  # Joins each backslash-newline and drops quotes in one external pass, since a bash pattern substitution over the whole command is slow on bash 3.2.
  flat=$(printf '%s\n' "$cmd" | awk '{ if (sub(/\\$/, "")) printf "%s", $0; else print }' | tr -d "\"'")
  if [[ "$flat" =~ $commit_re ]]; then
    block "the command names a git commit only inside a quoted string, so the hook cannot tell where it runs. $plain Text that only mentions a commit goes in a file, for example with \`--body-file\`."
  fi
  exit 0
fi
match=${BASH_REMATCH[0]}
before=${s%%"$match"*}
# Slices by position, since ${s#*"$match"} takes time in the square of the length on bash 3.2.
after=${s:${#before}+${#match}}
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
  pre=${rest%%"${BASH_REMATCH[0]}"*}
  rest=${rest:${#pre}+${#BASH_REMATCH[0]}}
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
# The removals run in sed: a bash pattern substitution with many matches is slow on bash 3.2. The segment holds no newline.
others=$(printf '%s' "$segment" | sed 's/<<QHDQ//g')
[ $(((${#segment} - ${#others}) / 6)) -eq "$stripped" ] || block "the command holds a here-document that the commit does not read, and the hook does not read its body. Run that command on its own. $plain"
# The shell expands a here-document whose delimiter is not quoted, so a command in its body would run before git stores the tree.
case "$(printf '%s' "$others" | sed 's/<<<//g')" in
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
# Succeeds only when everything that differs from HEAD is text that no Rust or TOML file names, so the tree compiles as HEAD's does. A change that cannot be listed or placed is not one, and without a HEAD it cannot be listed.
only_text() {
  local changed path name
  # A renamed file is listed under both names, and an unusual name is quoted, so it matches no pattern below.
  changed=$(GIT_INDEX_FILE=$tmp/index git -C "$root" -c core.quotePath=true diff --cached --no-renames --ignore-submodules=none --name-only HEAD) || return 1
  [ -n "$changed" ] || return 1
  while IFS= read -r path; do
    case "$path" in
      docs/* | .github/* | .claude/* | LICENSE) ;;
      */*) return 1 ;;
      *.md) ;;
      *) return 1 ;;
    esac
    # Only these kinds are plain text; anything else, such as a `.gitattributes`, can change what is compiled.
    case "$path" in
      *.md | *.yml | *.yaml | *.sh | *.py | *.json | *.txt | LICENSE) ;;
      *) return 1 ;;
    esac
    # A file whose name a Rust or TOML file holds may be compiled, so it builds. A file reached only through a symbolic link, a name put together from pieces or another text file is not found; CI compiles every pull request.
    name=${path##*/}
    grep -rqF --include='*.rs' --include='*.toml' -e "$name" "$tree"
    [ $? -eq 1 ] || return 1
  done <<<"$changed"
}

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
if only_text; then
  exit 0
fi
if ! out=$(cargo check --all-targets --locked 2>&1); then
  fail "cargo check --all-targets --locked" "Fix the errors below, stage the fix with \`git add\`, then commit again." "$out"
fi
exit 0
