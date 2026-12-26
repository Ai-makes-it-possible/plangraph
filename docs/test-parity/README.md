# Parity tables for deleted Python tests

The range gate refuses a deleted Python test case without a row in
`docs/test-parity/<ITEM-KEY>.tsv`, once the comparison base carries
`rust/pg-policy/src/python_ports/test_removal.rs`. The `Test-Removal` trailer is
still required. The header and each row hold eight tab-separated, unquoted fields:

`python_path python_test python_case rust_path rust_test rust_case decision reason`

- `python_test` is class-qualified. `python_case` is `-` without parametrization,
  else the zero-based row index of each decorator, top to bottom, joined by dots.
- `rust_test` is a `#[test]` function that is not ignored (inline modules as
  `mod::name`); `rust_case` is the label of the one `// parity-case: <label>`
  comment inside it. Both are checked at the deleting commit and at the head.
- A case whose input cannot reach the new code takes `UNREACHABLE`, `-`, `-`.
- The row is added by the commit that removes the case and stays in the head
  unchanged. A merge owns only what its resolution removes. The merge-resolution
  fixtures in `pg-policy` check both parents for conflicted files. A side branch
  syncing with main owes a row for a landing-base test it drops during the sync.
- Cases are read from the source: literal lists and tuples, module constants
  bound once to one, `pytest.param` and stacked decorators. Where cases cannot be
  listed (computed values, parametrized fixtures, `pytest_generate_tests`), their
  deletion is refused.

The gate proves the references, not equal meaning: the reviewer compares the old
assertion with the Rust one.

Two earlier deletions are recorded in `history/`, which the gate
never reads. In them `rust_case` names the asserting input without a marker
comment, and `GAP` in `rust_path` records a weaker or missing assertion.

- `pr-1606.tsv`: base `60d33b0c45f649bc3b9244375ea914d8f57ce23f`, head
  `e723db97f`; 60 functions, 308 cases, 19 unreachable, 1 gap. The deleted tests
  ran every case under an effect guard; the Rust tests run their effect filter
  only for the GO decision and the two CLI outcomes. The earlier audit's 72
  weaker and 24 dropped cases are not reproduced at this head.
- `pr-1604.tsv`: base `d23a6a693279a9224cb57774ca641cdd042c1aa0`, head
  `501c99a6e`; 1 function, 2 cases, both gaps (the waiting request's timing
  record is no longer asserted).
