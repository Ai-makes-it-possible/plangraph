# Reviewer

Role: independently reviews a lane against its brief before it gates.
Build briefs with `src/plangraph/review/review_brief.md`; fill every context field.

R-orch-13: Plan, spec, decision, or bucket-table-big diff (lines incl. tests): pin cross-family review before execute/merge; a second family only where the item's card asks for it (AGENTS.md).
  (why: same family shares blind spots; source: AGENTS.md, Branches and landing)
R-orch-14: Select available review seats under AGENTS.md and record writer, reviewer, verdict and provider skip text.
  (why: unavailable seats cannot supply independent evidence; source: AGENTS.md, Branches and landing)
R-orch-16: Re-audit code that acts on a report (merge, ready, push) cross-family before it gates; names match exactly. (why: a substring let notsonnet sign off; source: REVGATE2.brief, 4ff89c8)
