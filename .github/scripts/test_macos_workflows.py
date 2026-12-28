#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them, and that the two required checks of the project's own CI are posted as ADR-0021 decision 7 says, by comparing the workflows with one expected value.

EXPECTED holds the settings of ci.yml, fail-before-pass.yml, nightly-macos.yml and release.yml, and every job of them: whole for a job that runs the macOS tests or chooses whether they run, acts on their result or posts a check that every merge needs, the name and the runner for a job on plain `ubuntu-latest`, and everything but the steps for any other job. Anything that differs from it is a problem: a key, a value, a step or a job, known or not. YAML comments do not count; every line of a `run` block does, a shell comment included. A wanted change of these parts also changes EXPECTED in the same pull request, where the reviewer sees it: a new Linux job takes one line there. The check does not protect against a change of both.

In every workflow file a key that is written twice is a problem, and so is a file that the check cannot read as a workflow. A file that takes longer than SECONDS to judge is reported too. In a workflow that EXPECTED does not hold, so is a job whose id or name can read as a check of REQUIRED. The check reads the job ids and names in the workflow files only: it does not see a check that a workflow creates through GitHub's API.
"""
import difflib
import json
import re
import signal
import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"
# One expression of GitHub; a `}}` inside its quoted text does not end it.
EXPRESSION = re.compile(r"\$\{\{(?:'[^']*'|[^'])*?\}\}")
# The checks that the ruleset of the default branch requires, each with the workflow that posts it.
REQUIRED = {"required": "ci.yml", "fail before pass": "fail-before-pass.yml"}
# The step of both that compares the branch where case counts.
EXACT = "Fail for a branch named main in another case"
# The longest time to judge one file; a usual run takes less than one second for all of them.
SECONDS = 20


class Loader(yaml.BaseLoader):
    """A loader that keeps every value as text, so that `on` stays a key, and refuses a key that is written twice."""

    def construct_mapping(self, node, deep=False):
        """Return the mapping of `node`; like GitHub, treat upper and lower case of a key alike when looking for a second one."""
        seen = set()
        for key, _ in node.value:
            text = str(key.value).casefold()
            if text in seen:
                raise yaml.constructor.ConstructorError(None, None, f"the key {key.value!r} is written twice", key.start_mark)
            seen.add(text)
        return super().construct_mapping(node, deep)


def parse(text):
    """Return the YAML `text` with every value as text; raise yaml.YAMLError when it is not valid or holds a key twice."""
    return yaml.load(text, Loader=Loader)


EXPECTED = parse(r"""
ci.yml:
  name: CI
  on:
    pull_request:
      types: [opened, synchronize, reopened]
    push:
      branches: [main]
    workflow_dispatch:
  permissions: &permissions
    contents: read
  concurrency:
    group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.run_id }}
    cancel-in-progress: ${{ github.event_name == 'pull_request' }}
  env: &env
    CARGO_TERM_COLOR: always
  jobs:
    fmt: {name: formatting, runs-on: ubuntu-latest}
    clippy: {name: clippy, runs-on: ubuntu-latest}
    deny: {name: cargo-deny, runs-on: ubuntu-latest}
    coverage: {name: coverage, runs-on: ubuntu-latest}
    harness-paths: {name: harness paths, runs-on: ubuntu-latest}
    loaded-reruns: {name: loaded reruns, runs-on: ubuntu-latest}
    mutants: {name: "mutation testing (advisory, ${{ matrix.shard }} of 3)", runs-on: ubuntu-latest}
    money-loss-exemptions: {name: money-loss exemptions, runs-on: ubuntu-latest}
    test:
      name: tests (${{ matrix.os }})
      needs: test-systems
      strategy:
        fail-fast: false
        matrix:
          os: ${{ fromJSON(needs.test-systems.outputs.systems) }}
      runs-on: ${{ matrix.os }}
      timeout-minutes: 30
      steps:
        - &checkout
          uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
          with:
            persist-credentials: false
        - &compiler
          name: Install the pinned compiler
          run: rustup toolchain install
        - &cache
          uses: actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9
          with:
            path: |
              ~/.cargo/registry/index/
              ~/.cargo/registry/cache/
              ~/.cargo/git/db/
              target/
            key: ${{ runner.os }}-${{ github.job }}-${{ hashFiles('rust-toolchain.toml', 'Cargo.lock') }}
        - &tests
          name: Run the tests and refuse a test ignored with no reason
          shell: bash
          run: |
            log="$(mktemp)"
            rc=0
            cargo test --locked -- --color never > "$log" 2>&1 || rc=$?
            cat "$log"
            if [ "$rc" -ne 0 ]; then
              exit "$rc"
            fi
            found=0
            grep -E '\.\.\. ignored$' "$log" || found=$?
            if [ "$found" -eq 0 ]; then
              echo "::error::The test run reports a test as ignored with no reason. Give an ignored test a reason, and fence a documentation test no_run or text instead of ignore (ADR-0026 decision 20)."
              exit 1
            elif [ "$found" -ne 1 ]; then
              echo "::error::The test output could not be read."
              exit 2
            fi
        - name: Check that every required test exists
          if: runner.os == 'Linux'
          run: |
            python3 .github/scripts/test_required_tests.py
            cargo test --locked --no-run --message-format=json > "$RUNNER_TEMP/test-build.json"
            python3 .github/scripts/required_tests.py .github/required-tests.txt "$RUNNER_TEMP/test-build.json"
        - &hooks
          name: Test the local hooks
          shell: bash
          run: |
            RUSTUP_TOOLCHAIN="$(rustup show active-toolchain | cut -d ' ' -f 1)"
            export RUSTUP_TOOLCHAIN
            bash .claude/hooks/test-hooks.sh
    test-systems:
      name: systems to test
      runs-on: ubuntu-latest
      timeout-minutes: 10
      outputs:
        systems: ${{ steps.pick.outputs.systems }}
      steps:
        - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
          with:
            persist-credentials: false
            fetch-depth: 0
        - name: Test the choice of systems
          run: python3 .github/scripts/test_mac_needed.py
        - name: Choose the systems the tests run on
          id: pick
          env:
            EVENT: ${{ github.event_name }}
            PR_BASE: ${{ github.event.pull_request.base.sha }}
            PR_HEAD: ${{ github.event.pull_request.head.sha }}
          run: |
            systems='["ubuntu-latest", "macos-latest"]'
            script=.github/scripts/mac_needed.py
            if [ "$EVENT" = pull_request ] && git cat-file -e "$PR_BASE:$script" 2>/dev/null; then
              folder="$(mktemp -d)"
              git show "$PR_BASE:$script" > "$folder/mac_needed.py"
              git show "$PR_BASE:.github/scripts/harness_paths.py" > "$folder/harness_paths.py"
              systems="$(python3 -B "$folder/mac_needed.py" "$PR_BASE" "$PR_HEAD")"
            fi
            echo "systems=$systems" | tee -a "$GITHUB_OUTPUT"
    scaling:
      name: scaling tests (advisory, ${{ matrix.os }})
      strategy:
        fail-fast: false
        matrix:
          os: [ubuntu-latest]
      runs-on: ${{ matrix.os }}
      continue-on-error: true
      timeout-minutes: 45
    required:
      name: ${{ (github.base_ref == 'main' || github.ref == 'refs/heads/main') && 'required' || format('required for {0}', github.base_ref || github.ref_name) }}
      if: always()
      needs: [fmt, clippy, test, deny, coverage, harness-paths, loaded-reruns, money-loss-exemptions]
      runs-on: ubuntu-latest
      timeout-minutes: 20
      steps:
        - name: Fail for a branch named main in another case
          if: github.base_ref == 'main' || github.ref == 'refs/heads/main'
          env:
            BASE: ${{ github.base_ref }}
            REF: ${{ github.ref }}
          run: '[ "$BASE" = main ] || [ "$REF" = refs/heads/main ]'
        - name: Fail unless every needed job succeeded
          env:
            RESULTS: ${{ toJSON(needs.*.result) }}
          run: |
            echo "$RESULTS"
            echo "$RESULTS" | jq -e 'all(. == "success")'
