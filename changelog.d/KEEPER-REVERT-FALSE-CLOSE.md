- Add `plangraph keeper --as router revert-close` (one item or `--from FILE`): the
  router takes a `done` item back to `open` with an audited reason and decision.
  The automatic close then needs a newer landing or a newer GO row. Needs Keeper
  migration 31 (`plangraph keeper-restart --revert-close`).
