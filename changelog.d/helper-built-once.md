The fleet projection helper is built once per run that selects Python shards, not only per full run, and a shard without a whole helper of its tree fails instead of compiling it again.
