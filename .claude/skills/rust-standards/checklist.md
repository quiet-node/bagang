# Rust standards checklist

Walk this list before a commit and in a review. The checklist passes only when each question below is answered by reading the changed code. A search is a lead, never a proof: an empty search result proves nothing, because a statement split across lines or written another way can escape it. Every hit is read; a hit is not a verdict either, because test code may use `unwrap`, for example.

## Questions

- Is `unsafe` absent from the engine's own source (ADR-0020 decision 6)?
- Does every `unwrap` and `expect` sit in test code (ADR-0026 decision 15)?
- Does every `allow` attribute carry a written `reason` (ADR-0026 decision 20), and does code with no caller yet carry `expect(dead_code, ...)` instead (issue #7)?
- Is rusqlite named only in the `storage` module (ADR-0020 decision 1)?
- Is every value in each SQL statement a bound parameter, with no `format!`, `concat!`, `push_str`, `write!`, or `+` building statement text (ADR-0026 decision 14)?
- Does each new SQL statement run in a test against the real schema (ADR-0011 decision 8)?
- Does each change's transaction begin immediate, so it "takes the write lock when it begins" (ADR-0011 decision 4): opened with `transaction_with_behavior(TransactionBehavior::Immediate)`, or with `transaction()` on a connection that `set_transaction_behavior` set to `Immediate`? A read may use a deferred transaction.
- Does a panic still end the process: no `catch_unwind`, and no `panic = "unwind"` in a profile (ADR-0026 decision 17)?
- Does only `main` read the environment, and does no test call `std::env::set_var` (ADR-0017 decisions 16 and 18)?
- Do only `main` at startup, the adapters, and the scheduler read the clock (ADR-0023 decision 30)?
- Is every unit test module a sibling `tests.rs` declared as `#[cfg(test)] mod tests;`, with no inline test module (issue #7)?
- Is no coverage exclusion added (issue #7)?
- Is every new item `pub(crate)` or narrower unless another crate needs it, and does code with no caller yet carry the expectation rather than `pub` (ADR-0020 decision 1, issue #7)?
- Does each new error variant have a code in the one `code()` match in `ops`, and does the test of the full sorted list of codes include it (ADR-0025 decision 8)?
- Does an unexpected storage, IO, or Plaid failure answer `internal` with no source text (ADR-0025 decision 8)?
- Can any error message, hint, or log line carry bank text, a key, a token, or a category name written by an agent (ADR-0025 decision 9, ADR-0003 decision 7, ADR-0007 decision 6)?
- Is every secret value held in the one wrapper type, and can any `Debug` or `Display` path print it (issue #7)?
- Is bank text held in `BankText`, and is the full text written only through the `storage` module (ADR-0008 decision 6)?
- Does an adapter hold a rule of its own, or does an authorization check live outside the `ops` function (ADR-0025 decisions 5 and 6)?
- Does `src/main.rs` do more than parse input and call into `src/lib.rs` (issue #7)?
- Does the change touch a test-first area, and were its tests written first (ADR-0026 decision 13)?
- Does the change add a package that no record names, and does the pull request say why (ADR-0020 decision 4)?
- Does the pull request change a harness path of ADR-0021 decision 15 together with any other path? (`.github/required-tests.txt` may change with product code.)

## Helper searches

Run the whole block from the repository root in one shell. `find` lists every `.rs`, `.toml`, and `.sql` file outside the top-level `target`, `.git`, and `.claude` folders, so a folder that does not exist yet, such as `tests`, needs no special case, and a source folder named `target` under `src/` is still read. `find` runs the `grep` program itself, so the searches print the same in a plain shell and in Claude Code's Bash tool, where `grep` and `find` are shell functions. A search with `-A` prints the lines after each hit, so a statement split across lines shows. The block was checked against planted hits, single-line and split across lines, with the macOS `find` and grep (BSD grep 2.6.0) and with the `grep` and `find` shell functions of Claude Code's Bash tool loaded; it uses only options that GNU `find` and grep also have (`-path`, `-prune`, `-type`, `-name`, `-exec ... {} +`; `-n`, `-H`, `-E`, `-i`, `-w`, `-l`, `-v`, `-A`, and POSIX character classes).

```sh
s() { find . \( -path ./target -o -path ./.git -o -path ./.claude \) -prune -o -type f \( -name '*.rs' -o -name '*.toml' -o -name '*.sql' \) -exec grep -nHE "$@" {} +; }
s -w 'unsafe'                                        # unsafe
s '\.(unwrap|expect)\('                              # unwrap and expect
s 'allow\('                                          # allow attributes, also inside cfg_attr
s -lw 'rusqlite' | grep -vE '^(\./)?src/storage(\.rs|/)' # rusqlite outside storage
s -iw -A3 'select|insert|update|delete'              # every SQL statement, to read how its text is built
s -A3 'format!|concat!|push_str|write!'              # text building, with the lines that follow
s 'transaction\('                                    # transaction(): deferred unless the connection was set to Immediate
s 'unwind'                                           # catch_unwind, panic = "unwind"
s -w 'env|set_var|var_os'                            # the environment
s 'now\('                                            # the clock
s 'mod [A-Za-z0-9_]+[[:space:]]*(\{|$)'              # inline modules
s '^[[:space:]]*pub([[:space:]]|$)'                  # pub items, including pub async fn and pub static
find . \( -path ./target -o -path ./.git -o -path ./.claude \) -prune -o -type f -exec grep -nHE 'coverage\(off\)|ignore-filename-regex' {} + # coverage exclusions, in every file
```
