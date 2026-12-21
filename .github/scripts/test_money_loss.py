#!/usr/bin/env python3
"""Run money_loss.py against a table of cases, each with its own Rust files and a stub `gh`.

Usage: test_money_loss.py

Each case writes Rust files into a temporary repository root, and a stub `gh` program
that answers from a table of issues (number to state and labels). It runs the check from
that root with the stub first on PATH, and expects its exit code (0 passes, 1 names each
failure, 2 means the check could not run) and the text that the output must hold.
"""

import json
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

CHECK = Path(__file__).resolve().with_name("money_loss.py")

STUB = """#!/usr/bin/env python3
import json, sys
data = json.load(open(__file__ + ".json"))
args = sys.argv[1:]
if data.get("broken"):
    print("HTTP 502: bad gateway", file=sys.stderr)
    sys.exit(1)
if args[:2] == ["issue", "view"]:
    issue = data["issues"].get(args[2])
    if issue is None:
        print("GraphQL: Could not resolve to an issue or pull request with the number of "
              + args[2] + ". (repository.issue)", file=sys.stderr)
        sys.exit(1)
    print(data.get("view_output") or json.dumps({"state": issue["state"], "labels": [{"name": n} for n in issue["labels"]],
                                                                  "url": "https://github.com/o/r/" + ("pull/" if issue.get("pull") else "issues/") + args[2]}))
elif args[:2] == ["issue", "list"]:
    assert args[2:5] == ["--label", "money-loss", "--state"] and args[5] == "open", args
    print(data.get("list_output") or json.dumps(
        [{"number": int(n)} for n, i in data["issues"].items() if i["state"] == "OPEN" and "money-loss" in i["labels"] and not i.get("pull")]))
else:
    sys.exit("unexpected gh arguments: " + repr(args))
"""

OPEN_LOSS = {"state": "OPEN", "labels": ["money-loss", "bug"]}
ISSUES = {
    "10": OPEN_LOSS,
    "11": {"state": "OPEN", "labels": ["money-loss"]},
    "20": {"state": "CLOSED", "labels": ["money-loss"]},
    "30": {"state": "OPEN", "labels": ["bug"]},
    "40": {"state": "OPEN", "labels": ["money-loss"], "pull": True},
}
CALL = 'exempt_until_fixed({}, "a known money bug", true)'

