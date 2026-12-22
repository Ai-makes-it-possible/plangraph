# Operating-system priority of fleet work

Agent runs and review seats start at nice 10, builds, checks and tests at nice 15, both at I/O best-effort level 7 (below normal on Windows). `pg_worker_core::priority` is the one owner and never raises a process back; a service the user manager starts gets the same as unit properties.

The `run.priority` oversight check (`plangraph oversight run --check run.priority`) reads the run records of the spawner state (spawner runs, and hand runs and reviews started by hand). For each running run whose recorded process start time still matches, it lists the processes of that run, descendants included, with nice under 10 or an I/O priority other than best-effort 7 or idle, under the record's run id. A build outside any run record is not a matter of this check. The keeper, `pg-spawnd serve` and interactive sessions have no such record and stay at 0.
