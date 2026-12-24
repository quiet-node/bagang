#!/usr/bin/env bash
# Four long random runs side by side on one runner: name, seed, seconds, length, then the settings.
set -uo pipefail
S=${1:-9000}; pids=()
go() { local n=$1 seed=$2 len=$3; shift 3; env "$@" python3 run4.py rnd "$seed" "$S" "$len" > "out_$n.txt" 2>&1 & pids+=($!); }
go left_out      9601 11 MAXREP=9 TWICE=1 FOUND=0 "VARIANTS=x-moment x-tie x-along x-dumb x-word x-once"
go refusal       9602 14 MAXREP=9 TWICE=1 FOUND=1 RETURN=2
go short_reader  9603 14 MAXREP=0 TWICE=0 FOUND=1 SHORT=1 "VARIANTS=x-dumb x-moment x-tie x-along"
go refusals_off  9604 11 MAXREP=9 TWICE=0 REFUSE=1 FOUND=0 "VARIANTS=x-tie x-dumb x-along"
bad=0; for p in "${pids[@]}"; do wait "$p" || bad=1; done
for n in left_out refusal short_reader refusals_off; do echo "##### $n"; cat "out_$n.txt"; done
exit $bad
