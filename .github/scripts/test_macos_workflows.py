#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them, by comparing the workflows with one expected value.

EXPECTED holds the settings of ci.yml, nightly-macos.yml and release.yml, and every job of them: whole for a job that runs the macOS tests or acts on their result, the name, the runner and the condition for a job on plain `ubuntu-latest`, and everything but the steps for any other job. Anything that differs from it is a problem: a key, a value, a step or a job, known or not. YAML comments do not count; every line of a `run` block does, a shell comment included. A wanted change of these parts also changes EXPECTED in the same pull request, where the reviewer sees it: a new Linux job takes one line there. The check does not protect against a change of both.

In every workflow file a key that is written twice is a problem, and so is a file that the check cannot read as a workflow. A file that takes longer than SECONDS to judge is reported too. In a workflow that EXPECTED does not hold, so is a job whose id or name can read `required`, the check that every merge needs. The check reads the job ids and names in the workflow files only: it does not see a check that a workflow creates through GitHub's API.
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
  run-name: "${{ github.event_name == 'pull_request' && format('Pull request {0}{1}: {2}', github.event.pull_request.number, (github.event.action == 'edited' && !github.event.changes.base) && ', text edit' || '', github.event.pull_request.title) || '' }}"
  on:
    pull_request:
      types: [opened, synchronize, reopened, edited]
    push:
      branches: [main]
    workflow_dispatch:
  permissions: &permissions
    contents: read
  concurrency:
    group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.run_id }}-${{ github.event.action == 'edited' && !github.event.changes.base }}
    cancel-in-progress: ${{ github.event_name == 'pull_request' }}
  env: &env
    CARGO_TERM_COLOR: always
  jobs:
    fmt:
      name: formatting
      if: &full github.event.action != 'edited' || github.event.changes.base
      runs-on: ubuntu-latest
    clippy: {name: clippy, if: *full, runs-on: ubuntu-latest}
    deny: {name: cargo-deny, if: *full, runs-on: ubuntu-latest}
    coverage: {name: coverage, if: *full, runs-on: ubuntu-latest}
    harness-paths: {name: harness paths, if: *full, runs-on: ubuntu-latest}
    loaded-reruns: {name: loaded reruns, if: *full, runs-on: ubuntu-latest}
    fail-before-pass:
      name: "fail before pass${{ github.event_name == 'pull_request' && (github.event.action != 'edited' || github.event.changes.base) && format(' (full run of pull request {0} into {1})', github.event.pull_request.number, github.event.pull_request.base.ref) || '' }}"
      runs-on: ubuntu-latest
    mutants:
      name: mutation testing (advisory, ${{ matrix.shard }} of 3)
      if: github.event_name == 'pull_request' && (github.event.action != 'edited' || github.event.changes.base)
      runs-on: ubuntu-latest
    money-loss-exemptions: {name: money-loss exemptions, if: *full, runs-on: ubuntu-latest}
    test:
      name: tests (${{ matrix.os }})
      if: *full
      strategy:
        fail-fast: false
        matrix:
          os: [ubuntu-latest, macos-latest]
      runs-on: ${{ matrix.os }}
      timeout-minutes: 20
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
    scaling:
      name: scaling tests (advisory, ${{ matrix.os }})
      if: *full
      strategy:
        fail-fast: false
        matrix:
          os: [ubuntu-latest]
      runs-on: ${{ matrix.os }}
      continue-on-error: true
      timeout-minutes: 45
    required:
      name: required
      if: always()
      needs: [fmt, clippy, test, deny, coverage, harness-paths, loaded-reruns, fail-before-pass, money-loss-exemptions]
      runs-on: ubuntu-latest
      timeout-minutes: 70
      permissions:
        actions: read
        contents: read
      steps:
        - if: github.event.action == 'edited' && !github.event.changes.base
          uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1
          with:
            persist-credentials: false
            fetch-depth: 0
        - name: Fail unless every needed job succeeded
          env:
            FULL_RUN: fail before pass (full run of pull request ${{ github.event.pull_request.number }} into ${{ github.event.pull_request.base.ref }})
            GH_TOKEN: ${{ github.token }}
            HEAD_BRANCH: ${{ github.event.pull_request.head.ref }}
            HEAD_REPO: ${{ github.event.pull_request.head.repo.id }}
            HEAD_SHA: ${{ github.event.pull_request.head.sha }}
            NEEDS: ${{ toJSON(needs) }}
            PR_BASE: ${{ github.event.pull_request.base.sha }}
            PR_NUMBER: ${{ github.event.pull_request.number }}
            RESULTS: ${{ toJSON(needs.*.result) }}
            TEXT_EDIT: ${{ github.event.action == 'edited' && !github.event.changes.base }}
          run: |
            if [ "$TEXT_EDIT" = true ]; then
              script=.github/scripts/full_run.py
              git cat-file -e "$PR_BASE^{commit}"
              if git cat-file -e "$PR_BASE:$script" 2>/dev/null; then
                echo "Running $script as the base commit $PR_BASE has it."
                git show "$PR_BASE:$script" > "$RUNNER_TEMP/full_run.py"
              else
                echo "Running $script as the head commit has it."
                cp "$script" "$RUNNER_TEMP/full_run.py"
              fi
              exec python3 "$RUNNER_TEMP/full_run.py"
            fi
            echo "$RESULTS"
            echo "$RESULTS" | jq -e 'all(. == "success")'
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

    A job that has steps in EXPECTED is kept whole. Any other job keeps only its name, its runner and its condition when it runs on plain `ubuntu-latest`, and everything but its steps otherwise. No job is left out.
    """
    jobs = {}
    for job_id, job in workflow.get("jobs", {}).items():
        if "steps" not in EXPECTED[name]["jobs"].get(job_id, {}):
            if job.get("runs-on") == "ubuntu-latest":
                job = {key: job[key] for key in ("name", "runs-on", "if") if key in job}
            else:
                job = {key: value for key, value in job.items() if key != "steps"}
        jobs[job_id] = job
    return {**workflow, "jobs": jobs}


def differences(name, workflow):
    """Return a diff, as a list of lines, from EXPECTED[name] to `workflow`; it is empty when they agree."""
    sides = (EXPECTED[name], compared(name, workflow))
    texts = [json.dumps(side, indent=2, sort_keys=True).splitlines() for side in sides]
    return list(difflib.unified_diff(*texts, "expected", name, lineterm=""))


def can_read_required(text):
    """Return whether GitHub can show `text`, the id or the name of a job, as `required`. Spaces and case do not count, and each expression stands for any text."""
    pattern = ".*".join(re.escape("".join(part.split())) for part in EXPRESSION.split(text))
    # Neighbouring expressions become one `.*`: a long row of `.*` takes very long to match.
    return re.fullmatch(re.sub(r"(?:\.\*)+", ".*", pattern), "required", re.IGNORECASE) is not None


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
        return [f"{path.name}: the job {job_id} has an id or a name that can read `required`" for job_id, job in workflow["jobs"].items() if can_read_required(job_id) or can_read_required(job.get("name", ""))]
    except Exception as error:
        return [" ".join(f"{path.name}: the check cannot read this file as a workflow: {type(error).__name__}: {error}".split())]
    finally:
        signal.alarm(0)


if __name__ == "__main__":
    paths = {WORKFLOWS / name for name in EXPECTED} | set(WORKFLOWS.glob("*.y*ml"))
    failures = [line for path in sorted(paths) for line in problems(path)]
    print("\n".join(failures) if failures else "ok")
    sys.exit(1 if failures else 0)
