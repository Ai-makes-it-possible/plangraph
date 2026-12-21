# Bound the keeper merge refresh lock and measure memory

- Plan source — Keeper refresh batch brief, 2026-12-21 09:05 UTC.
- Base commit — `6e886ac6e`.
- Evidence after deploy — Compare hourly `request_timing` lock holds by verb and principal over matched hourly merge workloads. Record request counts and pending/error outcomes. The supplied 09:01:27–09:02:17 UTC incident included a 50,187 ms reconcile lock hold. Raw journal and process samples are unavailable in this checkout.

## State and call paths

The authenticated Keeper continues to own the live writer and the refresh generation. Keep a reference to the published warm bundle for a reconcile report, and read candidates and evidence through a committed view outside the request lock. Reuse the bundle across pages and reports within its existing freshness policy. Keep the watcher's alert write in its existing writer transaction.

Retain the existing frozen close checks and cursor semantics. Prepare merge and forge evidence outside the writer lock and retain the authoritative state and ref checks at apply. Reuse `MergeRefresh` in `src/plangraph/keeper/api_routes.py` and the native reader and writer in `rust/plangraph-cli/src/keeper_policy/refresh_preview.rs`.

## Measurement and acceptance

Append a signed process RSS delta in KiB to per-verb request timings when both samples are available. Concurrent requests and background work can affect the process delta. Compare request distributions with process RSS over the same workload before attributing heap growth.

Use a Rust regression fixture to hold an evidence read open, acquire the writer lock concurrently, and verify that a second report reuses the published index. Verify that the watcher still records the result once per completed report. Confirm the under-two-second lock target and memory trend from the next authorized deploy.
