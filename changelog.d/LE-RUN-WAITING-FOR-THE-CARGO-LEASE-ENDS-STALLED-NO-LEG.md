A native writer no longer takes a five-second Cargo lease to launch. It waits up
to 30 minutes for a held lease, records the wait and its holder as
`cargo_lease_wait`, and goes on when the lease is free. It waits before it takes its control lock, so
`writer-stop` ends the wait; a wait that runs out ends the run with exit 12 and
`cargo_lease_timeout`.
