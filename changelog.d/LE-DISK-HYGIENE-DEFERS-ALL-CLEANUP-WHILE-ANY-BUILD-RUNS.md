- Reclaim idle build caches by path while unrelated builds run, keep prior disk diagnostics when the scan deadline expires, and route per-device pressure alerts to Keeper through the watchdog outbox.

Pool enforcement can reclaim a cancelled run's target on its first sweep after cancellation when its lease is free and the saved run has no surviving processes. The report names busy targets and targets kept during their idle grace.
