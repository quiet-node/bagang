#!/usr/bin/env python3
"""Check that the macOS tests run where ADR-0026 decision 22 puts them, by comparing the workflows with one expected value.

EXPECTED holds the settings of each workflow, the jobs that run the macOS tests or act on their result, and the settings of any other job that does not run on plain `ubuntu-latest`. Anything that differs from it is a problem: a key, a value, a step or a job, known or not. Comments do not count. A wanted change of these parts also changes EXPECTED in the same pull request, where the reviewer sees it; the check does not protect against a change of both.
"""
import difflib
import json
import sys
from pathlib import Path

import yaml

WORKFLOWS = Path(__file__).resolve().parents[1] / "workflows"


def parse(text):
    """Return the YAML `text` with every value as text, so that `on` stays a key."""
    return yaml.load(text, Loader=yaml.BaseLoader)


EXPECTED = parse(r"""
ci.yml:
  name: CI
  on:
    pull_request:
      types: [opened, synchronize, reopened, edited]
    push:
      branches: [main]
    workflow_dispatch:
  permissions: &permissions
    contents: read
  concurrency:
    group: ${{ github.workflow }}-${{ github.event.pull_request.number || github.run_id }}-${{ github.event.action == 'edited' }}
    cancel-in-progress: ${{ github.event_name == 'pull_request' }}
  env: &env
    CARGO_TERM_COLOR: always
  jobs:
    test:
      name: tests (${{ matrix.os }})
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
      timeout-minutes: 20
      steps:
        - name: Fail unless every needed job succeeded
          env:
            RESULTS: ${{ toJSON(needs.*.result) }}
          run: |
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

    A job that has steps in EXPECTED is kept whole. Any other job is left out when it runs on plain `ubuntu-latest`, and is kept without its steps otherwise.
    """
    if not isinstance(workflow.get("jobs"), dict):
        return workflow
    jobs = {}
    for job_name, job in workflow["jobs"].items():
        if isinstance(job, dict) and "steps" not in EXPECTED[name]["jobs"].get(job_name, {}):
            if job.get("runs-on") == "ubuntu-latest":
                continue
            job = {key: value for key, value in job.items() if key != "steps"}
        jobs[job_name] = job
    return {**workflow, "jobs": jobs}


def differences(name, workflow):
    """Return a diff, as a list of lines, from EXPECTED[name] to `workflow`; it is empty when they agree."""
    sides = (EXPECTED[name], compared(name, workflow))
    texts = [json.dumps(side, indent=2, sort_keys=True).splitlines() for side in sides]
    return list(difflib.unified_diff(*texts, "expected", name, lineterm=""))


if __name__ == "__main__":
    failures = [line for name in EXPECTED for line in differences(name, parse((WORKFLOWS / name).read_text()))]
    print("\n".join(failures) if failures else "ok")
    sys.exit(1 if failures else 0)
