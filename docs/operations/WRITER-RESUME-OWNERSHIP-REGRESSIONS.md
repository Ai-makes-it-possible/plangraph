# Cooperative resume ownership regression tests

The `lane_admit` integration target exercises `pg-spawnd writer-resume` with disposable
records, receipts, worktrees and a scripted Keeper. Filter it with `claim::`.

The post-handoff cases identify the Keeper calls by verb and key and check the exact epoch
of each release. They cover host construction, configuration, base validation, round
admission and the first resumed-record save. On replay, a saved `landing_resume` field can
coexist with a stop receipt. The fixture checks that both files agree before the supervisor
may consume the stop. It also retries a refused release using the retained grant proof.

The stopped and completed cases check the supervisor's published outcome. A second
cooperative stop retains the run's grant. A completed publication retry releases the run's
grant and leaves the launcher and scope parent grants with their holders. The publication
fixture uses a disposable Git checkout and a synthetic check receipt.
