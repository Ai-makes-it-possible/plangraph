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

/** The day `days` days from now, in UTC. */
export const inDays = (days: number) => new Date(Date.now() + days * 24 * HOUR).toISOString().slice(0, 10)

export const PIERS_HOLDS = "the order of all building work at the harbour and the booking of both crews for the whole of next spring"
export const PIERS_WAITS = "the start of the plan, because both crews are booked by the order and neither pier may be opened before it is known"
export const FENCE_HAPPENS = "on Friday the old fence comes down and the sheep stay in the barn until a new one is chosen, which costs feed every single day"

/** Four questions in the forms that real ones take, and the one item that waits for one of them. */
export const four = () => {
  const asked = (days: number) => ({ ...owner, kind: "question", created_at: ago(days * 24 * HOUR) })
  const chosen = (options: object[], byDefault: string | null, deadline: string | null, blocks: string) => ({ options, default: byDefault, deadline, blocks })
  return [
    // No default, in the older words, with a recommendation and an old check.
    item("harbour", "Q-PIERS", "open", "PLAN", [], {
      ...asked(9),
      title: "Which pier do we build first?",
      choices: chosen([option("north", "North pier", "The ferry moves first."), option("south", "South pier", "The boats move first.")], null, null, PIERS_HOLDS),
      description: text("Recommended: north", `No default: ${PIERS_WAITS}`, "Ref: D-12", `Live: read ${ago(50 * HOUR)} the crew calendar`),
    }),
    // The recommendation differs from the default.
    item("harbour", "Q-LIGHT", "open", "PLAN", [], {
      ...asked(4),
      title: "Which lamps go on the quay?",
      choices: chosen([option("keep", "Keep the old lamps", "No work, a high bill."), option("led", "New lamps", "A week of work, a low bill.")], "keep", inDays(3), "the wiring of the quay"),
      description: text("Recommended: led", "Ref: D-12", "Live: no"),
    }),
    item("harbour", "WIRING", "open", "PLAN", ["Q-LIGHT"], { title: "Wire the quay" }),
    // An older item: a default and no line for a recommendation.
    item("orchard", "Q-PUMP", "open", null, [], {
      ...asked(2),
      title: "Shall the pump run at night?",
      choices: chosen([option("yes", "Run it", "The tank is empty by June."), option("no", "Leave it off", "The young trees get less water.")], "no", null, "the watering of the young trees"),
      description: text("Ref: D-12", `Live: read ${ago(30 * HOUR)} the pump log`),
    }),
    // No default, with a day.
    item("orchard", "Q-FENCE", "open", null, [], {
      ...asked(6),
      title: "What replaces the old fence?",
      choices: chosen([option("wire", "Wire", "Cheap, and soon bent."), option("hedge", "A hedge", "Slow, and it lasts.")], null, inDays(5), "the move of the sheep"),
      description: text(`No default: ${FENCE_HAPPENS}`, "Ref: D-12", `Live: read ${ago(HOUR)} the fence walk`),
    }),
  ]
}
