# Operating-system priority of fleet work

Agent runs and review seats start at nice 10, builds, checks and tests at nice 15, both at I/O best-effort level 7 (below normal on Windows). `pg_worker_core::priority` is the one owner and never raises a process back; a service the user manager starts gets the same as unit properties.

The `run.priority` oversight check (`plangraph oversight run --check run.priority`) lists fleet run and build processes still at nice 0 with pid, run and command. The keeper, `pg-spawnd serve` and interactive sessions carry no run or build marker and stay at 0.
