Keep Keeper batch definition checks and dependency writes local to the affected rows, reconcile committed item revisions, and report final validation time.
Keep the early Keeper graph through concurrent PostgreSQL commits by reconciling item revisions and dependency pairs under the writer lock.
Run the Keeper batch graph database tests against disposable PostgreSQL schemas claimed in the migration transaction.
Keep the ordered commit-race and HTTP lock assertions, and require one full item-table read for 400 changes.
