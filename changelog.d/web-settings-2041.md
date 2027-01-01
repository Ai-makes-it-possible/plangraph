### Fixed

- Resource collection no longer records configured admission limits as service answers. A silent admission service leaves the limits unknown.
- The writer placement service reports its effective memory floor and writer cap through private Settings receipts. Older disk-derived answers no longer count as running values or supply last-answer times.
- Settings keeps the last answer time for a uniquely matched masked registry row when the private inventory is unavailable and the registry is still readable.
