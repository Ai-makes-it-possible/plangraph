# Chain import after controller registration

The daemon validates each changed-since page and records where writer-owned chain
files appeared before the corresponding local origin. It saves one replay window
per affected host alongside the forward poll cursor. Both positions survive a
restart. The window contains journal positions. The writer's journal supplies the
rows and files again through the ordinary owner query.

The daemon applies forward pages and settles receipts before querying history
with a separate budget. A historical import failure keeps that row eligible
for another sweep while healthy runs on the same host can continue. Each
sweep has a fixed end so later registrations can recover while earlier runs
still lack origins. On upgrade, the daemon backfills saved forward cursors.

The local origin must identify the run, owner and generation. For a legacy
receipt without a generation, replay uses the registered start time. A corrupt
origin keeps an affected page retryable. The ordinary chain importer validates
files and owns the write.

At integration, trace the booked run into controller registration and confirm that
the resulting origin binds the same run and round. The controller poll needs
access to the original owner journal through the configured route. Once the
chain files arrive, check the controller's registration and answer consumers
with the same run identity.
