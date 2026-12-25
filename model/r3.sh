#!/bin/bash
# The fixed histories of rule 3: every right total under rule 3, the named limits as they are, and the other rules red.
export PYTHONDONTWRITEBYTECODE=1 FOLLOW=1 SWAP=3 ALL=1 PENDING=0 CHANGE=1 REFUSE=2 RETURN=2 FOUND=1 ONCE=2 WORD1=1 OWNEND=0 MAXREP=9
bad=0
want() { echo "$1"; echo "$3"; if ! grep -qF "$2" <<< "$3"; then echo "NOT AS WANTED: $2"; bad=1; fi; }
want "##### right totals, all rules up to the first correction: only today's rule is too low" "{'totals': 118, 'main low': 10, 'main+w low': 10, 'base low': 10}" "$(JOIN=2 python3 rules.py r3_fixed.txt | tail -1)"
want "##### right totals, rule 3, corrections too" "'model differs': 0}" "$(JOIN=3 python3 playfile.py r3_fixed.txt | tail -1)"
want "##### right totals, rule 1: red" "file [500, 0] | model [1000, 0]" "$(JOIN=1 python3 playfile.py r3_fixed.txt | grep DIFFERS)"
want "##### two histories with the same messages: rule 2 too low, rule 3 too high" "'join2 low': 1, 'join2 high': 2, 'join3 high': 3}" "$(JOIN=2 python3 rules.py r3_pair.txt | tail -1)"
want "##### named limits: rule 3 too low where main is" "'main low': 2, 'main high': 2, 'main+w low': 2, 'main+w high': 2, 'base low': 2, 'base high': 2, 'join1 high': 3, 'join2 high': 3, 'join3 low': 2, 'join3 high': 3}" "$(JOIN=2 python3 rules.py r3_limits.txt | tail -1)"
exit $bad
