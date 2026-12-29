Hand-started writers can copy registry library artifacts from an idle Cargo
pool slot into an empty target and report the copy time and size at startup.
The copy protects build disk headroom, preserves the target's access policy,
and gives way to a cold launch after five seconds.
