Keep Keeper batch definition checks and dependency writes local to the affected rows, reconcile committed item revisions, and report final validation time.
Disable autovacuum in the batch fixtures and retry benchmark samples whose PostgreSQL snapshot moves before commit.
Run the Keeper batch graph database tests against disposable PostgreSQL schemas claimed in the migration transaction.
Keep the ordered commit-race and HTTP lock assertions, and require one full item-table read for 400 changes.
