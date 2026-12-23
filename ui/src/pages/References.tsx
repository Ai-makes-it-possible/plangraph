import type { GroupsFile } from "@/data/groups"
import type { PlanFile } from "@/data/plan"
import { hrefOf } from "@/lib/route"
import type { ItemIndex } from "@/model/details"
import { jumpTo } from "@/model/jump"
import type { Question } from "@/model/questions"
import { refHref, type Ref } from "@/model/refs"

const LINK = "inline-flex min-h-10 min-w-10 items-center rounded-md underline underline-offset-4 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"

interface Props {
  question: Question
  index: ItemIndex
  plan: PlanFile
  groups: GroupsFile
}

export function References({ question, index, plan, groups }: Props) {
  const { item, refs } = question

  const shown = (ref: Ref) => {
    if (ref.kind === "item") {
      const found = index.byKey.get(ref.key)
      if (!found) return `${ref.key} (not in the plan)`
      return (
        <a href={hrefOf(jumpTo(found, groups, { page: "questions", key: item.key }))} className={`${LINK} gap-2`}>
          <span>{found.title || found.id}</span>
          <span className="font-mono text-[11px] text-muted-foreground">{found.key}</span>
        </a>
      )
    }
    if (ref.kind === "decision") return `${ref.id}: ${plan.decisionText.get(ref.id) ?? "text not in this file"}`
    const href = refHref(ref, plan.repositories)
    if (!href) return ref.text
    return (
      <a href={href} target="_blank" rel="noreferrer" className={LINK}>
        {ref.text}
      </a>
    )
  }

  if (!refs.length) return null
  return (
    <section data-testid="references" className="flex flex-col gap-1.5">
      <h2 className="text-sm font-semibold">References</h2>
      <ul className="flex flex-col gap-1 text-sm">
        {refs.map((ref, i) => (
          <li key={i} className="[overflow-wrap:anywhere]">
            {shown(ref)}
          </li>
        ))}
      </ul>
    </section>
  )
}
