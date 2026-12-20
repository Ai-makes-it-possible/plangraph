Preflight admits one compiler per physical Cargo target, stops stale requests, and reports wait, active, and terminal receipts separately.
Rust CLI tests cover cached policy contention, exclusive staging, and pre-spawn refusal against the real target lock.
The native preflight lifecycle owns Cargo's deadline from launch, rejects stale artifacts, and applies the same admission to standalone policy builds. Cleanup preserves the caller's exit status.
Cargo formatting and inspection keep their caller deadline when the target is busy. Standalone worker checks skip the root policy build, and a missing Git baseline leaves family selection in control.
Preflight applies supported `env` prefixes before taking the Cargo target lease and refuses opaque wrappers before launch. Standalone mount admission reports an explicitly empty free-space percentage as invalid.
