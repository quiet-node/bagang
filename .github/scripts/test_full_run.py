#!/usr/bin/env python3
"""Check that an edit of a pull request's text never makes the `required` check green for a commit whose full run did not pass.

Most cases give full_run.py made-up answers of GitHub and a clock that does not wait. The others run the step of the `required` job, as ci.yml has it, in a small repository and with a stand-in `gh`. One more case checks that no `run` block of ci.yml holds a `${{` expression.
"""
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import yaml

import full_run

ROOT = Path(__file__).resolve().parents[2]
JOBS = yaml.load((ROOT / ".github/workflows/ci.yml").read_text(), Loader=yaml.BaseLoader)["jobs"]
OWN = "fail-before-pass"
# The name that ci.yml gives the job fail-before-pass in a full run of pull request 446 into main.
MARK = "fail before pass (full run of pull request 446 into main)"
# The number of the head repository of pull request 446 and its head branch.
SOURCE = {"HEAD_REPO": "1", "HEAD_BRANCH": "fix/a-branch"}
# What full_run.py reads from the environment beside the arguments of `verdict`.
os.environ.update(FULL_RUN=MARK, GITHUB_WORKSPACE=str(ROOT), **SOURCE)
HEAD = "a" * 40
# What the `needs` context holds in the run that a text edit starts.
EDIT = {job_id: {"result": "success" if job_id == OWN else "skipped", "outputs": {}} for job_id in JOBS["required"]["needs"]}
NAMES = {
    "fmt": ["formatting"],
    "clippy": ["clippy"],
    "test": ["tests (ubuntu-latest)", "tests (macos-latest)"],
    "deny": ["cargo-deny"],
    "coverage": ["coverage"],
    "harness-paths": ["harness paths"],
    "loaded-reruns": ["loaded reruns"],
    "money-loss-exemptions": ["money-loss exemptions"],
}
ALL = [name for names in NAMES.values() for name in names]


def run(run_number, title="Pull request 446: a title", status="completed", **changes):
    """Return a run as GitHub lists it; its id is its number, and each number starts a second after the one before."""
    created = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(1_800_000_000 + run_number))
    return {"id": run_number, "run_number": run_number, "created_at": created, "display_title": title, "status": status, "event": "pull_request", "head_sha": HEAD, "head_repository": {"id": 1}, "head_branch": "fix/a-branch", "html_url": f"https://example.test/{run_number}", **changes}


def jobs(mark=MARK, **conclusions):
    """Return the jobs of a run in which every job passed, but for `conclusions`: a job's name with `_` for each other character, and how it ended, None while it has not, or "absent". `mark` is the name of its job fail-before-pass."""
    listed = {"".join(c if c.isalnum() else "_" for c in name): (name, "success") for name in [*ALL, mark, "required"]}
    listed.update({key: (listed[key][0], conclusion) for key, conclusion in conclusions.items()})
    return [{"name": name, "conclusion": conclusion} for name, conclusion in listed.values() if conclusion != "absent"]