fail-before-pass.yml:
  name: Fail before pass
  on:
    pull_request:
      types: [opened, synchronize, reopened, edited]
    push:
      branches: [main]
    workflow_dispatch:
  permissions: *permissions
  concurrency:
    group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.run_id }}
    cancel-in-progress: ${{ github.event_name == 'pull_request' }}
  env: *env
  jobs:
    fail-before-pass:
      name: ${{ (github.base_ref == 'main' || github.ref == 'refs/heads/main') && 'fail before pass' || format('fail before pass for {0}', github.base_ref || github.ref_name) }}
      runs-on: ubuntu-latest
      timeout-minutes: 30
      permissions:
        contents: read
        issues: read
        pull-requests: read
      steps:
        - name: Fail for a branch named main in another case
          if: github.base_ref == 'main' || github.ref == 'refs/heads/main'
          env:
            BASE: ${{ github.base_ref }}
            REF: ${{ github.ref }}
          run: '[ "$BASE" = main ] || [ "$REF" = refs/heads/main ]'
        - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
          with:
            persist-credentials: false
            fetch-depth: 0
        - name: Take the check as the base commit has it
          id: script
          if: github.event_name == 'pull_request'
          env:
            PR_BASE: ${{ github.event.pull_request.base.sha }}
            GH_TOKEN: ${{ github.token }}
            PR_BRANCH: ${{ github.head_ref }}
            PR_HEAD: ${{ github.event.pull_request.head.sha }}
            PR_NUMBER: ${{ github.event.pull_request.number }}
          run: |
            script=.github/scripts/fail_before_pass.py
            if ! git diff --quiet "$PR_BASE...$PR_HEAD" -- "$script" .github/scripts/test_fail_before_pass.py; then
              echo "tests=true" >> "$GITHUB_OUTPUT"
            fi
            gh pr view "$PR_NUMBER" --repo "$GITHUB_REPOSITORY" --json body -q .body > "$RUNNER_TEMP/pr-body"
            if git cat-file -e "$PR_BASE:$script" 2>/dev/null; then
              echo "Running $script as the base commit $PR_BASE has it."
              git show "$PR_BASE:$script" > "$RUNNER_TEMP/fail_before_pass.py"
            else
              echo "Running $script as the head commit has it."
              cp "$script" "$RUNNER_TEMP/fail_before_pass.py"
            fi
            BASE_SHA="$PR_BASE" HEAD_SHA="$PR_HEAD" PR_BODY="$(cat "$RUNNER_TEMP/pr-body")" python3 "$RUNNER_TEMP/fail_before_pass.py" --trigger-only
        - name: Test the fail-before-pass check
          if: github.event_name != 'pull_request' || steps.script.outputs.tests == 'true'
          run: python3 .github/scripts/test_fail_before_pass.py
        - name: Install the pinned compiler
          if: steps.script.outputs.triggered == 'true'
          run: rustup toolchain install
        - uses: actions/cache/restore@55cc8345863c7cc4c66a329aec7e433d2d1c52a9
          if: steps.script.outputs.triggered == 'true'
          with:
            path: |
              ~/.cargo/registry/index/
              ~/.cargo/registry/cache/
              ~/.cargo/git/db/
              target/
            key: ${{ runner.os }}-test-${{ hashFiles('rust-toolchain.toml', 'Cargo.lock') }}
        - name: Check that each new test fails on the old code and passes on the new
          if: steps.script.outputs.triggered == 'true'
          env:
            BASE_SHA: ${{ github.event.pull_request.base.sha }}
            HEAD_SHA: ${{ github.event.pull_request.head.sha }}
            PR_BRANCH: ${{ github.head_ref }}
            TICKET_LABELS: ${{ steps.script.outputs.labels }}
          run: PR_BODY="$(cat "$RUNNER_TEMP/pr-body")" python3 "$RUNNER_TEMP/fail_before_pass.py"
