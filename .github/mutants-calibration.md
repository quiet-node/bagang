# Mutation testing calibration log

The `mutation testing (advisory)` job of `.github/workflows/ci.yml` plants small deliberate bugs in the money and matching lines a pull request changes and lists the planted bugs that no test caught (survivors) in its job summary. It never fails a pull request. It becomes a gate only by a later decision, if most survivors in this log were real test gaps.

For each survivor in the first 10 pull requests that the job runs on, add one row: the pull request, the survivor as the job lists it, and the verdict.

- **Real test gap:** a test that fails on the planted bug could be written, and the bug is one a reader would call a defect.
- **Equivalent mutant:** the planted change leaves the behavior the same for every input, so no test could tell it apart.

| Pull request | Survivor | Verdict | Note |
|---|---|---|---|
