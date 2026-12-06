# Rust standards checklist

Walk this list before a commit and in a review. Each line names the rule it checks in [SKILL.md](SKILL.md). A search that finds something is a lead to read, not a verdict: test code may use `unwrap`, for example.

## Searches

Run from the repository root. Each search uses extended regular expressions (`grep -E`), so `|` separates alternatives.

- `grep -rnE 'unsafe' src tests`: unsafe is forbidden (ADR-0020 decision 6).
- `grep -rnE '\.unwrap\(\)|\.expect\(' src`: no `unwrap` or `expect` outside tests (ADR-0026 decision 15). Every hit sits in a `tests.rs` file.
- `grep -rnE '#\[allow\(' src tests`: an `allow` needs a reason (ADR-0026 decision 20); `dead_code` takes `expect` instead (issue #7).
- `grep -rlE 'rusqlite' src | grep -vE '^src/storage(\.rs|/)'`: rusqlite only in `storage` (ADR-0020 decision 1).
- `grep -rnE 'format!\(' src | grep -iE 'select|insert|update|delete'`: bound parameters only (ADR-0026 decision 14).
- `grep -rnE 'catch_unwind|panic = "unwind"' src Cargo.toml`: a panic ends the process (ADR-0026 decision 17).
- `grep -rnE 'env::(var|set_var)' src tests`: only `main` reads the environment (ADR-0017 decision 16); tests never call `set_var` (ADR-0017 decision 18).
- `grep -rnE '(SystemTime|Timestamp|Zoned)::now' src`: only `main`, the adapters, and the scheduler read the clock (ADR-0023 decision 30).
- `grep -rnE 'mod tests \{' src`: unit tests sit in a sibling `tests.rs` (issue #7).
- `grep -rnE 'coverage\(off\)|ignore-filename-regex' --exclude-dir=target --exclude-dir=.git --exclude-dir=.claude .`: no coverage exclusions (issue #7).
- `grep -rnE '^\s*pub (fn|struct|enum|mod|const|trait|type|use) ' src`: `pub(crate)` unless another crate needs the item (ADR-0020 decision 1).

## Questions a search cannot answer

- Does each new error variant have a code in the one `code()` match in `ops`, and does the test of the full sorted list of codes include it (ADR-0025 decision 8)?
- Does an unexpected storage, IO, or Plaid failure answer `internal` with no source text (ADR-0025 decision 8)?
- Can any error message, hint, or log line carry bank text, a key, a token, or a category name written by an agent (ADR-0025 decision 9, ADR-0003 decision 7, ADR-0007 decision 6)?
- Is every secret value held in the one wrapper type, and can any `Debug` or `Display` path print it (issue #7)?
- Is bank text held in `BankText`, and is the full text written only through the `storage` module (ADR-0008 decision 6)?
- Does an adapter hold a rule of its own, or does an authorization check live outside the `ops` function (ADR-0025 decisions 5 and 6)?
- Does `src/main.rs` do more than parse input and call into `src/lib.rs` (issue #7)?
- Does each new SQL statement run in a test against the real schema (ADR-0011 decision 8)?
- Does the change touch a test-first area, and were its tests written first (ADR-0026 decision 13)?
- Does the change add a package that no record names, and does the pull request say why (ADR-0020 decision 4)?
