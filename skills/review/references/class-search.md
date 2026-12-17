# Reviewing fixes

## Class-Search check

For each fix of a failing test or review finding, verify the whole-class regression.
On an equipped seat use `pg-policy --class-search FIX_SHA` to check its
`Class-Search: <pattern> -> <n> hits, <m> changed` line. If the tool is unavailable,
record that, inspect the cited search within scope and request the mandatory check
from the driver. Report the check as pending and withhold approval until the driver
supplies a passing result for the fix. If a verdict is due while pending, use the seat's
negative verdict.
On a checkout of the branch under review, a descendant commit can record
`Class-Search: <fix-sha8> <pattern> -> <n> hits, <m> changed` in its body.
Use `pg-policy --class-search --train-delta FIX_SHA` only for a train delta review
that covers the resolution. It exempts single-parent `Train N: resolve` commits.

## Later rounds

On resume or when the brief supplies previous findings and the writer's answers, review
the delta since the last reviewed head. Verify every earlier HIGH or MED was fixed or
refuted with evidence. Reopen a refuted finding only with new evidence.

Report new findings at any severity on changed hunks. On code unchanged since your first
review, report HIGH only with a reproduction you ran. Other new findings there are NEW-REQ.
When the brief says the base changed, review the whole range it assigns. When a scripted
driver's brief assigns the same head after a refutation, reassess each earlier finding against
the code and the writer's evidence. Keep it with the reason the refutation fails or drop it.
