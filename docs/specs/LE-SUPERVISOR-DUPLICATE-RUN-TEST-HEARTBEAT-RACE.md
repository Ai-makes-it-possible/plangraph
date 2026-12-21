# Assert duplicate-run ownership across the first heartbeat

Plan source is `plangraph:LE-SUPERVISOR-DUPLICATE-RUN-TEST-HEARTBEAT-RACE` at base `52da81297`.

In `run/supervisor_tests.rs::duplicate_run_preserves_live_and_finished_ownership`, compare live run ID, ownership, process identity, and status across the refused duplicate. The live record can gain `first_heartbeat_at` independently. Compare the complete finished record and preserve the counts assertions.

Run 200 repetitions under parallel load. A mutation that overwrites the live run's ownership while rejecting the duplicate must fail the test.
