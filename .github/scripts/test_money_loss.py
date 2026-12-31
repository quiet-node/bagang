#!/usr/bin/env python3
"""Run money_loss.py against a table of cases, each with its own files and a stub `gh`.

Usage: test_money_loss.py

Each case writes files into a fresh git repository, and a stub `gh` program that answers
from a table of issues (number to state and labels). It runs the check from that root with
the stub first on PATH, next to a stub `cargo` that fails, so a case also fails if the check
starts cargo. It expects the exit code (0 passes, 1 names each failure, 2 means the check
could not run) and the text that the output must hold.

The cases are independent, so they run in parallel. Each repository starts as a copy of one
`git init` made once, so a case does not start git just to make an empty repository.
"""

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

# A cached copy of the check names the helper, and the exemptions check refuses any such file.
sys.dont_write_bytecode = True
import money_loss

CHECK = Path(__file__).resolve().with_name("money_loss.py")
ROOT = CHECK.parents[2]
HELPER = (ROOT / "src/testing.rs").read_bytes()
HELPER_TESTS = (ROOT / "src/testing/tests.rs").read_bytes()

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
    ("the helper's definition is not a call", {"src/testing.rs": HELPER}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a call in the helper file is checked", {"src/testing.rs": HELPER + b"\n" + CALL.format(99).encode()}, ISSUES, 1, ["src/testing.rs:", "#99", "does not exist"]),
    ("a definition in another file fails", {"src/a.rs": "fn exempt_until_fixed(i: u32) -> bool { i > 0 }"}, ISSUES, 1, ["src/a.rs:1", "defined outside"]),
    ("the helper's own tests as they are are left out", {"src/testing/tests.rs": HELPER_TESTS}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a changed helper test file fails", {"src/testing/tests.rs": HELPER_TESTS + ("#[test]\nfn t() { if " + CALL.format(99) + " { return; } }\n").encode()},
     ISSUES, 1, ["src/testing/tests.rs", "revisit"]),
    ("a binding named r#use is not a use line", {"src/a.rs": "let r#use = exempt_until_fixed;\nr#use(99, \"r\", true);"}, ISSUES, 1, ["src/a.rs:1", "not called"]),
    ("use inside a macro call is not a use line", {"src/a.rs": "m!(use exempt_until_fixed);"}, ISSUES, 1, ["not called"]),
    ("use inside a macro call with braces is not a use line",
     {"src/a.rs": "fn t() { m! { use exempt_until_fixed } }"}, ISSUES, 1, ["src/a.rs:1", "not called"]),
    ("use after a semicolon inside a macro call is not a use line",
     {"src/a.rs": "fn t() -> bool { skip!(7; use crate::testing::exempt_until_fixed) }"}, ISSUES, 1, ["src/a.rs:1", "not called"]),
    ("use inside a macro definition is not a use line",
     {"src/a.rs": "macro_rules! m { () => { use exempt_until_fixed; } }"}, ISSUES, 1, ["src/a.rs:1", "not called"]),
    ("a use line in a function that never returns", {"src/a.rs": "fn t() -> ! { use crate::testing::exempt_until_fixed; loop {} }"}, ISSUES, 0,
     ["Checked 0 exemption(s)."]),
    ("a use tree that opens with braces", {"src/a.rs":"use {crate::testing::exempt_until_fixed};\nuse {exempt_until_fixed};"}, ISSUES, 0,
     ["Checked 0 exemption(s)."]),
    ("a value after a use in the same block",{"src/a.rs": "let f = { use a::b; exempt_until_fixed };"}, ISSUES, 1, ["not called"]),
    ("a use line inside a block", {"src/a.rs": "fn f() {\n    use crate::testing::exempt_until_fixed;\n}"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a pub use line with an attribute", {"src/a.rs": "#[cfg(test)]\npub(crate) use crate::testing::exempt_until_fixed;"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a use line with nested braces", {"src/a.rs": "use crate::{a::{b}, testing::{\n    exempt_until_fixed,\n}};"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("a use line after an inner attribute", {"src/lib.rs": "#![allow(dead_code)]\nuse crate::testing::exempt_until_fixed;"}, ISSUES, 0, ["Checked 0 exemption(s)."]),
    ("another file in src/testing is searched", {"src/testing/skip.rs": "super::exempt_until_fixed(20, r, a)"}, ISSUES, 1, ["src/testing/skip.rs:1", "#20"]),
    ("a wrapper in src/testing with a fake ticket", {"src/testing/skip.rs": "super::exempt_until_fixed(1, r, a)"}, {"issues": {}}, 1, ["#1", "does not exist"]),
    ("a use of the helper in a new src/testing file", {"src/testing/skip.rs": "use super::exempt_until_fixed as skip;"}, ISSUES, 1, ["renamed with `as`"]),
    ("a deeper testing folder is searched", {"src/storage/testing/x.rs": CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a file in tests is searched", {"tests/engine/main.rs": CALL.format(30)}, ISSUES, 1, ["tests/engine/main.rs:1", "#30"]),
    ("a file that is not Rust is read too", {"src/notes.txt": CALL.format(20)}, ISSUES, 1, ["src/notes.txt", "not Rust"]),
    ("each cause is named", {"src/a.rs": CALL.format(20) + "\n" + CALL.format(30) + "\nexempt_until_fixed(x)"}, ISSUES, 1,
     ["#20", "#30", "no integer literal"]),
    ("one issue cited twice is reported twice", {"src/a.rs": CALL.format(20), "src/b.rs": CALL.format(20)}, ISSUES, 1,
     ["src/a.rs:1", "src/b.rs:1"]),
    ("a string with // before the call", {"src/a.rs": 'let u = "http://x"; ' + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a call after a raw string with //", {"src/a.rs": 'let u = r#"a // "b" "#; ' + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a call after a char quote", {"src/a.rs": "let q = '\"'; let u = \"//\"; " + CALL.format(20)}, ISSUES, 1, ["#20"]),
    ("a lifetime is not a char", {"src/a.rs": "fn a<'x>(v: &'x str) { // c\n" + CALL.format(20) + "}"}, ISSUES, 1, ["#20"]),
    ("the name in a string is refused", {"src/a.rs": 'let s = "exempt_until_fixed(20, 1)";'}, ISSUES, 1, ["src/a.rs:1", "literal"]),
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
# Each case is a whole repository. The check reads every file git lists, whatever its kind or cfg, and runs
# nothing from it. GIT_ADD names files to track with `git add -f`; NO_GIT leaves the root without git.
GIT_ADD = "git add -f"
NO_GIT = "no git"


class Link(str):
    """A symbolic link to the path it holds."""


HIDDEN = 'pub fn hidden() -> bool { crate::testing::exempt_until_fixed(1, "why", true) }\n'
NOT_FOUND = ["#1", "does not exist"]
ALLOWED_DOC = "docs/decisions/0026-test-strategy-and-engineering-standards.md"
REPO_CASES = [
    ("a path attribute behind an off cfg reaches a file outside the default folders",
     {"src/main.rs": '#[cfg(any())]\n#[path = "../extra/more.rs"]\nmod more;\nfn main() {}\n', "extra/more.rs": HIDDEN}, 1, ["extra/more.rs:1"] + NOT_FOUND),
    ("an include behind an off cfg reaches a file that is not Rust",
     {"src/main.rs": '#[cfg(any())]\nmod m { include!("../extra/more.in"); }\nfn main() {}\n', "extra/more.in": HIDDEN}, 1, ["extra/more.in", "not Rust"]),
    ("a call in a file nothing includes", {"extra/more.in": HIDDEN}, 1, ["extra/more.in", "not Rust"]),
    ("a call in a Rust file nothing declares", {"extra/more.rs": HIDDEN}, 1, ["extra/more.rs:1"] + NOT_FOUND),
    ("a call in a hidden folder", {".hidden/a.rs": HIDDEN}, 1, [".hidden/a.rs:1"] + NOT_FOUND),
    ("the name in a document that is not on the list", {"docs/notes.md": "Use `exempt_until_fixed(issue, reason, applies)`.\n"}, 1, ["docs/notes.md", "not Rust"]),
    ("the name in a document on the list", {ALLOWED_DOC: "Use `exempt_until_fixed(issue, reason, applies)`.\n"}, 0, ["Checked 0 exemption(s)."]),
    ("a build script fails, and nothing runs",
     {"Cargo.toml": '[package]\nname = "d"\n', "build.rs": "fn main() { std::process::exit(7); }\n", "src/main.rs": "fn main() {}\n"}, 1, ["build.rs", "build script"]),
    ("a build script in a deeper crate fails", {"crates/x/build.rs": "fn main() {}\n"}, 1, ["crates/x/build.rs", "build script"]),
    ("a build script named in the manifest fails",
     {"Cargo.toml": '[package]\nname = "d"\nbuild = "gen/make.rs"\n', "gen/make.rs": "fn main() {}\n"}, 1, ["Cargo.toml", "build script"]),
    ("a manifest that turns the build script off passes", {"Cargo.toml": '[package]\nname = "d"\nbuild = false\n'}, 0, ["Checked 0 exemption(s)."]),
    ("a proc macro crate fails", {"macros/Cargo.toml": '[package]\nname = "m"\n\n[lib]\nproc-macro = true\n'}, 1, ["macros/Cargo.toml", "proc macro"]),
    ("a proc macro crate spelled with an underscore fails", {"Cargo.toml": "[lib]\nproc_macro = true\n"}, 1, ["Cargo.toml", "proc macro"]),
    ("a proc macro crate named by its crate type fails", {"Cargo.toml": '[package]\nname = "m"\n\n[lib]\ncrate-type = ["proc-macro"]\n'}, 1,
     ["Cargo.toml", "proc macro"]),
    ("a proc macro crate type spelled with an underscore fails", {"Cargo.toml": '[lib]\ncrate_type = ["proc-macro"]\n'}, 1, ["Cargo.toml", "proc macro"]),
    ("a feature named proc-macro is not a proc macro crate", {"Cargo.toml": '[package]\nname = "d"\n\n[features]\nproc-macro = []\n'}, 0,
     ["Checked 0 exemption(s)."]),
    ("a dependency named proc-macro is not a proc macro crate", {"Cargo.toml": '[package]\nname = "d"\n\n[dependencies]\nproc-macro = "1"\n'}, 0,
     ["Checked 0 exemption(s)."]),
    ("a build script named in a project table fails",
     {"Cargo.toml": '[project]\nname = "d"\nbuild = "gen.rs"\n', "gen.rs": "fn main() {}\n"}, 1, ["Cargo.toml", "build script"]),
    ("a build script named Build.rs fails", {"Build.rs": "fn main() {}\n"}, 1, ["Build.rs", "build script"]),
    ("a dependency that pastes identifiers together fails",
     {"Cargo.toml": '[package]\nname = "d"\n\n[dependencies]\npaste = "1"\n',
      "src/lib.rs": 'fn t() -> bool { paste::paste! { [<exempt_until _fixed>](1, "r", true) } }\n'}, 1, ["Cargo.toml", "paste", "pastes identifiers"]),
    ("a renamed dependency on a target that pastes identifiers fails",
     {"Cargo.toml": "[target.'cfg(unix)'.dev-dependencies]\np = { package = \"Concat_Idents\", version = \"1\" }\n"}, 1, ["Cargo.toml", "concat-idents"]),
    ("a manifest named in lower case is read", {"cargo.toml": "[lib]\nproc-macro = true\n"}, 1, ["cargo.toml", "proc macro"]),
    ("a manifest that is not TOML cannot be read", {"Cargo.toml": "[package\n"}, 2, ["could not run", "Cargo.toml"]),
    ("a link named build.rs fails", {"build.rs": Link("src/a.rs"), "src/a.rs": "fn a() {}\n"}, 1, ["build.rs", "symbolic link"]),
    ("the repository's own manifest passes", {"Cargo.toml": (ROOT / "Cargo.toml").read_bytes()}, 0, ["Checked 0 exemption(s)."]),
    ("a file that is not UTF-8 in src cannot be read", {"src/a.rs": b"fn a() {} \xff\xfe\n"}, 2, ["could not run", "src/a.rs"]),
    ("a file that is not UTF-8 outside the default folders cannot be read", {"extra/x.rs": b"\xff\xfe"}, 2, ["could not run", "extra/x.rs"]),
    ("a binary file that does not name the helper is fine", {"assets/data.bin": b"\xff\xfe\x00\x01"}, 0, ["Checked 0 exemption(s)."]),
    ("a binary file that names the helper fails", {"assets/data.bin": b"\xff\xfe exempt_until_fixed(1, \"r\", true)"}, 1, ["assets/data.bin", "not Rust"]),
    ("a call written inside a string literal",
     {"src/gen.rs": 'fn main() { let s = "pub fn h() { exempt_until_fixed(1, 1, true); }"; }\n'}, 1, ["src/gen.rs:1", "string"]),
    ("a call in a comment is not a call", {"src/a.rs": "// exempt_until_fixed(1, 1, true)\nfn a() {}\n"}, 0, ["Checked 0 exemption(s)."]),
    ("a raw-identifier call is read", {"src/a.rs": 'r#exempt_until_fixed(1, "r", true);'}, 1, ["src/a.rs:1"] + NOT_FOUND),
    ("the name in a raw string is refused", {"src/a.rs": 'const S: &str = r#"exempt_until_fixed"#;'}, 1, ["src/a.rs:1", "literal"]),
    ("an ignored folder that git does not track is not read", {".gitignore": "/target\n", "target/debug/build/x.rs": HIDDEN}, 0, ["Checked 0 exemption(s)."]),
    ("a tracked file in an ignored folder is read",
     {".gitignore": "/target\n", "target/x.rs": HIDDEN, GIT_ADD: ["target/x.rs"]}, 1, ["target/x.rs:1"] + NOT_FOUND),
    ("the .git folder is not read", {".git/info/x": "exempt_until_fixed(1, 1, true)"}, 0, ["Checked 0 exemption(s)."]),
    ("a symbolic link is not followed", {"src/zero.rs": Link("/dev/zero"), "src/a.rs": "fn a() {}\n"}, 0, ["Checked 0 exemption(s)."]),
    ("a tracked file that is gone cannot be read", {"src/a.rs": "fn a() {}\n", GIT_ADD: ["src/a.rs"], "src/a.rs ": None}, 2, ["could not run", "src/a.rs"]),
    ("a root that is not a git repository cannot run", {"src/a.rs": "fn a() {}\n", NO_GIT: True}, 2, ["could not run", "git"]),
    ("the allowed document name in another folder fails", {"other/" + ALLOWED_DOC: "`exempt_until_fixed(issue, r, a)`\n"}, 1, ["other/docs", "not Rust"]),
    ("a fifth harness file that names the helper fails", {".github/workflows/release.yml": "# exempt_until_fixed(1, r, a)\n"}, 1, [".github/workflows/release.yml", "not Rust"]),
    ("a harness script that is not on the list fails", {".github/scripts/money_loss_extra.py": "exempt_until_fixed(1, r, a)\n"}, 1, [".github/scripts/money_loss_extra.py", "not Rust"]),
    ("a call that cites an open money-loss issue anywhere passes", {"extra/more.rs": HIDDEN.replace("(1,", "(10,")}, 0, ["Checked 1 exemption(s)."]),
    ("an empty repository is clean", {}, 0, ["Checked 0 exemption(s)."]),
]
ACCEPTED = {"311": OPEN_LOSS, "432": OPEN_LOSS, "436": OPEN_LOSS, "454": OPEN_LOSS, "462": OPEN_LOSS, "477": OPEN_LOSS, "534": OPEN_LOSS, "544": OPEN_LOSS, "545": OPEN_LOSS, "573": OPEN_LOSS, "605": OPEN_LOSS, "636": OPEN_LOSS}
ACCEPTED_LINE = "Accepted for a release (ADR-0026 decision 29): #311, #432, #436, #454, #462, #477, #534, #544, #545, #573, #605, #636."
OPEN_CASES = [
    ("no money-loss issue is open", ISSUES | {"10": {"state": "CLOSED", "labels": ["money-loss"]},
                                               "11": {"state": "OPEN", "labels": ["bug"]}}, 0,
     ["No issue with the label money-loss is open."]),
    ("two are open", ISSUES, 1, ["No release while a money-loss issue is open: #10, #11."]),
    ("one other is open", {"10": OPEN_LOSS}, 1, ["No release while a money-loss issue is open: #10."]),
    ("only the accepted ones are open", ACCEPTED, 0, [ACCEPTED_LINE]),
    ("one accepted one is open", {"432": OPEN_LOSS}, 0, ["Accepted for a release (ADR-0026 decision 29): #432."]),
    ("the accepted ones and another are open", ACCEPTED | {"338": OPEN_LOSS}, 1,
     [ACCEPTED_LINE, "No release while a money-loss issue is open: #338."]),
    ("#562 is open: its exception ended with version 0.0.4", {"562": OPEN_LOSS}, 1,
     ["No release while a money-loss issue is open: #562."]),
    ("gh fails", {"broken": True}, 2, ["could not run", "502"]),
    ("gh answers with something else", {"issues": {}, "list_output": "[1]"}, 2, ["could not run"]),
]


def env(bin_dir):
    """Return the environment of a run: the stubs first on PATH, no git configuration of the user's own."""
    return {"PATH": f"{bin_dir}:/usr/bin:/bin", "PYTHONDONTWRITEBYTECODE": "1", "HOME": str(bin_dir),
            "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null"}


def git(root, *args):
    """Run git in the case's root, with no user or system configuration."""
    subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True, env=env(root))


def make_template(parent):
    """Run `git init` once in `parent`; return the path of the .git folder every case copies."""
    root = Path(parent) / "template"
    root.mkdir()
    git(root, "init", "-q")
    return root / ".git"


def run_case(args, files, data, template):
    """Run the check in a fresh git repository with the stubs first on PATH; return (exit code, output)."""
    files = dict(files)
    track = files.pop(GIT_ADD, [])
    no_git = files.pop(NO_GIT, False)
    with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as tools:
        root = Path(tmp)
        if not no_git:
            shutil.copytree(template, root / ".git", symlinks=True)
        for name, text in files.items():
            path = root / name.strip()
            path.parent.mkdir(parents=True, exist_ok=True)
            if text is None:
                path.unlink()
            elif isinstance(text, Link):
                path.symlink_to(text)
            elif isinstance(text, bytes):
                path.write_bytes(text)
            else:
                path.write_text(text, encoding="utf-8")
            if name.strip() in track and text is not None:
                git(root, "add", "-f", name)
        bin_dir = Path(tools)
        stub = bin_dir / "gh"
        stub.write_text(STUB)
        stub.chmod(stub.stat().st_mode | stat.S_IEXEC)
        cargo = bin_dir / "cargo"
        cargo.write_text("#!/bin/sh\necho 'cargo was started' >&2\nexit 99\n")
        cargo.chmod(cargo.stat().st_mode | stat.S_IEXEC)
        Path(str(stub) + ".json").write_text(json.dumps(data if "broken" in data or "issues" in data else {"issues": data}))
        try:
            result = subprocess.run(
                [sys.executable, str(CHECK), *args], cwd=root, capture_output=True, text=True,
                env=env(bin_dir), timeout=60,
            )
        except subprocess.TimeoutExpired:
            return None, "the check did not finish in 60 seconds"
        return result.returncode, result.stdout + result.stderr


def main():
    cases = []
    for name, files, data, expected, texts in EXEMPTION_CASES:
        cases.append((f"exemptions: {name}", ["exemptions"], files, data, expected, texts))
    for name, files, expected, texts in REPO_CASES:
        cases.append((f"repository: {name}", ["exemptions"], files, ISSUES, expected, texts))
    for name, data, expected, texts in OPEN_CASES:
        cases.append((f"open: {name}", ["open"], {}, data, expected, texts))
    for name, args in [("no arguments", []), ("unknown command", ["frobnicate"]), ("open with an extra argument", ["open", "src"]), ("exemptions with a folder", ["exemptions", "src"])]:
        cases.append((f"usage: {name}", args, {}, {"issues": ISSUES}, 2, ["could not run"]))

    pinned = money_loss.ACCEPTED_FOR_RELEASE == {int(number) for number in ACCEPTED}
    print(f"{'ok' if pinned else 'FAIL':4} the tickets accepted for a release are exactly {', '.join(ACCEPTED)}")
    failures = 0
    with tempfile.TemporaryDirectory() as parent:
        template = make_template(parent)
        with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 1)) as pool:
            results = pool.map(lambda case: run_case(case[1], case[2], case[3], template), cases)
            for (name, _args, _files, _data, expected, texts), (code, output) in zip(cases, results):
                ok = code == expected and all(text in output for text in texts)
                print(f"{'ok' if ok else 'FAIL':4} expected {expected}, got {code}: {name}")
                if not ok:
                    failures += 1
                    print(output)
    print(f"{len(cases) - failures} of {len(cases)} cases passed.")
    return 1 if failures or not pinned else 0


if __name__ == "__main__":
    sys.exit(main())
