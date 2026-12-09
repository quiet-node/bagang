//! File import: parsers that read a bank file into typed rows (ADR-0024).

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called from #38 import command")
)]
pub(crate) mod csv;
pub(crate) mod ofx;
