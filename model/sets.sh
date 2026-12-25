#!/usr/bin/env bash
# One part of the long runs: up to four sets side by side on one runner. usage: sets.sh <part> <seconds>
# go <name> <seed> <length> <settings>; every set ends with its counts, and the last lines say each set's verdict.
set -uo pipefail
S=$2; pids=(); names=()
start() { local n=$1; shift; names+=("$n"); env "$@" > "out_$n.txt" 2>&1 & pids+=($!); }
go() { local n=$1 seed=$2 len=$3; shift 3; start "$n" "$@" python3 run4.py rnd "$seed" "$S" "$len"; }
A="MAXREP=0 ONCE=0 WORD1=0"; B="MAXREP=1 TWICE=1"; C="MAXREP=9 NOCORR=1"
case $1 in
  none)    go none1 9421 14 $A; go none2 9422 14 $A; go none3 9423 12 MAXREP=0 SLIM=1; go none4 9424 12 MAXREP=0 SLIM=1 ;;
  one)     go one1 9431 14 $B; go one2 9432 14 $B; go one3 9433 12 $B; go one4 9434 11 $B ;;
  many)    go many1 9441 14 $C; go many2 9442 12 $C; go many_right 9443 14 $C RIGHT=1 WORD1=0; go many_back 9444 14 $C RIGHT=1 RETURN=2 ;;
  fixed)   go short1 9451 14 MAXREP=0 SHORT=1; go short2 9452 12 MAXREP=0 SHORT=1
           start set env MAXREP=9 RETURN=2 PINS=pins.jsonl python3 run4.py set set_new.txt
           start fault_twelfth env MAXREP=9 RETURN=2 PINS=pins.jsonl python3 run4.py set set_twelfth.txt
           start limits env MAXREP=9 RETURN=2 python3 playfile.py limits.txt
           start set_short env MAXREP=0 SHORT=1 python3 run4.py set set_short.txt
           wait "${pids[2]}" "${pids[3]}" "${pids[4]}" "${pids[5]}"
           S=1800; go fault_keep 9461 14 $B PLANT=f-keep COUNT=0 FOUND=0; go fault_twice 9462 14 $B PLANT=f-twice COUNT=0 FOUND=0 ;;
esac
for p in "${pids[@]}"; do wait "$p"; done
for n in "${names[@]}"; do echo "##### $n"; cat "out_$n.txt"; done
echo "##### verdicts"; bad=0
for n in "${names[@]}"; do
  l=$(grep -h '^BELOW THE BANK' "out_$n.txt" | tail -1); d=$(grep -h '^DISTINCT' "out_$n.txt" | tail -1)
  below=$(sed -E 's/^BELOW THE BANK ([0-9]+).*/\1/' <<< "$l"); open=$(sed -E 's/.*NOT EXPLAINED ([0-9]+).*/\1/' <<< "$l")
  p=$(grep -h '^PINNED' "out_$n.txt" | tail -1)
  case $n in
    fault_twelfth) [[ $p == *"NEW 0 "* || -z $p ]] && { v="A PLANTED LOW TOTAL WAS NOT FOUND"; bad=1; } || v="FOUND, as it must be" ;;
    limits) l=$(tail -1 out_limits.txt); [[ $l == *"'lines': 69,"* && $l == *"'model differs': 0}" ]] && v=clean || { v="LOOK"; bad=1; } ;;
    set) [[ $p == *"NEW 0 "*"GONE 0"* ]] && [ "$below" = 0 ] && [ "$open" = 0 ] && v="clean, every pinned row as pinned" || { v="LOOK"; bad=1; } ;;
    fault_*) [ "${open:-0}" -gt 0 ] && v="FOUND, as it must be" || { v="A PLANTED FAULT WAS NOT FOUND"; bad=1; } ;;
    *) if [ -z "$l" ]; then v="NO RESULT"; bad=1; elif [ "$below" = 0 ] && [ "$open" = 0 ]; then v=clean; else v="LOOK"; bad=1; fi ;;
  esac
  echo "VERDICT $n: $v | $l | $p | $d"
done
exit $bad
