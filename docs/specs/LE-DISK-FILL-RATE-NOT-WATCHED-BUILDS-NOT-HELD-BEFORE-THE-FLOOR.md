# Observe and report holds on the work drive

D-7353 follow-up at base 8dd021459. The installed pressure sampler already
projects the floor from successive measurements, rejects new builds and
requests hygiene in the same tick. Include configured hand-writer roots
in its samples. A missing configured root keeps an established hold in
force. During a hold, hygiene targets that device's configured resume line.

Keep routing delivery and enqueue an independent, retryable Keeper message
for the attended inbox on hold, alarm and resume. Verify the production
bridge receives both recipients with stable, distinct event IDs. The host
drill checks the attended receipt within 15 minutes, followed by recovery.

With explicit host opt-in, the sampler pauses its UID's youngest Cargo build
on each held device. Resolve a build's explicit target before falling back to
its working directory. Retain its process tree and leases while paused, and
resume the recorded tasks on recovery or opt-out. Persist process identities
before sending signals and use Linux pidfds to avoid signaling reused PIDs.
The fixture drives the sampler with two running Cargo stand-ins on the same
filesystem and verifies that the youngest is stopped and then resumed.
