# Host namespace cutover

`plangraph namespace` moves the named AutoOS state directories to the plangraph names and leaves a
compatibility link at each old path. Setup never moves anything.

## Commands

| Command | Effect | Exit |
| --- | --- | --- |
| `plangraph namespace inventory` | prints the rows of `setup/manifest.toml`, their consumers and the operator task; reads no host path | 0 |
| `plangraph namespace check` | reports drift and writes nothing | 0 clean, 1 drift, 2 refused |
| `plangraph namespace apply`, `apply --dry-run` | previews and writes nothing | 0, 2 refused |
| `plangraph namespace apply --yes` | moves the `state` rows | 0, 2 refused, 3 refused after a move |

Any other argument is a usage error with exit 2.

## Rows

`@STATE@` is `$XDG_STATE_HOME`, or `~/.local/state` when that is unset or empty. A `@STATE@` row also
covers the same name below `~/.local/state`. Only `state` rows are moved: breaker, fleet-poll and
ctx-watchdog. `secret`, `container` and `operator` rows are reported as `operator-only`; a secret
that already moved counts only with mode 0600 (directories 0700), and never on Windows.

## Imports first

Run `unit-breaker migrate` before the cutover. While legacy breaker content is in use, every form
of `check` and `apply` refuses until the import's marker is there. Legacy `daily-gate` state needs
the marker of `cost-gate migrate` in the same way. This build has no `cost-gate` command, so a host
with that state cannot be cut over yet. The breaker import copies, so the cutover keeps the old
directory under `plangraph/legacy-namespace/` and links the old name to the active state.

## Safety

- `apply --yes` holds `plangraph/namespace-migration.plangraph-lock`, the lock of the breaker
  import and of a running wrapped command; while one runs, the cutover refuses as busy.
- A link on the way to a path, two copies of a name, a manifest path that leaves its root, an
  unknown kind and a moved row that contains another row are refused.
- A refusal after a move undoes the completed moves. A name that somebody else took meanwhile is
  left alone and reported; both copies stay.
- A run cut off between a move and its link is finished by the next `apply --yes`.
- A rename across file systems is refused; move that directory by hand.

## Operator sequence

1. `plangraph namespace inventory`, then the imports above.
2. `plangraph namespace apply`; read every row.
3. Stop the consumers of the rows, run `plangraph namespace apply --yes`, start them again.

The operator's own steps, tracked as `plangraph:HOST-NAMESPACE-OPERATOR`:

| Consumer | Action |
| --- | --- |
| Gateway containers | stop them, move `ai-stack` to `.local/share/plangraph/ai-stack`, keep the old bind path as a link, verify the mounts, start them |
| Shell profile, `environment.d` | source `.config/plangraph/omnigraph.env`; link `60-plangraph-omnigraph.conf` to it |
| Hooks and user units | point env, config and state references at the plangraph names |
| Daily cost gate | convert the old limits by hand into `.config/plangraph/daily-gate.toml` |

Rollback: stop the consumers, remove only the links made here, rename each new path back to its old
path, restore profile and unit references, start and verify. Delete no host state.
