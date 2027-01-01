Proof files of plan items.

Each plan item that a pull request completes has `done.d/<project>/<ID>.toml` with the proof of every
done point (see docs/ci-gate.md, section "Done-point proofs"). The gate is on for every base that holds this file.