class Judged(unittest.TestCase):
    def judge(self, *polls, needs=EDIT):
        """Return the verdict and the seconds waited. Each of `polls` is (runs, jobs by run id), what GitHub answers from one look to the next, 100 entries a page and no more than 1,000 runs for one question; the last one stays."""
        clock = SimpleNamespace(now=0.0)
        looks = iter(polls)
        state = {}

        def api(path):
            query, page, until = re.fullmatch(r"(.+)&per_page=100&page=([1-9]\d*)(?:&created=%3C%3D(.+))?", path).groups()
            page = slice(100 * int(page) - 100, 100 * int(page))
            if query == f"workflows/ci.yml/runs?event=pull_request&head_sha={HEAD}":
                if page.start == 0 and not until:
                    state["runs"], state["jobs"] = next(looks, (state.get("runs"), state.get("jobs")))
                return {"workflow_runs": [run for run in state["runs"] if not until or run["created_at"] <= until][:1000][page]}
            run_id = re.fullmatch(r"runs/(\d+)/jobs\?filter=latest", query)[1]
            return {"jobs": state["jobs"][int(run_id)][page]}

        def sleep(seconds):
            clock.now += seconds

        before = full_run.api, full_run.time
        full_run.api, full_run.time = api, SimpleNamespace(monotonic=lambda: clock.now, sleep=sleep)
        try:
            return full_run.verdict(needs, "446", HEAD), clock.now
        finally:
            full_run.api, full_run.time = before

    def assert_green(self, *polls, waited=0.0, **options):
        self.assertEqual(self.judge(*polls, **options), (None, waited))

    def assert_red(self, text, *polls, **options):
        problem, waited = self.judge(*polls, **options)
        self.assertIsNotNone(problem, "the check is green")
        self.assertIn(text, problem)
        return waited

    def test_a_full_run_that_passed_is_green(self):
        self.assert_green(([run(7)], {7: jobs()}))

    def test_only_success_counts(self):
        for job in ("tests__macos_latest_", "tests__ubuntu_latest_", "coverage", "clippy"):
            for conclusion in ("failure", "cancelled", "skipped", "timed_out", "neutral", "action_required", "stale", "startup_failure"):
                with self.subTest(job=job, conclusion=conclusion):
                    self.assert_red(conclusion, ([run(7)], {7: jobs(**{job: conclusion})}))

    def test_a_job_that_the_full_run_does_not_list_is_red(self):
        for key in ("".join(c if c.isalnum() else "_" for c in name) for name in ALL):
            with self.subTest(key):
                self.assert_red("missing", ([run(7)], {7: jobs(**{key: "absent"})}))

    def test_a_second_job_of_the_same_name_does_not_hide_a_failure(self):
        failed = {"name": "coverage", "conclusion": "failure"}
        for listed in ([failed, *jobs()], [*jobs(), failed]):
            self.assert_red("coverage", ([run(7)], {7: listed}))

    def test_the_jobs_are_those_that_required_needs(self):
        self.assertEqual(full_run.job_names(EDIT), ALL)
        self.assertEqual(set(NAMES) | {OWN}, set(EDIT))

    def test_a_job_added_to_the_needs_is_checked(self):
        self.assertEqual(full_run.job_names({**EDIT, "scaling": {}}), [*ALL, "scaling tests (advisory, ubuntu-latest)"])
        with self.assertRaises(KeyError):
            full_run.job_names({**EDIT, "unknown": {}})

    def test_no_full_run_is_red(self):
        for case, runs in {
            "none": [],
            "another pull request on the same commit": [run(7, "Pull request 447: a title")],
            "a pull request whose number starts the same": [run(7, "Pull request 4467: a title")],
            "a title that names this pull request": [run(7, "Pull request 9: Pull request 446: a title")],
            "a run of a ci.yml without run-name": [run(7, "a title")],
            "another commit": [run(7, head_sha="b" * 40)],
            "a run started by hand": [run(7, event="workflow_dispatch")],
            "text edits only": [run(7, "Pull request 446, text edit: a title")],
        }.items():
            with self.subTest(case):
                self.assert_red("close and reopen", (runs, {7: jobs()}))

    def test_a_run_without_the_mark_of_this_pull_request_does_not_count(self):
        """A run shows the title its author chose when its ci.yml has no `run-name` or when GitHub holds it for approval."""
        for mark in (
            "fail before pass",
            "fail before pass (full run of pull request 447 into main)",
            "fail before pass (full run of pull request 4467 into main)",
            "fail before pass (full run of pull request 446 into feat/x)",
            "fail before pass (full run of pull request 446 into main) ",
        ):
            with self.subTest(mark):
                foreign = run(8, "Pull request 446: x")
                self.assert_red("close and reopen", ([foreign], {8: jobs(mark)}))
                self.assert_green(([foreign, run(7)], {7: jobs(), 8: jobs(mark, coverage="failure")}))
                self.assert_red("https://example.test/7", ([foreign, run(7)], {7: jobs(coverage="failure"), 8: jobs(mark)}))

    def test_a_run_from_another_repository_or_branch_does_not_count(self):
        """Anyone can open a pull request for the same commit from a fork, with any title."""
        for source in ({"head_repository": {"id": 2}}, {"head_repository": {"id": 11}}, {"head_repository": None}, {"head_branch": "fix/a-branch-2"}, {"head_branch": None}):
            for status in ("completed", "in_progress", "queued"):
                for listed in ([], jobs(), jobs("fail before pass"), jobs("fail before pass${{ github.event_name }}"), jobs(coverage="failure")):
                    with self.subTest(source=source, status=status, jobs=len(listed)):
                        foreign = run(8, status=status, **source)
                        self.assert_red("close and reopen", ([foreign], {8: listed}))
                        self.assert_green(([foreign, run(7)], {7: jobs(), 8: listed}))
                        self.assert_red("https://example.test/7", ([foreign, run(7)], {7: jobs(coverage="failure"), 8: listed}))

    def test_a_pull_request_whose_repository_is_gone_is_red(self):
        with mock.patch.dict(os.environ, HEAD_REPO=""):
            self.assert_red("close and reopen", ([run(7), run(8, head_repository=None)], {7: jobs(), 8: jobs()}))

    def test_a_run_with_the_mark_and_another_title_does_not_count(self):
        for title in ("Pull request 446, text edit: a title", "Pull request 447: a title"):
            self.assert_red("close and reopen", ([run(7, title)], {7: jobs()}))

    def test_it_waits_while_a_run_does_not_show_yet_whose_it_is(self):
        started = [run(8, status="in_progress"), run(7)]
        for listed in ([], jobs("fail before pass"), jobs("fail before pass", coverage="failure")):
            self.assert_green((started, {7: jobs(), 8: listed}), ([run(8), run(7)], {7: jobs(coverage="failure"), 8: jobs()}), waited=full_run.PAUSE)
            self.assert_red("https://example.test/8", (started, {7: jobs(), 8: listed}), ([run(8), run(7)], {7: jobs(), 8: jobs(coverage="failure")}))

    def test_a_full_run_cancelled_before_it_began_is_not_replaced_by_an_older_one(self):
        """GitHub lists no job for such a run, or a job whose name still holds the expression of ci.yml."""
        for listed in ([], jobs("fail before pass${{ github.event_name }}")):
            self.assert_red("https://example.test/8", ([run(8), run(7)], {7: jobs(), 8: listed}))

    def test_the_result_of_the_mark_does_not_count(self):
        """A full run whose description was wrong stays red there, and the text edit that corrects it runs the job again."""
        for conclusion in ("failure", "cancelled", None):
            listed = [{"name": MARK, "conclusion": conclusion}, *jobs("other")]
            self.assert_green(([run(7)], {7: listed}))

    def test_more_text_edits_than_a_page_holds_do_not_hide_the_full_run(self):
        for edits in (99, 100, 101, 250):
            runs = [*(run(number, "Pull request 446, text edit: a title") for number in range(edits + 7, 7, -1)), run(7)]
            with self.subTest(edits):
                self.assert_green((runs, {7: jobs()}))
                self.assert_red("coverage", (runs, {7: jobs(coverage="failure")}))

    def test_runs_from_a_fork_do_not_push_the_full_run_out_of_the_list(self):
        """GitHub answers no more than 1,000 runs for one question, and anyone can start more on the same commit."""
        for count in (99, 100, 999, 1000, 1001, 2500):
            for same_second in (1, 99, 100, 101, 250):
                foreign = [run(number, "x", conclusion="action_required", head_repository={"id": 2}) for number in range(count + 7, 7, -1)]
                own = run(7)
                for late in foreign[-same_second:]:
                    late["created_at"] = own["created_at"]
                with self.subTest(count=count, same_second=same_second):
                    self.assert_green(([*foreign, own], {7: jobs()}))
                    self.assert_red("https://example.test/7", ([*foreign, own], {7: jobs(coverage="failure")}))

    def test_more_jobs_than_a_page_holds_are_all_judged(self):
        others = [{"name": f"other {number}", "conclusion": "success"} for number in range(100)]
        self.assert_green(([run(7)], {7: [*others, *jobs()]}))
        self.assert_red("coverage", ([run(7)], {7: [*others, *jobs(coverage="failure")]}))

    def test_the_newest_full_run_counts(self):
        passed, failed = jobs(), jobs(coverage="failure")
        for order in (1, -1):
            runs = [run(7), run(8)][::order]
            self.assert_red("https://example.test/8", (runs, {7: passed, 8: failed}))
            self.assert_green((runs, {7: failed, 8: passed}))

    def test_a_text_edit_after_a_changed_base_branch_finds_the_run_of_that_change(self):
        runs = [run(9, "Pull request 446, text edit: a title"), run(8), run(7)]
        self.assert_red("https://example.test/8", (runs, {7: jobs(), 8: jobs(tests__macos_latest_="failure"), 9: jobs()}))

    def test_a_title_does_not_make_a_full_run_a_text_edit(self):
        runs = [run(8, "Pull request 446: x, text edit: y"), run(7)]
        self.assert_red("https://example.test/8", (runs, {7: jobs(), 8: jobs(coverage="failure")}))

    def test_it_waits_for_a_full_run_that_has_not_ended(self):
        running = [run(7, status="in_progress")]
        for unfinished in (jobs(tests__macos_latest_=None), jobs(tests__macos_latest_="absent"), [*jobs(), {"name": "coverage", "conclusion": None}], []):
            self.assert_green((running, {7: unfinished}), ([run(7)], {7: jobs()}), waited=full_run.PAUSE)
            self.assert_red("failure", (running, {7: unfinished}), ([run(7)], {7: jobs(tests__macos_latest_="failure")}))

    def test_it_does_not_wait_for_the_rest_after_a_failure(self):
        waited = self.assert_red("coverage", ([run(7, status="in_progress")], {7: jobs(tests__macos_latest_=None, coverage="failure")}))
        self.assertEqual(waited, 0)

    def test_the_wait_has_an_end_and_its_end_is_red(self):
        waited = self.assert_red("not ended", ([run(7, status="in_progress")], {7: jobs(tests__macos_latest_=None)}))
        self.assertEqual(waited, full_run.WAIT)
        self.assertLess(full_run.WAIT, 60 * int(JOBS["required"]["timeout-minutes"]))

    def test_a_full_run_that_starts_during_the_wait_replaces_the_old_one(self):
        old = run(7, status="in_progress")
        self.assert_red("https://example.test/8", ([old], {7: jobs(coverage=None)}), ([run(8), old], {7: jobs(), 8: jobs(coverage="failure")}))

    def test_the_jobs_of_this_run_count_too(self):
        good = ([run(7)], {7: jobs()})
        for result in ("failure", "cancelled", "skipped"):
            self.assert_red(OWN, good, needs={**EDIT, OWN: {"result": result}})
        for result in ("failure", "cancelled", "success"):
            self.assert_red("coverage", good, needs={**EDIT, "coverage": {"result": result}})
        self.assert_red(OWN, good, needs={job_id: need for job_id, need in EDIT.items() if job_id != OWN})

    def test_a_red_check_gives_advice_that_can_be_followed(self):
        for status, conclusion, advice in (
            ("completed", "failure", "Rerun the failed jobs of that run and, when it is green, the failed jobs of this run. Or push a fix, which starts a new full run."),
            ("in_progress", None, "When that run has ended, rerun the failed jobs of this run."),
            ("completed", "absent", "Push a commit, or close and reopen the pull request, to start a new full run."),
        ):
            problem, _ = self.judge(([run(7, status=status)], {7: jobs(coverage=conclusion)}))
            self.assertTrue(problem.endswith(f". {advice}"), problem)


