# Parked work for #375

Saved on 2026-12-25. Start with the comment "Status and how to continue (2026-12-25)" on #375, then read `HANDOFF.md`. This branch is storage: nothing here is built or merged, and `main` is unchanged by it.

| File | What it is | Base and how to apply |
|---|---|---|
| `HANDOFF.md` | the rule with its reasons, what was tested, what was not, the named limits, the next steps | none |
| `design375.md`, `phase2.md`, `expect375.md`, `cuts375.md` | design, order of the Rust work, expected changes of existing tests, possible cuts | none; `HANDOFF.md` is newer where they differ |
| `draft-on-0a57384.patch` | Rust draft with tests and records, never compiled | `git switch --detach 0a57384835b4cd509148dc23fe19d282e17dc224`, then `git apply` |
| `from-412/*.patch` | 24 fixed tests, the random tests, and the longer reader that #412 left to this ticket | commit `1a2a92ca650bd09c30b5faed6fc3405247855e0b`, in the order of `from-412/README.md` |
| `scripts-after-d010f06.patch` | helper scripts of the model and the newest `model375/world.py` | branch `parked/375-model` (`d010f06428a8858849d4b1999e65ae759819fad8`), then `git apply` |
| `histories/` | fixed histories; a line `= a b` is the right total per account, worked out by hand | played with `model/playfile.py` of `parked/375-model` |
| `texts/` | drafts of the pull request text, the ADR sentences, the test list and one ticket that is not filed | `python3 texts/quotes.py <commit>`, run inside a clone, checks the quoted old sentences |
| `rejected/` | two designs that were tried and not built, with their tables | see their `README.md` |
| `trial329.yml` | the workflow that built the engine and played histories on it | not active here |
| `432/` | notes, histories and an SQL sketch for #432 | `MODEL=<parked/375-model>/model bash 432/run.sh` |

Not saved: the raw logs of the model runs. Their run numbers are in `HANDOFF.md`.
