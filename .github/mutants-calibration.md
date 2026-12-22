# Mutation testing calibration log

The `mutation testing (advisory, n of 3)` jobs of `.github/workflows/ci.yml` plant small deliberate bugs in the money and matching lines a pull request changes and list the planted bugs that no test caught (survivors) in their job summaries. They never fail a pull request. Mutation testing becomes a gate only by a later decision, if most survivors in this log were real test gaps.

For each survivor in the first 10 pull requests that the jobs run on, add one row: the pull request, the survivor as the job lists it, and the verdict.

- **Real test gap:** a test that fails on the planted bug could be written, and the bug is one a reader would call a defect.
- **Equivalent mutant:** the planted change leaves the behavior the same for every input, so no test could tell it apart.

| Pull request | Survivor | Verdict | Note |
|---|---|---|---|
| #267 | `src/plaid/transactions.rs:236:5: replace plainly_not_usd -> bool with false` | Real test gap | A test was added in #319. |
| #267 | `src/storage/sync.rs:614:51: replace + with * in Journal<'_>::apply` | Real test gap | A test was added in #319. |
| #270 | `src/plaid/transactions.rs:236:5: replace plainly_not_usd -> bool with false` | Real test gap | The same survivor as in #267. |
| #270 | `src/storage/sync.rs:624:51: replace + with * in Journal<'_>::apply` | Real test gap | The same survivor as in #267, ten lines lower. |
| #278 | `src/plaid/transactions.rs:236:5: replace plainly_not_usd -> bool with false` | Real test gap | The same survivor as in #267. |
| #278 | `src/storage/sync.rs:616:51: replace + with * in Journal<'_>::apply` | Real test gap | The same survivor as in #267, two lines lower. |

## Result

The first 10 pull requests with a change in those files were #230, #232, #251, #264, #267, #269, #270, #278, #279, and #289. The job stopped at its time limit on #267, #270, and #278, so their planted bugs were run again to the end without that limit. The other seven had no survivor. #230 had no planted bug to test.

The six rows are two different planted bugs. Both were real test gaps, and none was an equivalent mutant.
