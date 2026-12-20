Host-sync tries to reclaim eligible Cargo targets from finished hand-writer clones and runs before refusing a low-disk release build. It then rechecks the floor and reports reclamation and remaining blockers.

Pressure cleanup removes private run lease receipts with their reclaimed targets.

Release previews show deferred cleanup and remeasurement when a build mount is below its floor. Pressure cleanup uses the existing private run target sweep.
