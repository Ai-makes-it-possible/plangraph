Deploy one systemd-owned sccache service per build host with storage on the profile's build drive. Keep compiler execution in the client, reject daemon startup from managed Cargo clients, and report cache hits and errors in oversight.
Pin sccache 0.21.0 for incremental Rust builds and cross-checkout cache keys. Preserve embedded manifest and output paths in cache keys.
Scope the daemon startup guard to managed build commands so private caches can start with the same Cargo configuration.
