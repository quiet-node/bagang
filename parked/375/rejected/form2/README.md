# Form 2 of the matching condition (not built)

State on 2026-12-24: OFF. The owner decides whether it is built. No Rust exists for it.

The condition: two identifiers of one connection are never paired when both were counted next to each other before, while an account still named both of their feeds.

- `form2.patch`: applies to `engine.py` and `cases412.py` of the model (`patch -p1`). Switch it on with `APART=2`.
- `steps.txt`: every history of the two small runs (seed 9702) in which it changes a total, with the totals of each such step without and with it, and the real sum. The first block has right answers only and no correction, the second has corrections.
- `hand-made.txt`: the hand-made cases. `wrong.py`: a renamed purchase under a wrong answer that is put right.
- `steps_f2.py <output of run4.py with DUMP=apart> 0`: writes `steps.txt`. It needs `apd.py` and the model files next to it, and the same settings as the run.

The limit that stays without it, in one sentence: after a bank gives an account a new identifier, a new purchase with the same amount and date as an old one is taken for the old one until the bank sends the old one too. It needs no move of a purchase and no identifier that comes back. This condition would cover only the part of it described next.

What it does: it stops a sum that falls until the new name of a purchase is sent (200, 100, 200), but only when both purchases were reported before the replacement. In exchange a purchase that is really gone, and that the bank never withdrew under its old name, stays counted (200, compared with 100).
