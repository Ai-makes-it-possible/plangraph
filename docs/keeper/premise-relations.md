# Decisions that define or order an item

A claim is refused when a decision that is newer than the item names it. A decision that brought
the item into the plan does not count, when it says so in one of these forms in its decision
column:

- `Orders-Item: project:KEY`
- `Defines-Item: project:KEY`
- `GO-KEYS [project:KEY]` inside a GO ruling: the cell opens with `GO`, after the timestamp if it
  has one, or is a `RULINGS` cell with exactly one `GO` ruling. A row that says `NO GO` or holds a
  second or malformed `GO-KEYS` block does not count.

Several keys are separated by commas. An `Orders-Item:` or `Defines-Item:` list ends at `;`, at a
full stop or with the cell. A clause with other words directly after the last key, a clause in a
code span or in quotes (also one that is never closed) and a bare item id acknowledge nothing.

A clause covers only the key names inside it. If the same row names the item again outside the
clause, that mention counts as before. Other decisions count as before, and `show` still lists
the ordering decision under its linked decisions. The daemon that `plangraph keeper-policy
serve-merge-refresh` starts applies this to `show`, ready lists and claims.

For an older decision without such a clause, the router either adds the clause to the row, or
reads the row and runs `plangraph keeper reconfirm KEY D-NNN`.

`plangraph keeper alerts` in JSON form carries `force_stale_claims`, the number of claims that
passed the stale check with `force_stale` inside the alert window. When it is not zero it is also
listed as a finding.
