Preflight admits one compiler per physical Cargo target, stops stale requests, and reports wait, active, and terminal receipts separately.
Rust CLI tests cover cached policy contention, exclusive staging, and pre-spawn refusal against the real target lock.
The native preflight session owns compiler dispatch, disk refusals, and staging cleanup.
