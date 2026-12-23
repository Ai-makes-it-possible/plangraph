/** Invented questions about a harbour and an orchard. */
import { item } from "./fixtures.ts"

const HOUR = 3_600_000
export const ago = (ms: number) => new Date(Date.now() - ms).toISOString()
const owner = { waits_on_operator: true }
const option = (id: string, label: string, consequence: string) => ({ id, label, consequence })
const choices = (over: object = {}) => ({
  options: [option("blue", "Blue", "It reads well at dusk."), option("green", "Green", "It matches the sheds.")],
  default: "blue",
  deadline: null,
  blocks: "the new signs",
  ...over,
})
const text = (...lines: string[]) => `The old signs are faded.\n\nDecision parts:\n${lines.join("\n")}`
const days = [option("mon", "Monday", "The yard is quiet."), option("tue", "Tuesday", "The barge is in."), option("fri", "Friday", "The crew is short.")]
export const MARKUP = '<img src=x onerror="window.hit=1">'

export const items = () => [
  item("harbour", "Q-COLOUR", "open", "SIGNS", [], {
    ...owner,
    title: "Which colour should the harbour signs have?",
    kind: "question",
    choices: choices({ deadline: "2020-01-01" }),
    created_at: ago(10 * 24 * HOUR),
    description: text(
      "Ref: item:harbour:PAINT",
      "Ref: decision:D-12",
      "Ref: D-99",
      "Ref: pr:#3",
      "Ref: doc:docs/signs.md",
      "Ref: pr:elsewhere#4",
      "Ref: https://elsewhere.invalid/x",
      "Live: no",
    ),
  }),
  item("harbour", "PAINT", "open", "SIGNS", ["Q-COLOUR"], { priority: 8, title: "Paint the signs" }),
  item("harbour", "INSTALL", "open", "SIGNS", ["PAINT"], { title: "Install the signs" }),
  item("harbour", "Q-DAYS", "claimed", "PLAN", [], {
    ...owner,
    title: "On which days may the crane run?",
    choices: choices({ options: days, default: null }),
    description: text("No default: the tides decide.", "Several answers: yes", "Ref: D-12", `Live: read ${ago(HOUR)} the tide table`),
  }),
  item("harbour", "T-KEY", "open", "OPS", [], { ...owner, title: "Fit the new gate key", kind: "operator_task", wait: "task" }),
  item("orchard", "Q-OLD", "open", null, [], { ...owner, title: "<b>Shall we keep the old ladder?</b>", description: MARKUP }),
  item("orchard", "Q-STALE", "open", null, [], {
    ...owner,
    title: "Which ladder do we buy?",
    choices: choices(),
    description: text("Ref: D-12", `Live: read ${ago(72 * HOUR)} the store list`),
  }),
  item("orchard", "Q-DONE", "done", null, [], { ...owner, title: "Was the fence mended?", choices: choices() }),
]
export const extra = { decision_text: { "D-12": "The harbour uses two colours at most." }, repositories: { harbour: "example-org/harbour" } }