# Each case: name, files, issues, expected exit code, texts the output must hold.
EXEMPTION_CASES = [
    ("open issue with the label", {"src/a.rs": CALL.format(10)}, ISSUES, 0, ["Checked 1 exemption(s)."]),
    ("no call at all", {"src/a.rs": "fn main() {}\n"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("closed issue", {"src/a.rs": CALL.format(20)}, ISSUES, 1, ["src/a.rs:1", "#20", "is not open (state CLOSED)"]),
    ("missing issue", {"src/a.rs": CALL.format(99)}, ISSUES, 1, ["#99", "does not exist"]),
    ("open issue without the label", {"src/a.rs": CALL.format(30)}, ISSUES, 1, ["#30", "does not carry the label money-loss"]),
    ("a pull request number", {"src/a.rs": CALL.format(40)}, ISSUES, 1, ["#40", "is a pull request, not an issue"]),
    ("no literal: a variable", {"src/a.rs": "exempt_until_fixed(issue, \"r\", true)"}, ISSUES, 1, ["no integer literal"]),
    ("no literal: a negative number", {"src/a.rs": "exempt_until_fixed(-1, \"r\", true)"}, ISSUES, 1, ["no integer literal"]),
    ("no literal: a suffixed number", {"src/a.rs": "exempt_until_fixed(10_u32, \"r\", true)"}, ISSUES, 1, ["no integer literal"]),
    ("call with nothing in it", {"src/a.rs": "exempt_until_fixed()"}, ISSUES, 1, ["no integer literal"]),
    ("wrapped onto the next line", {"src/a.rs": "exempt_until_fixed(\n    20,\n    \"r\",\n    true,\n)"}, ISSUES, 1, ["src/a.rs:1", "#20"]),
    ("wrapped after the name", {"tests/t.rs": "x\nexempt_until_fixed\n(\n10, \"r\", true)"}, ISSUES, 0, ["Checked 1 exemption(s)."]),
    ("line number of a later call", {"src/a.rs": "a\nb\n" + CALL.format(20)}, ISSUES, 1, ["src/a.rs:3"]),
    ("a comment is not a call", {"src/a.rs": "// exempt_until_fixed(20, ...)\n/// exempt_until_fixed(x)\n"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a use line is not a call", {"src/a.rs": "use super::exempt_until_fixed;\n"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("another name is not a call", {"src/a.rs": "not_exempt_until_fixed(20, 1)"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("the helper file is left out", {"src/testing.rs": CALL.format(99), "src/a.rs": "fn a() {}"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("the helper's own test file is left out", {"src/testing/tests.rs": CALL.format(99)}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("another file in src/testing is searched", {"src/testing/skip.rs": "super::exempt_until_fixed(20, r, a)"}, ISSUES, 1, ["src/testing/skip.rs:1", "#20"]),
    ("a wrapper in src/testing with a fake ticket", {"src/testing/skip.rs": "super::exempt_until_fixed(1, r, a)"}, {"issues": {}}, 1, ["#1", "does not exist"]),
    ("a use of the helper in a new src/testing file", {"src/testing/skip.rs": "use super::exempt_until_fixed as skip;"}, ISSUES, 1, ["renamed with `as`"]),
    ("include! is refused", {"src/lib.rs": 'include!("calls.in");'}, ISSUES, 1, ["src/lib.rs:1", "`include`"]),
    ("include! in a macro path is refused", {"tests/t.rs": 'std::include ! ("x.in");'}, ISSUES, 1, ["`include`"]),
    ("a path attribute is refused", {"src/lib.rs": '#[path = "../extra/more.rs"] mod more;'}, ISSUES, 1, ["#[path]"]),
    ("a spaced path attribute is refused", {"src/lib.rs": '# [ path = "x.rs" ]\nmod more;'}, ISSUES, 1, ["#[path]"]),
    ("the name include as a variable is refused", {"src/lib.rs": "fn f(include: bool, x: bool) -> bool { include != x }"}, ISSUES, 1, ["`include`"]),
    ("include_str is not include", {"src/lib.rs": 'const A: &str = include_str!("a.txt"); const B: &[u8] = include_bytes!("b");'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a path attribute inside cfg_attr is refused", {"src/lib.rs": '#[cfg_attr(not(any()), path = "../extra/more.rs")]\nmod more;'}, ISSUES, 1, ["src/lib.rs:1", "#[path]"]),
    ("a path attribute inside an inner cfg_attr is refused", {"src/lib.rs": '#![cfg_attr(all(), path = "x.rs")]'}, ISSUES, 1, ["#[path]"]),
    ("include renamed with as is refused", {"src/lib.rs": 'use std::include as inc;\ninc!("../extra/more.in");'}, ISSUES, 1, ["`include`"]),
    ("include passed to a macro as a name", {"src/lib.rs": 'macro_rules! inc { ($n:ident) => { $n!("../extra/more.in"); } }\ninc!(include);'}, ISSUES, 1, ["src/lib.rs", "`include`"]),
    ("a raw identifier include", {"src/lib.rs": "let r#include = 1;"}, ISSUES, 1, ["`include`"]),
    ("an attribute built by a macro variable", {"src/lib.rs": 'macro_rules! m { ($m:meta) => { #[$m] mod more; } }\nm!(path = "../extra/x.rs");'}, ISSUES, 1, ["src/lib.rs:1", "attribute"]),
    ("a macro variable after the hash", {"src/lib.rs": "macro_rules! m { ($a:tt) => { # $a mod more; } }"}, ISSUES, 1, ["attribute"]),
    ("a bracket before the path in cfg_attr", {"src/lib.rs": '#[cfg_attr(all(), rustfmt::skip[x], path = "../extra/x.rs")]\nmod more;'}, ISSUES, 1, ["#[path]"]),
    ("an attribute that never closes cannot be read", {"src/lib.rs": "#[cfg_attr(all(), skip"}, ISSUES, 1, ["attribute"]),
    ("an attribute with a path argument is not a path attribute", {"src/lib.rs": '#[serde(path = "p")]\nstruct S;\n#[tokio::main(path = 1)]\nfn main() {}'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("ordinary attributes are fine", {"src/lib.rs": '#![allow(dead_code)]\n#[derive(Debug)]\n#[cfg(test)]\n#[cfg_attr(test, derive(Clone))]\nstruct S;'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("include in a comment or string is fine", {"src/lib.rs": '// include!("x");\nlet s = "#[path]";'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a deeper testing folder is searched", {"src/storage/testing/x.rs": CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a file in tests is searched", {"tests/engine/main.rs": CALL.format(30)}, ISSUES, 1, ["tests/engine/main.rs:1", "#30"]),
    ("a non-Rust file is left out", {"src/notes.txt": CALL.format(20)}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("each cause is named", {"src/a.rs": CALL.format(20) + "\n" + CALL.format(30) + "\nexempt_until_fixed(x)"}, ISSUES, 1,
     ["#20", "#30", "no integer literal"]),
    ("one issue cited twice is reported twice", {"src/a.rs": CALL.format(20), "src/b.rs": CALL.format(20)}, ISSUES, 1,
     ["src/a.rs:1", "src/b.rs:1"]),
    ("a string with // before the call", {"src/a.rs": 'let u = "http://x"; ' + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a call after a raw string with //", {"src/a.rs": 'let u = r#"a // "b" "#; ' + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a call after a char quote", {"src/a.rs": "let q = '\"'; let u = \"//\"; " + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a lifetime is not a char", {"src/a.rs": "fn a<'x>(v: &'x str) { // c\n" + CALL.format(20) + "}"}, ISSUES, 1, ["#20"]),
    ("a call in a string is not a call", {"src/a.rs": 'let s = "exempt_until_fixed(20, 1)";'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a call in a block comment is not a call", {"src/a.rs": "/* exempt_until_fixed(x) */ fn a() {}"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a nested block comment", {"src/a.rs": "/* a /* b */ exempt_until_fixed(x) */ fn a() {}"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("code after a block comment", {"src/a.rs": "/* a */ " + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a block comment keeps line numbers", {"src/a.rs": "/* a\nb */\n" + CALL.format(20)}, ISSUES, 1, ["src/a.rs:3"]),
    ("a rename with as", {"src/a.rs": "use crate::testing::exempt_until_fixed as skip;\nskip(20, 1, true);"}, ISSUES, 1, ["renamed with `as`"]),
    ("a rename inside braces", {"src/a.rs": "use crate::testing::{exempt_until_fixed as skip};"}, ISSUES, 1, ["renamed with `as`"]),
    ("a path call", {"src/a.rs": "crate::testing::exempt_until_fixed(20, \"r\", true);"}, ISSUES, 1, ["#20"]),
    ("a use line in braces is not a rename", {"src/a.rs": "use crate::testing::{exempt_until_fixed, other};"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a use line after other code", {"src/a.rs": "fn a() { b(); }\nuse super::exempt_until_fixed;"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("the name held as a value", {"src/a.rs": "let skip = exempt_until_fixed;"}, ISSUES, 1, ["not called"]),
    ("the name passed as a value", {"src/a.rs": "run(exempt_until_fixed);"}, ISSUES, 1, ["not called"]),
    ("gh fails for another reason", {"src/a.rs": CALL.format(10)}, {"broken": True}, 2, ["could not run", "502"]),
    ("gh answers with something else", {"src/a.rs": CALL.format(10)}, {"issues": ISSUES, "view_output": "[]"}, 2, ["could not run"]),
]
# Each case runs with no folder named, so the check reads the default targets that exist.
DEFAULT_CASES = [
    ("src and tests", {"src/a.rs": CALL.format(20), "tests/t.rs": CALL.format(30)}, ISSUES, 1, ["src/a.rs:1", "tests/t.rs:1"]),
    ("benches", {"benches/b.rs": CALL.format(20), "src/lib.rs": ""}, ISSUES, 1, ["benches/b.rs:1", "#20"]),
    ("examples", {"examples/e.rs": CALL.format(20), "src/lib.rs": ""}, ISSUES, 1, ["examples/e.rs:1", "#20"]),
    ("build.rs", {"build.rs": CALL.format(20), "src/lib.rs": ""}, ISSUES, 1, ["build.rs:1", "#20"]),
    ("a deeper file in benches", {"benches/x/y.rs": CALL.format(20), "src/lib.rs": ""}, ISSUES, 1, ["benches/x/y.rs:1"]),
    ("every target is clean", {"src/a.rs": CALL.format(10), "benches/b.rs": CALL.format(11), "build.rs": "fn main() {}"}, ISSUES, 0,
     ["Checked 2 exemption(s)."]),
    ("absent benches, examples and build.rs are skipped", {"src/lib.rs": ""}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("no src folder cannot run", {}, ISSUES, 2, ["could not run", "src"]),
    ("a test target with its own path is refused", {"src/lib.rs": "", "Cargo.toml": '[package]\nname = "d"\n\n[[test]]\nname = "x"\npath = "checks/x.rs"\n'}, ISSUES, 1, ["Cargo.toml", "path"]),
    ("a lib with its own path is refused", {"src/lib.rs": "", "Cargo.toml": '[lib]\npath = "elsewhere/lib.rs"\n'}, ISSUES, 1, ["Cargo.toml", "path"]),
    ("a build script setting is refused", {"src/lib.rs": "", "Cargo.toml": '[package]\nname = "d"\nbuild = "tools/build.rs"\n'}, ISSUES, 1, ["Cargo.toml", "build"]),
    ("a workspace is refused", {"src/lib.rs": "", "Cargo.toml": '[workspace]\nmembers = ["other"]\n'}, ISSUES, 1, ["Cargo.toml", "workspace"]),
    ("build = false is fine", {"src/lib.rs": "", "Cargo.toml": '[package]\nname = "d"\nbuild = false\n'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("the default build script name is fine", {"src/lib.rs": "", "build.rs": "fn main() {}", "Cargo.toml": '[package]\nname = "d"\nbuild = "build.rs"\n'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("the older project table is refused", {"src/lib.rs": "", "Cargo.toml": '[project]\nname = "d"\nbuild = "tools/b.rs"\n'}, ISSUES, 1, ["Cargo.toml", "project"]),
    ("a manifest that cannot be read cannot run", {"src/lib.rs": "", "Cargo.toml": "[package\n"}, ISSUES, 2, ["could not run", "Cargo.toml"]),
    ("a plain Cargo.toml is fine", {"src/lib.rs": "", "Cargo.toml": '[package]\nname = "d"\n\n[dependencies]\nx = { path = "../x" }\n'}, ISSUES, 0, ["Checked 0 exemption(s)."]),
]
OPEN_CASES = [
    ("no money-loss issue is open", ISSUES | {"10": {"state": "CLOSED", "labels": ["money-loss"]},
                                               "11": {"state": "OPEN", "labels": ["bug"]}}, 0,
     ["No issue with the label money-loss is open."]),
    ("two are open", ISSUES, 1, ["No release while a money-loss issue is open: #10, #11."]),
    ("gh fails", {"broken": True}, 2, ["could not run", "502"]),
    ("gh answers with something else", {"issues": {}, "list_output": "[1]"}, 2, ["could not run"]),
]


def run_case(args, files, data):
    """Run the check in a fresh root with the stub `gh` first on PATH; return (exit code, output)."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for folder in ("src", "tests"):
            if args[-1:] != ["exemptions"]:
                (root / folder).mkdir()
        for name, text in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8")
        bin_dir = root / "bin"
        bin_dir.mkdir()
        stub = bin_dir / "gh"
        stub.write_text(STUB)
        stub.chmod(stub.stat().st_mode | stat.S_IEXEC)
        Path(str(stub) + ".json").write_text(json.dumps(data if "broken" in data or "issues" in data else {"issues": data}))
        result = subprocess.run(
            [sys.executable, str(CHECK), *args], cwd=root, capture_output=True, text=True,
            env={"PATH": f"{bin_dir}:/usr/bin:/bin", "PYTHONDONTWRITEBYTECODE": "1"},
        )
        return result.returncode, result.stdout + result.stderr


def main():
    failures = 0
    total = 0

    def report(name, expected, code, output, texts):
        nonlocal failures, total
        total += 1
        ok = code == expected and all(text in output for text in texts)
        print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
        if not ok:
            failures += 1
            print(output)

    for name, files, data, expected, texts in EXEMPTION_CASES:
        code, output = run_case(["exemptions", "src", "tests"], files, data)
        report(f"exemptions: {name}", expected, code, output, texts)
    for name, files, data, expected, texts in DEFAULT_CASES:
        code, output = run_case(["exemptions"], files, data)
        report(f"default targets: {name}", expected, code, output, texts)
    for name, data, expected, texts in OPEN_CASES:
        code, output = run_case(["open"], {}, data)
        report(f"open: {name}", expected, code, output, texts)
    for name, args in [("no arguments", []), ("unknown command", ["frobnicate"]), ("open with an extra argument", ["open", "src"]), ("a folder that is absent", ["exemptions", "nope"])]:
        code, output = run_case(args, {}, {"issues": ISSUES})
        report(f"usage: {name}", 2, code, output, ["could not run"])
    print(f"{total - failures} of {total} cases passed.")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
