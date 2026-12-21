#!/usr/bin/env python3
"""Run money_loss.py against a table of cases, each with its own Rust files and a stub `gh`.

Usage: test_money_loss.py

Each case writes Rust files into a temporary repository root, and a stub `gh` program
that answers from a table of issues (number to state and labels). It runs the check from
that root with the stub first on PATH, and expects its exit code (0 passes, 1 names each
failure, 2 means the check could not run) and the text that the output must hold.
"""

import json
import os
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
# Each case is a small crate that the compiler builds. The check runs with no folder named, so it reads
# every file the compiler read. The hidden file holds a call that cites issue 1, which does not exist.
CRATE = {
    "Cargo.toml": '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2021"\n',
    "src/testing.rs": "pub fn exempt_until_fixed(_issue: u32, _why: &str, _applies: bool) -> bool { true }\n",
}
HIDDEN = 'pub fn hidden() -> bool { crate::testing::exempt_until_fixed(1, "why", true) }\n'


def main_rs(body):
    """Return a main.rs that declares the helper, then `body`, and calls more::hidden()."""
    return "mod testing;\n" + body + "\nfn main() { let _ = more::hidden(); }\n"



NOT_FOUND = ["#1", "does not exist"]
COMPILER_CASES = [
    ("include! of a file outside the scanned folders",
     {"src/main.rs": main_rs('mod more { include!("../extra/more.in"); }'), "extra/more.in": HIDDEN}, 1, ["extra/more.in:1"] + NOT_FOUND),
    ("a path attribute",
     {"src/main.rs": main_rs('#[path = "../extra/more.rs"]\nmod more;'), "extra/more.rs": HIDDEN}, 1, ["extra/more.rs:1"] + NOT_FOUND),
    ("a raw-identifier path attribute",
     {"src/main.rs": main_rs('#[r#path = "../extra/more.rs"]\nmod more;'), "extra/more.rs": HIDDEN}, 1, ["extra/more.rs:1"] + NOT_FOUND),
    ("a raw-identifier cfg_attr",
     {"src/main.rs": main_rs('#[r#cfg_attr(all(), path = "../extra/more.rs")]\nmod more;'), "extra/more.rs": HIDDEN}, 1, ["extra/more.rs:1"] + NOT_FOUND),
    ("a path attribute whose hash comes from a macro argument",
     {"src/main.rs": main_rs('macro_rules! m { ($h:tt) => { $h [path = "../extra/more.rs"] mod more; } }\nm!(#);'), "extra/more.rs": HIDDEN}, 1,
     ["extra/more.rs:1"] + NOT_FOUND),
    ("an attribute built from a macro variable",
     {"src/main.rs": main_rs('macro_rules! m { ($m:meta) => { #[$m] mod more; } }\nm!(path = "../extra/more.rs");'), "extra/more.rs": HIDDEN}, 1,
     ["extra/more.rs:1"] + NOT_FOUND),
    ("include passed to a macro as a name",
     {"src/main.rs": main_rs('macro_rules! inc { ($n:ident) => { mod more { $n!("../extra/more.in"); } } }\ninc!(include);'), "extra/more.in": HIDDEN}, 1,
     ["extra/more.in:1"] + NOT_FOUND),
    ("a path dependency that re-exports include",
     {"Cargo.toml": CRATE["Cargo.toml"] + '\n[dependencies]\ndep = { path = "dep" }\n',
      "dep/Cargo.toml": '[package]\nname = "dep"\nversion = "0.1.0"\nedition = "2021"\n', "dep/src/lib.rs": "pub use core::include as inc;\n",
      "src/main.rs": main_rs('mod more { dep::inc!("../calls.in"); }'), "calls.in": HIDDEN}, 1, ["calls.in:1"] + NOT_FOUND),
    ("a file the build script writes and the crate includes",
     {"build.rs": 'fn main() { let out = std::env::var("OUT_DIR").unwrap(); std::fs::write(out + "/gen.rs", "' + HIDDEN.replace('"', '\\"').strip() + '").unwrap(); }\n',
      "src/main.rs": main_rs('mod more { include!(concat!(env!("OUT_DIR"), "/gen.rs")); }')}, 1, ["gen.rs:1"] + NOT_FOUND),
    ("a module that is compiled out is still read",
     {"src/main.rs": main_rs('mod more { pub fn hidden() -> bool { true } }\n#[cfg(any())]\nmod off;'), "src/off.rs": HIDDEN}, 1, ["src/off.rs:1"] + NOT_FOUND),
    ("a hidden call that cites an open money-loss issue passes",
     {"src/main.rs": main_rs('mod more { include!("../extra/more.in"); }'), "extra/more.in": HIDDEN.replace("(1,", "(10,")}, 0, ["Checked 1 exemption(s)."]),
    ("a call in a test of the crate",
     {"src/lib.rs": "pub mod testing;\n", "tests/t.rs": 'fn f() -> bool { demo::testing::exempt_until_fixed(20, "why", true) }\n'}, 1, ["tests/t.rs:1", "#20"]),
    ("a call in an example",
     {"src/lib.rs": "pub mod testing;\n", "examples/e.rs": 'fn main() { demo::testing::exempt_until_fixed(20, "why", true); }\n'}, 1, ["examples/e.rs:1", "#20"]),
    ("a call in a bench",
     {"src/lib.rs": "pub mod testing;\n", "benches/b.rs": '#[allow(dead_code)]\nfn f() { demo::testing::exempt_until_fixed(20, "why", true); }\n'}, 1, ["benches/b.rs:2", "#20"]),
    ("a call in the build script",
     {"src/lib.rs": "pub mod testing;\n", "build.rs": '#[path = "src/testing.rs"]\nmod testing;\nfn main() { testing::exempt_until_fixed(20, "why", true); }\n'}, 1,
     ["build.rs:3", "#20"]),
    ("a crate with no call is clean", {"src/main.rs": "fn main() {}\n"}, 0, ["Checked 0 exemption(s)."]),
    ("a crate that does not compile cannot run", {"src/main.rs": "fn main( {\n"}, 2, ["could not run"]),
    ("no Cargo.toml cannot run", {"src/main.rs": "fn main() {}\n", "Cargo.toml": None}, 2, ["could not run"]),
]
OPEN_CASES = [
    ("no money-loss issue is open", ISSUES | {"10": {"state": "CLOSED", "labels": ["money-loss"]},
                                               "11": {"state": "OPEN", "labels": ["bug"]}}, 0,
     ["No issue with the label money-loss is open."]),
    ("two are open", ISSUES, 1, ["No release while a money-loss issue is open: #10, #11."]),
    ("gh fails", {"broken": True}, 2, ["could not run", "502"]),
    ("gh answers with something else", {"issues": {}, "list_output": "[1]"}, 2, ["could not run"]),
]


def env(bin_dir):
    """Return the environment of a run: the stub `gh` first on PATH, and the user's own Rust installation."""
    keep = {name: os.environ[name] for name in ("HOME", "CARGO_HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN") if name in os.environ}
    return {**keep, "PATH": f"{bin_dir}:{os.environ['PATH']}", "PYTHONDONTWRITEBYTECODE": "1"}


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
            env=env(bin_dir),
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
    for name, files, expected, texts in COMPILER_CASES:
        files = {**CRATE, **files}
        code, output = run_case(["exemptions"], {n: t for n, t in files.items() if t is not None}, ISSUES)
        report(f"compiler: {name}", expected, code, output, texts)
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
