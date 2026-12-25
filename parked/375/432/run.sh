#!/bin/bash
# Plays the history files. Usage: bash run.sh        counts only
#                                 bash run.sh all    every total under every rule
# MODEL is the folder model/ of the branch parked/375-model.
H="$(cd "$(dirname "$0")" && pwd)"; cd "${MODEL:?}" || exit 1
export PYTHONDONTWRITEBYTECODE=1 FOLLOW=1 SWAP=3 ALL=1 PENDING=0 CHANGE=1 REFUSE=2 RETURN=2 FOUND=1 ONCE=2 WORD1=1 OWNEND=0 MAXREP=9 COUNT=1
for f in fixed pair limits; do echo "== $f: all rules, up to the first correction"; JOIN=2 python3 rules.py "$H/$f.txt" $1; done
for f in fixed limits; do echo "== $f: every total under rule 3, corrections too"; JOIN=3 python3 playfile.py "$H/$f.txt"; done
