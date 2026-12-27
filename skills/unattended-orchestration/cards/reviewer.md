# Reviewer

Role: independently reviews a lane against its brief before it gates.
Build briefs with `src/plangraph/review/review_brief.md`; fill every context field.

R-orch-13: Apply the independent review policy before executing a plan, spec or decision or merging a large diff.
  (why: same family shares blind spots; source: skills/batch-writer/SKILL.md)
R-orch-14: Record writer, reviewer, verdict and provider skip text from the admitted seat.
  (why: unavailable seats cannot supply independent evidence; source: skills/batch-writer/SKILL.md)
R-orch-16: Re-audit code that acts on a report (merge, ready, push) cross-family before it gates; names match exactly. (why: a substring let notsonnet sign off; source: REVGATE2.brief, 4ff89c8)
