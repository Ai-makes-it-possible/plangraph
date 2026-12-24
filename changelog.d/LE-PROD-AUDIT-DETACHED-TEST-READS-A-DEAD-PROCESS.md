The detached HEAD audit tests are now Rust tests. A process that ends while a test reads it counts as ended, so it can no longer fail a merge queue run.
