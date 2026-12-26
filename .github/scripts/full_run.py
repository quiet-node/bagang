#!/usr/bin/env python3
"""Judge the `required` check of a CI run that an edit of a pull request's title or description started.

Such a run starts only fail-before-pass and skips the other jobs, and GitHub reads a required check only from the newest run of a workflow. So each skipped job counts as it ended in the newest full run of the same pull request and commit. The script waits for that run and exits 0 only when every job is `success` there. Anything else exits 1: no such run, an answer that cannot be read, or the end of the wait.

The environment holds NEEDS (the `needs` context as JSON, the one list of the jobs), PR_NUMBER, HEAD_SHA, GITHUB_REPOSITORY, and GH_TOKEN for gh.
"""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import yaml

CI = Path(__file__).resolve().parents[1] / "workflows" / "ci.yml"
# The one job that a text edit runs again. It counts as it ended in this run, never as in the full run.
OWN = "fail-before-pass"
# In seconds: the longest wait for the full run, below the time limit of the job, and the pause between two looks.
WAIT, PAUSE = 60 * 60, 60


def api(path):
    """Return GitHub's answer for `path` under the actions of this repository."""
    command = ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"]
    return json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)


def job_names(needs):
    """Return the name of each job in `needs` as GitHub lists it, one for each system of its matrix, without fail-before-pass."""
    jobs = yaml.safe_load(CI.read_text())["jobs"]
    names = []
    for job in (jobs[job_id] for job_id in needs if job_id != OWN):
        systems = job.get("strategy", {}).get("matrix", {}).get("os", [""])
        names += [job["name"].replace("${{ matrix.os }}", system) for system in systems]
    return names


def newest_full_run(number, head):
    """Return the newest full run of the pull request `number` on the commit `head`, or None. `run-name` in ci.yml starts with the number, and names a text edit before the colon."""
    runs = api(f"workflows/ci.yml/runs?event=pull_request&head_sha={head}&per_page=100")["workflow_runs"]
    full = [run for run in runs if run["event"] == "pull_request" and run["head_sha"] == head and run["display_title"].startswith(f"Pull request {number}: ")]
    return max(full, key=lambda run: run["run_number"], default=None)


def failure(run, names):
    """Return what is wrong with the jobs `names` in the newest attempt of `run`, "" when each passed, or None when one has not ended."""
    jobs = api(f"runs/{run['id']}/jobs?filter=latest&per_page=100")["jobs"]
    ends = {name: {job["conclusion"] for job in jobs if job["name"] == name} for name in names}
    for name, found in ends.items():
        if not found and run["status"] == "completed":
            return f"the job {name} is missing"
        if found - {None, "success"}:
            return f"the job {name} ended with {', '.join(found - {None, 'success'})}"
    return "" if all(found == {"success"} for found in ends.values()) else None


def verdict(needs, number, head):
    """Return why the check is red and what to do about it, or None when it is green."""
    for job_id, need in {OWN: {"result": "missing"}, **needs}.items():
        if need["result"] != ("success" if job_id == OWN else "skipped"):
            return f"The job {job_id} is {need['result']} in this run. Read its log, then correct the description or push a fix."
    names = job_names(needs)
    end = time.monotonic() + WAIT
    while True:
        run = newest_full_run(number, head)
        if run is None:
            return "This commit has no full run of CI for this pull request. Push a commit, or close and reopen the pull request, to start one."
        problem = failure(run, names)
        if problem == "":
            return None
        if problem is None and time.monotonic() >= end:
            problem = f"a job has not ended after a wait of {WAIT // 60} minutes"
        if problem:
            return f"In the full run {run['html_url']} {problem}. Rerun the failed jobs of that run or push a fix, and when that run is green, rerun the failed jobs of this run too."
        time.sleep(PAUSE)


if __name__ == "__main__":
    try:
        problem = verdict(json.loads(os.environ["NEEDS"]), os.environ["PR_NUMBER"], os.environ["HEAD_SHA"])
    except Exception as error:
        problem = f"The full run could not be read ({type(error).__name__}). Rerun the failed jobs of this run."
    print(f"::error::{problem}" if problem else "Every job passed in the full run of this commit.")
    sys.exit(1 if problem else 0)
