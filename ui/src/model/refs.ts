/** A reference of a question. `text` is what was written; `other` is no form and is only shown. */
export type Ref = { text: string } & (
  | { kind: "item"; key: string }
  | { kind: "decision"; id: string }
  | { kind: "pr"; repo: string; number: string }
  | { kind: "doc"; repo: string; path: string }
  | { kind: "other" }
)

const KEY = /^[a-z0-9][a-z0-9._-]*:[A-Za-z0-9][\w.-]*$/
const ID = /^[A-Za-z0-9][\w.-]*$/
const DECISION = /^(?:decision:)?(D-\d+)$/
const PULL = /^(?:pr:(?:([A-Za-z0-9][\w.-]*)#|#)?|#)(\d+)$/
const DOC = /^doc:(?:([A-Za-z0-9][\w.-]*):)?([\w.-]+(?:\/[\w.-]+)*)$/
const PREFIX = /^(item|decision|pr|doc):/

/** `project` is the question's own; a form that names no other refers to it. */
export function parseRef(text: string, project: string): Ref {
  const decision = DECISION.exec(text)
  if (decision) return { kind: "decision", id: decision[1]!, text }
  const pull = PULL.exec(text)
  if (pull) return { kind: "pr", repo: pull[1] ?? project, number: pull[2]!, text }
  const doc = DOC.exec(text)
  if (doc && !doc[2]!.split("/").some((part) => part === "." || part === "..")) {
    return { kind: "doc", repo: doc[1] ?? project, path: doc[2]!, text }
  }
  if (text.startsWith("item:")) {
    const named = text.slice(5)
    if (KEY.test(named)) return { kind: "item", key: named, text }
    if (ID.test(named)) return { kind: "item", key: `${project}:${named}`, text }
  }
  if (!PREFIX.test(text) && KEY.test(text)) return { kind: "item", key: text, text }
  return { kind: "other", text }
}

/** What running text names: `item:`, `pr:` and `doc:` forms, keys of known items, `D-<n>` and `#<n>`. */
const NAMED =
  /(?<![\w./-])(?:item|pr|doc):[^\s,;()<>"'`]*[\w]|(?<![\w:./-])[a-z0-9][a-z0-9._-]*:[A-Za-z0-9][\w-]*(?:\.[\w-]+)*|(?<![\w-])D-\d+(?![\w-])|(?<![\w&/#-])#\d+(?![\w-])/g

export function namedRefs(text: string, project: string, isItem: (key: string) => boolean): Ref[] {
  // A bare key counts only when it is one; after `item:` it is meant as a reference, as in a `Ref:` line.
  const found = (text.match(NAMED) ?? [])
    .map((name) => parseRef(name, project))
    .filter((ref) => ref.kind !== "other" && (ref.kind !== "item" || ref.text.startsWith("item:") || isItem(ref.key)))
  return [...new Map(found.map((ref) => [JSON.stringify({ ...ref, text: "" }), ref])).values()]
}

/** The address of a pull request or a document; null for a repository the table does not hold. */
export function refHref(ref: Ref, repositories: Map<string, string>): string | null {
  if (ref.kind !== "pr" && ref.kind !== "doc") return null
  const repository = repositories.get(ref.repo)
  if (!repository) return null
  return `https://github.com/${repository}/${ref.kind === "pr" ? `pull/${ref.number}` : `blob/HEAD/${ref.path}`}`
}
