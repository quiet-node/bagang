# Files parked with #410 (pull request #413)

State and next steps are in the comments of 2026-12-25 on #410, #434, #447, #338, #337 and #407. Nothing here is built or tested by CI. Files that end in `.txt` are Rust, shell or workflow files under another name. Apply a patch with `git apply --3way <file>` on the base named below.

| File | What it is | Base |
|---|---|---|
| `434/scaling-tests-after-413.patch` | The three full size scaling tests of #434, complete | main after #413 is merged; it applies on 49679157f730a5f9f40469e2dcdfce312d44a0e4 |
| `434/pull-request-text.md` | Title, branch name and description for that pull request | |
| `447/stricter-check-and-tests.patch` | A stricter check of categories in the property tests, and fixed tests. Red on purpose until #447 is fixed. It also holds tests that #413 already has | bbb4add9a1bb5d5fb3068b7d051dcba1d459213c |
| `447/small-fix-dropped.patch` | A 16-line fix that was dropped: it breaks the test of #413 that undoes three exclusions in every order | 49679157f730a5f9f40469e2dcdfce312d44a0e4 |
| `447/full-rule-not-compiled.patch` | The full rule "a copy gives up its old category when another purchase lands on it", 106 lines, never compiled | 49679157f730a5f9f40469e2dcdfce312d44a0e4 |
| `447/problems-of-the-full-rule.md` | Nine cases where that rule goes wrong, found by reading the code, not by running it. Line numbers are those of 4b465b75335e4abc31800201b6077d8f4bcccdef | |
| `447/onebank.rs.txt`, `447/twelve.rs.txt`, `447/cat.rs.txt`, and `proof-runs/stored.rs.txt` | Tests that play the known histories. Append one to `src/storage/imports/tests.rs` | 4b465b75335e4abc31800201b6077d8f4bcccdef |
| `447/rows.py` | Adds the rows after every step to the message of a failed category check. It edits the test source in place and reads `cat.rs.txt` as `/tmp/r3/cat.rs` | bbb4add9a1bb5d5fb3068b7d051dcba1d459213c with the stricter check applied |
| `447/withdrawn-category-test.rs.txt`, `447/withdrawn-category-rows.txt` | The history that needs a corrected account, and its rows | the trial tree of #412 with #413 |
| `338/five-upgrade-tests.patch` | Five tests that upgrade a folder with duplicate marks. Two of them are in #413; three stop at the guard `assert_counted_once` of test builds | 4b465b75335e4abc31800201b6077d8f4bcccdef |
| `proof-runs/` | The script and the workflow that ran the proofs of #413 on GitHub (`run.sh.txt`, `probe-410.yml.txt`), and the files of its last parts: counts only (`counts.py` cuts the category checks out of the property test in place, `stored.rs.txt` holds 20 known histories), the planted fault (`fault.py`) and the simple histories (`simple.rs.txt`) | branch `probe/410-undo-order-2` |
