## Public scrub coverage for the keeper merge-refresh fixture

The forge fixture exercises repository matching with a literal `ssh://` Git
remote. Keep the URL visible in the Rust fixture so the public scrub can scan it.
The allowance in `tools/split/scrub_ci.toml` matches the fixture path, the `email`
rule, and the SHA-256 of the synthetic SSH user and host value.
