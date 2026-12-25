# Parked work of #195: prepare version 0.0.3

State of 2026-12-25. Start with the comment "Status and how to continue (2026-12-25)" on [#195](https://github.com/quiet-node/bagang/issues/195): it gives the order of the steps. This branch only stores files. It is not meant to be merged.

No file here holds a secret. Every bank, key and purchase in the scripts is made up.

## Files

| File | What it is |
|---|---|
| `owner-trial.md` | The trial page of #31 and #32: 14 steps with Plaid's practice bank. Replace `COMMIT_HASH` with the full hash of the commit to try. |
| `owner-release.md` | The page for the tag, the upgrade of the Mac, and the first real bank. Replace `RELEASE_HASH` with the full hash that gets the tag. |
| `part2-e0b21df.patch` | The version and README change for 0.0.3 as a patch. Base commit e0b21dfe85151dac81db71260cb162441cf87ada. It also applies to main 8afd563f87e01c1b6f2899ef106ec845f0c41109 (checked, not built). |
| `part2.py` | Makes the README and owner guide part of the same change by replacing texts. Use it when the patch no longer applies. |
| `part2.md` | The same change as readable text, with the reasons. |
| `practice-run.md` | What is shown and what is not for each step of the two pages, and the results of the practice run. |
| `practice/` | The practice run: one made-up bank on Linux and macOS, no secret. |
| `proof/` | The README followed word for word on new Linux and macOS machines. It has its own `README.md`. |

## Apply the version change

On a new branch from main, after #412 is merged:

```bash
git fetch origin parked/195
git show origin/parked/195:parked/195/part2-e0b21df.patch | git apply --3way
```

If it no longer applies, save `part2.py` outside the checkout, run `python3 -I part2.py --write` in the root of the checkout, and set the version in `Cargo.toml` line 3 and in the `bagang` package of `Cargo.lock` by hand. The script stops when it does not find a text exactly once.

## Run the practice run again

On a new branch from main with the name `throwaway/195-practice-run`:

```bash
git fetch origin parked/195
mkdir -p .github/practice
git archive origin/parked/195 parked/195/practice parked/195/owner-trial.md | tar -x -C .github/practice --strip-components=2
mv .github/practice/practice/* .github/practice/ && rmdir .github/practice/practice
mv .github/practice/throwaway-practice-run.yml .github/workflows/
```

1. In the workflow, set `SOURCE_SHA` to the full hash of the commit to test. `trial.py` reads `owner-trial.md` beside it.
2. Commit and push. The push starts the run. It takes two machines: Linux, then macOS.
3. Expect 21 checks on Linux and 24 on macOS, with no failure.
4. "The job was not acquired by Runner" means that GitHub had no Mac. Start it again: `gh run rerun <run> --failed`.
5. Delete the branch and the artifact `backup` afterwards. Never merge the branch.