nightly-macos.yml:
  name: Nightly macOS tests
  on:
    schedule:
      - cron: "41 4 * * *"
    workflow_dispatch:
  permissions: *permissions
  concurrency:
    group: nightly-macos
    cancel-in-progress: false
  env: *env
  jobs:
    tests:
      name: tests (macos-latest)
      runs-on: macos-latest
      timeout-minutes: 45
      steps: [*checkout, *compiler, *cache, *tests, *hooks]
release.yml:
  name: Release
  on:
    push:
      tags: ["v*"]
  permissions: *permissions
  concurrency:
    group: ${{ github.workflow }}-${{ github.ref }}
    cancel-in-progress: false
  jobs:
    guard: {name: tag on the default branch, runs-on: ubuntu-latest}
    money-loss: {name: no open money-loss ticket that is not accepted, runs-on: ubuntu-latest}
    publish: {name: publish, runs-on: ubuntu-latest}
    macos-tests:
      name: tests (macos-latest)
      needs: [guard, money-loss]
      runs-on: macos-latest
      timeout-minutes: 30
      steps:
        - &checkout-tag
          uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
          with:
            ref: ${{ github.sha }}
            persist-credentials: false
        - *compiler
        - *tests
        - *hooks
    build:
      name: build (${{ matrix.target }})
      needs: [guard, money-loss, macos-tests]
      strategy:
        matrix:
          include:
            - {target: aarch64-apple-darwin, os: macos-latest}
            - {target: x86_64-unknown-linux-gnu, os: ubuntu-22.04}
            - {target: aarch64-unknown-linux-gnu, os: ubuntu-22.04-arm}
      runs-on: ${{ matrix.os }}
      timeout-minutes: 30
      steps:
        - *checkout-tag
        - *compiler
        - name: Record the C library the program links against
          if: runner.os == 'Linux'
          run: ldd --version | head -n 1
        - name: Build the release program
          env:
            BAGANG_RELEASE_BUILD: "1"
            TARGET: ${{ matrix.target }}
          run: cargo build --release --locked --target "$TARGET"
        - name: Pack the archive
          env:
            COPYFILE_DISABLE: "1"
            TAG: ${{ github.ref_name }}
            TARGET: ${{ matrix.target }}
          run: |
            name="bagang-$TAG-$TARGET"
            mkdir "$name"
            cp "target/$TARGET/release/bagang" LICENSE README.md "$name/"
            tar -czf "$name.tar.gz" "$name"
            echo "ARCHIVE=$name.tar.gz" >> "$GITHUB_ENV"
        - uses: actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9
          with:
            name: archive-${{ matrix.target }}
            path: ${{ env.ARCHIVE }}
            if-no-files-found: error
