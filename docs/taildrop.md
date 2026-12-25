# Taildrop fetcher ownership

One fetcher per host drains the shared Taildrop inbox. Senders name files
`owner__filename` and never drain the inbox themselves.

```
plangraph taildrop-sort [--dry-run] [--timeout-seconds N]
```

The root is `PLANGRAPH_TAILDROP_ROOT` (default `~/fleet/taildrop`). One lock on it
is held through fetch and sort; a second run is refused with exit 3. The fetch is
`tailscale file get --wait=false --conflict=rename` with 30 seconds (1 to 3600 by
`--timeout-seconds`). A missing, failing or stalled fetch is stopped, reported as
`fetch unavailable` with exit 0, and nothing is sorted.

Only names are read, never contents. `owner__rest` moves to `owner/rest` when the
owner starts with a lowercase letter, holds only lowercase letters, digits and
dashes and is not `incoming`; a leading dot or dash of `rest` gets `_`. Every
other name, including one with control characters, moves unchanged to `unsorted`
and is logged in `sort.log`. A clash takes `.1`, `.2` and so on; no file is
replaced and the mode is kept. A move that linked a file and could not remove the
incoming name is finished by the next run without a second copy. Links in
`incoming` are skipped, a linked destination directory is refused (exit 3) and the
source stays for the next run.

`--dry-run` reports the number of waiting files, whether `tailscale` is found and
whether the lock is free, writes nothing, and exits 1 when a run could not fetch.

On Linux `setup apply` writes `taildrop-sort.service` and its one-minute timer and
runs `~/.local/bin/plangraph`; a second apply skips them. It does not reload or
enable anything. Replacing an earlier fetcher's units, enabling the timer and
removing the old script are a separate operator step.
