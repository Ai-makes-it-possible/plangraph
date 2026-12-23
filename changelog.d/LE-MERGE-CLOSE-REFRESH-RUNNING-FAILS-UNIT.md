`pg-merge-close` and `pg-reconcile-merged` skip a pass when a refresh is running or the Keeper is too busy to answer (exit 0, counted); the third skip in a row fails.
