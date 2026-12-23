- Add `plangraph keeper --as router revert-close` (one item or `--from FILE`): the
  router takes a `done` item back to `open` with an audited reason and decision.
  One decision takes an item back once; the automatic close then needs a newer
  landing or a newer GO row that binds its pull request and head. Needs Keeper
  migration 31 (`plangraph keeper-restart --revert-close`).
