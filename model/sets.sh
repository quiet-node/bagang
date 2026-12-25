#!/usr/bin/env bash
# One part of the long runs: up to four sets side by side on one runner. usage: sets.sh <part> <seconds>
# go <name> <seed> <length> <settings>; every set ends with its counts, and the last lines say each set's verdict.
set -uo pipefail
S=$2; pids=(); names=()
start() { local n=$1; shift; names+=("$n"); env "$@" > "out_$n.txt" 2>&1 & pids+=($!); }
go() { local n=$1 seed=$2 len=$3; shift 3; start "$n" "$@" python3 run4.py rnd "$seed" "$S" "$len"; }
A="MAXREP=0 ONCE=0 WORD1=0"; B="MAXREP=1 TWICE=1"; C="MAXREP=9 NOCORR=1"
P="PINS=pins.jsonl"; D="MAXREP=9 TWICE=1"
case $1 in
  a)       for k in 1 2 3 4; do go a_$k 1001$k 14 $A $P; done ;;
  a2)      for k in 1 2 3 4; do go a2_$k 1002$k 12 MAXREP=0 SLIM=1 $P; done ;;
  b)       for k in 1 2 3 4; do go b_$k 1003$k 14 $B $P; done ;;
  c)       for k in 1 2 3 4; do go c_$k 1004$k 14 $C $P; done ;;
  c2)      for k in 1 2 3 4; do go c2_$k 1005$k 14 $C RIGHT=1 WORD1=0 $P; done ;;
  # any number of replacements and corrections; then the same seeds with one planted fault for each piece of the rule
  d)       go d_1 10061 11 $D $P; go d_2 10062 11 $D $P; go d_3 10063 14 $D $P; go d_back 10064 14 $D RETURN=2 $P ;;
  faults)  for k in 1 2; do go fault_piece_$k 1006$k 11 $D COUNT=0 FOUND=0 "VARIANTS=x-once x-word x-tie x-along"; done
           go fault_refusal_twice 10061 11 MAXREP=9 TWICE=0 COUNT=0 FOUND=0
           go fault_refusal_beside 10061 11 $D REFUSE=1 COUNT=0 FOUND=0 ;;
  # #432: three rules on the same histories, with a bank that gives a new connection a short past
  j432)    j() { local n=$1 seed=$2 len=$3; shift 3; start "$n" JOIN=2 PART=1 NOCORR=1 "$@" python3 j432.py rnd "$seed" "$S" "$len"; }
           j j432_1 10081 10 MAXREP=0 RIGHT=1; j j432_2 10082 12 MAXREP=0; j j432_3 10083 10 MAXREP=9 RIGHT=1; j j432_4 10084 12 MAXREP=9 ;;
  # the second judge: it adds up the real purchases. The same seeds and settings as the sets above, then a bank that sends only a part.
  judge2*) k() { local n=$1 seed=$2 len=$3; shift 3; echo "$n $(env JOIN=2 "$@" python3 judge2.py same "$seed" 2000 "$len")"; start "$n" JOIN=2 "$@" python3 judge2.py rnd "$seed" "$S" "$len"; }
           case $1 in
             judge2)     k j2_a 10011 14 $A; k j2_a2 10021 12 MAXREP=0 SLIM=1; k j2_b 10031 14 $B; k j2_c 10041 14 $C ;;
             judge2b)    k j2_c2 10051 14 $C RIGHT=1 WORD1=0; k j2_d 10061 11 $D; k j2_d3 10063 14 $D; k j2_dback 10064 14 $D RETURN=2 ;;
             judge2part) Q="PART=1 NOCORR=1 RIGHT=1"; k j2_p1 10091 10 $Q MAXREP=0; k j2_p2 10092 12 $Q MAXREP=0; k j2_p3 10093 10 $Q MAXREP=9; k j2_p4 10094 12 $Q MAXREP=9 ;;
           esac ;;
  fixed)   go short1 10071 14 MAXREP=0 SHORT=1; go short2 10072 12 MAXREP=0 SHORT=1
           start set env MAXREP=9 RETURN=2 PINS=pins.jsonl python3 run4.py set set_new.txt
           start fault_twelfth env MAXREP=9 RETURN=2 PINS=pins.jsonl python3 run4.py set set_twelfth.txt
           start limits env MAXREP=9 RETURN=2 python3 playfile.py limits.txt
           start set_short env MAXREP=0 SHORT=1 python3 run4.py set set_short.txt
           start tie env MAXREP=9 RETURN=2 python3 playfile.py tie.txt
           start fault_tie env MAXREP=9 RETURN=2 TIE=0 python3 playfile.py tie.txt
           wait "${pids[@]:2}"
           S=1800; go fault_keep 10073 14 $B PLANT=f-keep COUNT=0 FOUND=0; go fault_twice 10074 14 $B PLANT=f-twice COUNT=0 FOUND=0 ;;
