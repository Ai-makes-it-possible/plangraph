# Run failure reasons experiment

D-7292 sets an hourly observation of terminal failed runs. Group each distinct run
by the UTC day it ended and its normalized failure reason. Show subtotals by
recorded host and the total across observed hosts. The current and preceding UTC
days overlap between polls so failures just before midnight are still seen.

An unknown reason opens a Keeper fix item at its first observation. A reason
without an existing fix gets a lane under the standing `RUN-FAILURE-TRACKING`
goal. This goal is registered before its first lane. A reason with an existing
live fix item reaches the incident threshold at three runs in
one UTC day. Link an existing item with a `Friction-Signature:` line in its
description or note. The first incident on a new item carries the count and UTC
day. Later polls use the same item and add at most one incident per reason and
day. The incident reports the count at delivery. The oversight inbox shows the
latest count.

## Measurement and decision

Before enabling, record seven complete UTC days of distinct terminal run counts
and manually linked reasons from the same record sources. Observe the next seven
complete UTC days with the hourly check enabled. Keep the run counts, distinct
reasons, above-threshold reason-days, automatic and manual item links, and elapsed
minutes from threshold crossing to the Keeper incident. Record unreadable run
records, failures missing an ID or a valid end time, and unavailable run
inventories as gaps in coverage.

Keep the rule if at least 90% of covered above-threshold reason-days have a
correctly linked incident within two hourly polls and an operator audit finds
zero duplicate reason-day incidents. Inspect all first-occurrence items for
mistaken grouping or routing. If the sample has no threshold crossings or lacks
the run records needed to verify the result, extend the observation before
deciding. Report the coverage and the denominator alongside the outcome.