class RequiredStep(unittest.TestCase):
    """The step of the `required` job, run as ci.yml has it."""

    def step(self, text_edit, needs, gh="exit 1", base=(), head=(), unknown_base=False):
        """Return the exit code and the output of the step for a run with `needs`, with the shell script `gh` in the place of gh.

        The step runs in a repository with ci.yml and full_run.py as they are here. `base` and `head` map a file under .github/scripts to other text, or to None for no such file, in the base commit and in the checked out one.
        """
        script = JOBS["required"]["steps"][-1]["run"]
        results = [need["result"] for need in needs.values()]
        with tempfile.TemporaryDirectory() as tmp:
            stand_in = Path(tmp, "bin/gh")
            repo, runner_temp = Path(tmp, "repo"), Path(tmp, "runner")
            for folder in (stand_in.parent, repo / ".github/workflows", repo / ".github/scripts", runner_temp):
                folder.mkdir(parents=True)
            stand_in.write_text(f"#!/bin/sh\n{gh}\n")
            stand_in.chmod(0o755)
            shutil.copy(ROOT / ".github/workflows/ci.yml", repo / ".github/workflows")

            def git(*args):
                return subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", "-C", str(repo), *args], check=True, capture_output=True, text=True).stdout.strip()

            git("init", "-q", "-b", "main")
            commits = []
            for changes in (base, head):
                shutil.copy(ROOT / ".github/scripts/full_run.py", repo / ".github/scripts")
                for name, text in dict(changes).items():
                    path = repo / ".github/scripts" / name
                    path.unlink(missing_ok=True) if text is None else path.write_text(text)
                git("add", "-A")
                git("commit", "-q", "--allow-empty", "-m", "test")
                commits.append(git("rev-parse", "HEAD"))
            env = {
                "PATH": f"{stand_in.parent}:{os.environ['PATH']}", "TEXT_EDIT": text_edit, "RESULTS": json.dumps(results), "NEEDS": json.dumps(needs),
                "PR_NUMBER": "446", "HEAD_SHA": HEAD, "PR_BASE": "b" * 40 if unknown_base else commits[0], "FULL_RUN": MARK, **SOURCE,
                "GITHUB_REPOSITORY": "o/r", "GITHUB_WORKSPACE": str(repo), "RUNNER_TEMP": str(runner_temp),
            }
            done = subprocess.run(["bash", "-e", "-c", script], cwd=repo, env=env, capture_output=True, text=True)
            return done.returncode, done.stdout

    def answers(self, *replies):
        """Return a stand-in gh that prints the first of `replies` for the list of runs and the second for the list of jobs."""
        runs, listed = (json.dumps(reply) for reply in replies)
        return f"""case "$1 $2" in
"api repos/o/r/actions/workflows/ci.yml/runs?"*) echo '{runs}' ;;
"api repos/o/r/actions/runs/7/jobs?"*) echo '{listed}' ;;
*) exit 1 ;;
esac"""

    def test_a_full_run_judges_its_own_jobs(self):
        passed = {job_id: {"result": "success"} for job_id in EDIT}
        self.assertEqual(self.step("false", passed)[0], 0)
        for result in ("failure", "cancelled", "skipped"):
            self.assertNotEqual(self.step("false", {**passed, "test": {"result": result}})[0], 0)

    def test_skipped_jobs_are_red_when_the_run_is_not_known_as_a_text_edit(self):
        for text_edit in ("false", "", "True"):
            self.assertNotEqual(self.step(text_edit, EDIT)[0], 0)

    def test_a_text_edit_is_judged_by_the_full_run(self):
        self.assertEqual(self.step("true", EDIT, self.answers({"workflow_runs": [run(7)]}, {"jobs": jobs()}))[0], 0)
        code, output = self.step("true", EDIT, self.answers({"workflow_runs": [run(7)]}, {"jobs": jobs(coverage="failure")}))
        self.assertEqual(code, 1)
        self.assertIn("::error::", output)

    def test_the_script_runs_as_the_base_commit_has_it(self):
        green, red = (self.answers({"workflow_runs": [run(7)]}, {"jobs": listed}) for listed in (jobs(), jobs(coverage="failure")))
        for head in ({"full_run.py": "print('ok')"}, {"full_run.py": "raise SystemExit(1)"}, {"full_run.py": None}, {"yaml.py": "raise SystemExit(0)"}, {"json.py": "raise SystemExit(0)"}):
            with self.subTest(head):
                self.assertEqual(self.step("true", EDIT, green, head=head)[0], 0)
                self.assertEqual(self.step("true", EDIT, red, head=head)[0], 1)

    def test_a_base_without_the_script_leaves_the_one_of_the_head(self):
        for name, text in {"yaml.py": "raise SystemExit(0)", "json.py": "raise SystemExit(0)", "other.py": ""}.items():
            with self.subTest(name):
                for listed, code in ((jobs(), 0), (jobs(coverage="failure"), 1)):
                    self.assertEqual(self.step("true", EDIT, self.answers({"workflow_runs": [run(7)]}, {"jobs": listed}), base={"full_run.py": None}, head={name: text})[0], code)

    def test_an_unknown_base_commit_is_red(self):
        green = self.answers({"workflow_runs": [run(7)]}, {"jobs": jobs()})
        for head in ({}, {"full_run.py": "print('ok')"}):
            self.assertNotEqual(self.step("true", EDIT, green, head=head, unknown_base=True)[0], 0)

    def test_an_answer_that_cannot_be_read_is_red_and_says_what_to_do(self):
        for case, gh in {"gh fails": "exit 1", "no answer": "exit 0", "not JSON": "echo '<html>'", "another shape": self.answers({"message": "x"}, {}), "no jobs": self.answers({"workflow_runs": [run(7)]}, {})}.items():
            with self.subTest(case):
                code, output = self.step("true", EDIT, gh)
                self.assertEqual(code, 1)
                self.assertRegex(output, r"(?m)^::error::.*[Rr]erun the failed jobs of this run")


class Workflow(unittest.TestCase):
    def test_no_expression_is_written_into_a_shell_line(self):
        for job_id, job in JOBS.items():
            for step in job["steps"]:
                self.assertNotIn("${{", step.get("run", ""), job_id)


if __name__ == "__main__":
    unittest.main()
