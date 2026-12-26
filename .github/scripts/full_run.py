#!/usr/bin/env python3
"""Judge the `required` check of a CI run that an edit of a pull request's title or description started.

Such a run starts only fail-before-pass and skips the other jobs, and GitHub reads a required check only from the newest run of a workflow. So each skipped job counts as it ended in the newest full run of the same pull request and commit. The script waits for that run and exits 0 only when every job is `success` there. Anything else exits 1: no such run, an answer that cannot be read, or the end of the wait.

The environment holds NEEDS (the `needs` context as JSON, the one list of the jobs), PR_NUMBER, HEAD_SHA, HEAD_REPO and HEAD_BRANCH (the number of the head repository and the name of the head branch), FULL_RUN (the name that fail-before-pass has in a full run of this pull request), GITHUB_REPOSITORY, GITHUB_WORKSPACE, and GH_TOKEN for gh.
"""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import yaml

# The one job that a text edit runs again. It counts as it ended in this run, never as in the full run.
OWN = "fail-before-pass"
# In seconds: the longest wait for the full run, below the time limit of the job, and the pause between two looks.
WAIT, PAUSE = 60 * 60, 60


def api(path):
    """Return GitHub's answer for `path` under the actions of this repository."""
    command = ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"]
    return json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)


def runs_on(head):
    """Return every run of ci.yml that a pull request started on the commit `head`.

    GitHub answers no more than 1,000 runs for one question, newest first, and anyone can start more on the same commit from a fork. So after a full page the next question asks only for the runs up to the time of the oldest one seen, and for a further page only when that time is the same as before.
    """
    runs, until, page = {}, "", 1
    while True:
        batch = api(f"workflows/ci.yml/runs?event=pull_request&head_sha={head}&per_page=100&page={page}{until}")["workflow_runs"]
        runs.update({run["id"]: run for run in batch})
        if len(batch) < 100:
            return list(runs.values())
        before, until = until, f"&created=%3C%3D{min(run['created_at'] for run in batch)}"
        page = page + 1 if until == before else 1


def jobs_of(run):
    """Return every job of the newest attempt of `run`."""
    jobs, page = [], 1
    while len(jobs) == 100 * (page - 1):
        jobs += api(f"runs/{run['id']}/jobs?filter=latest&per_page=100&page={page}")["jobs"]
        page += 1
    return jobs


def job_names(needs):
    """Return the name of each job in `needs` as GitHub lists it, one for each system of its matrix, without fail-before-pass."""
    jobs = yaml.safe_load(Path(os.environ["GITHUB_WORKSPACE"], ".github/workflows/ci.yml").read_text())["jobs"]
    names = []
    for job in (jobs[job_id] for job_id in needs if job_id != OWN):
        systems = job.get("strategy", {}).get("matrix", {}).get("os", [""])
        names += [job["name"].replace("${{ matrix.os }}", system) for system in systems]
    return names


def newest_full_run(number, head):
    """Return the newest full run of the pull request `number` on the commit `head`, and the jobs of its newest attempt, or no job as long as that run does not show whose it is. Return None and no job when there is none.

    Only a run from the head repository and the head branch of the pull request counts, because anyone can open a pull request for the same commit from a fork. Among these a title only rules a run out: `run-name` in ci.yml starts it with the number and names a text edit before the colon, but the title is any text the author chose when ci.yml has no `run-name` or when GitHub holds the run for approval. The proof is the job FULL_RUN, a name that only ci.yml writes. A run that ended with jobs, but without that one, is not of this pull request and this base branch. A run that has not ended may still list it, and a run without a job, or with a job name that still holds an expression, did not begin, so neither gives way to an older run. A run that GitHub holds under a title without that start is ruled out like any other title: an older full run passed on the same commit and base branch.
    """
    source = os.environ["HEAD_REPO"], os.environ["HEAD_BRANCH"]
    runs = [run for run in runs_on(head) if (str((run["head_repository"] or {}).get("id")), run["head_branch"]) == source]
    full = [run for run in runs if run["event"] == "pull_request" and run["head_sha"] == head and run["display_title"].startswith(f"Pull request {number}: ")]
    for run in sorted(full, key=lambda run: run["run_number"], reverse=True):
        jobs = jobs_of(run)
        names = [job["name"] for job in jobs]
        if os.environ["FULL_RUN"] in names:
            return run, jobs
        if not names or run["status"] != "completed" or any("${{" in name for name in names):
            return run, []
    return None, []


def failure(run, jobs, names):
    """Return what is wrong with the jobs `names` among the `jobs` of `run` and what to do about it, "" when each passed, or None when one has not ended."""
    ends = {name: {job["conclusion"] for job in jobs if job["name"] == name} for name in names}
    for name, found in ends.items():
        if not found and run["status"] == "completed":
            return f"the job {name} is missing. Push a commit, or close and reopen the pull request, to start a new full run."
        if found - {None, "success"}:
            return f"the job {name} ended with {', '.join(found - {None, 'success'})}. Rerun the failed jobs of that run and, when it is green, the failed jobs of this run. Or push a fix, which starts a new full run."
    return "" if all(found == {"success"} for found in ends.values()) else None


def verdict(needs, number, head):
    """Return why the check is red and what to do about it, or None when it is green."""
    for job_id, need in {OWN: {"result": "missing"}, **needs}.items():
        if need["result"] != ("success" if job_id == OWN else "skipped"):
            return f"The job {job_id} is {need['result']} in this run. Read its log, then correct the description or push a fix."
    names = job_names(needs)
    end = time.monotonic() + WAIT
    while True:
        run, jobs = newest_full_run(number, head)
        if run is None:
            return "This commit has no full run of CI for this pull request. Push a commit, or close and reopen the pull request, to start one."
        problem = failure(run, jobs, names)
        if problem == "":
            return None
        if problem is None and time.monotonic() >= end:
            problem = f"a job has not ended after a wait of {WAIT // 60} minutes. When that run has ended, rerun the failed jobs of this run."
        if problem:
            return f"In the full run {run['html_url']} {problem}"
        time.sleep(PAUSE)


if __name__ == "__main__":
    try:
        problem = verdict(json.loads(os.environ["NEEDS"]), os.environ["PR_NUMBER"], os.environ["HEAD_SHA"])
    except Exception as error:
        problem = f"The full run could not be read ({type(error).__name__}). Rerun the failed jobs of this run."
    print(f"::error::{problem}" if problem else "Every job passed in the full run of this commit.")
    sys.exit(1 if problem else 0)