esac
for p in "${pids[@]}"; do wait "$p"; done
for n in "${names[@]}"; do echo "##### $n"; cat "out_$n.txt"; done
case $1 in j432|judge2*)      # counts only, no verdict; a set without counts is red
  for n in "${names[@]}"; do grep -q ' judged' "out_$n.txt" || { echo "NO RESULT $n"; exit 1; }; done; exit 0 ;;
esac
echo "##### verdicts"; bad=0
for n in "${names[@]}"; do
  l=$(grep -h '^BELOW THE BANK' "out_$n.txt" | tail -1); d=$(grep -h '^DISTINCT' "out_$n.txt" | tail -1)
  below=$(sed -E 's/^BELOW THE BANK ([0-9]+).*/\1/' <<< "$l"); open=$(sed -E 's/.*NOT EXPLAINED ([0-9]+).*/\1/' <<< "$l")
  p=$(grep -h '^PINNED' "out_$n.txt" | tail -1)
  case $n in
    fault_twelfth) [[ $p == *"NEW 0 "* || -z $p ]] && { v="A PLANTED LOW TOTAL WAS NOT FOUND"; bad=1; } || v="FOUND, as it must be" ;;
    limits) l=$(tail -1 out_limits.txt); [[ $l == *"'lines': 69,"* && $l == *"'model differs': 0}" ]] && v=clean || { v="LOOK"; bad=1; } ;;
    tie) l=$(tail -1 out_tie.txt); [[ $l == *"'lines': 5,"* && $l == *"'model differs': 0}" ]] && v=clean || { v="LOOK"; bad=1; } ;;
    fault_tie) l=$(tail -1 out_fault_tie.txt); grep -q "file \[18\] | model \[9\]" out_fault_tie.txt && v="FOUND, too low: 9, compared with 18" || { v="A PLANTED FAULT WAS NOT FOUND"; bad=1; } ;;
    fault_piece_*) v="see the pieces below" ;;
    fault_refusal_*) [ "${below:-0}" -gt 0 ] && v="FOUND, too low" || { v="A PLANTED FAULT WAS NOT FOUND"; bad=1; } ;;
    set) [[ $p == *"NEW 0 "*"GONE 0"* ]] && [ "$below" = 0 ] && [ "$open" = 0 ] && v="clean, every pinned row as pinned" || { v="LOOK"; bad=1; } ;;
    fault_*) [ "${open:-0}" -gt 0 ] && v="FOUND, as it must be" || { v="A PLANTED FAULT WAS NOT FOUND"; bad=1; } ;;
    *) if [ -z "$l" ]; then v="NO RESULT"; bad=1; elif [ "$below" = 0 ] && [ "$open" = 0 ]; then v=clean; else v="LOOK"; bad=1; fi ;;
  esac
  echo "VERDICT $n: $v | $l | $p | $d"
done
if [ "$1" = faults ]; then      # without once and word totals are too low, without along too high; the tie has its own history in the part fixed
  for x in "x-once low" "x-word low" "x-along high"; do
    set -- $x; m=$(cat out_fault_piece_*.txt | sed -nE "s/^LEFT OUT $1 .*too $2 only without it ([0-9]+).*/\1/p" | awk '{ t += $1 } END { print t + 0 }')
    [ "$m" -gt 0 ] && v="FOUND, too $2 in $m histories where the whole rule is not" || { v="A PLANTED FAULT WAS NOT FOUND"; bad=1; }
    echo "VERDICT without ${1#x-}: $v"
  done
fi
exit $bad
