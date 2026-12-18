Run a read-only Keeper merge refresh from the controller and report the daemon's
stage timings and proposed closes by merged PR. Batch pinned lane ancestry
checks across each repository's candidates.

Report Keeper's listed, deployment-pending, and partial-delivery results
alongside proposed closes. Preview a Git cursor range with `--since` and
include an earlier unresolved key with `--retry-key`. Run a full diagnostic
outside the 180-second publication budget with `--full`.