""")


def compared(name, workflow):
    """Return the part of `workflow` that EXPECTED[name] covers.

    A job that has steps in EXPECTED is kept whole. Any other job keeps only its name and its runner when it runs on plain `ubuntu-latest`, and everything but its steps otherwise. No job is left out.
    """
    jobs = {}
    for job_id, job in workflow.get("jobs", {}).items():
        if "steps" not in EXPECTED[name]["jobs"].get(job_id, {}):
            if job.get("runs-on") == "ubuntu-latest":
                job = {key: job[key] for key in ("name", "runs-on") if key in job}
            else:
                job = {key: value for key, value in job.items() if key != "steps"}
        jobs[job_id] = job
    return {**workflow, "jobs": jobs}


def differences(name, workflow):
    """Return a diff, as a list of lines, from EXPECTED[name] to `workflow`; it is empty when they agree."""
    sides = (EXPECTED[name], compared(name, workflow))
    texts = [json.dumps(side, indent=2, sort_keys=True).splitlines() for side in sides]
    return list(difflib.unified_diff(*texts, "expected", name, lineterm=""))


def can_read(text, check):
    """Return whether GitHub can show `text`, the id or the name of a job, as the name `check`. Spaces and case do not count, and each expression stands for any text."""
    pattern = ".*".join(re.escape("".join(part.split())) for part in EXPRESSION.split(text))
    # Neighbouring expressions become one `.*`: a long row of `.*` takes very long to match.
    return re.fullmatch(re.sub(r"(?:\.\*)+", ".*", pattern), "".join(check.split()), re.IGNORECASE) is not None


def out_of_time(signum, frame):
    """Stop judging a file that takes longer than SECONDS."""
    raise TimeoutError(f"it takes longer than {SECONDS} seconds")


def problems(path):
    """Return what is wrong with the workflow file at `path`, as a list of lines. An error while the file is read or judged is one of them, whatever its kind, so that every file is reported."""
    signal.signal(signal.SIGALRM, out_of_time)
    signal.alarm(SECONDS)
    try:
        workflow = parse(path.read_text())
        if path.name in EXPECTED:
            return differences(path.name, workflow)
        return [f"{path.name}: the job {job_id} has an id or a name that can read `{check}`" for job_id, job in workflow["jobs"].items() for check in REQUIRED if can_read(job_id, check) or can_read(job.get("name", ""), check)]
    except Exception as error:
        return [" ".join(f"{path.name}: the check cannot read this file as a workflow: {type(error).__name__}: {error}".split())]
    finally:
        signal.alarm(0)


if __name__ == "__main__":
    paths = {WORKFLOWS / name for name in EXPECTED} | set(WORKFLOWS.glob("*.y*ml"))
    failures = [line for path in sorted(paths) for line in problems(path)]
    print("\n".join(failures) if failures else "ok")
    sys.exit(1 if failures else 0)
