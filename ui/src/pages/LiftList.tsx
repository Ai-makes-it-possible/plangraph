import type { LiftList as List } from "@/data/owner"
import type { Option } from "@/data/plan"
import { useFormats } from "@/lib/locale"

/** The items that one option frees: exactly the keys and titles of the list, in its order. */
export function LiftList({ list, options }: { list: List; options: Option[] }) {
  const { plural } = useFormats()
  const label = options.find((option) => option.id === list.option)?.label || list.option
  return (
    <section data-testid="lift-list" className="flex flex-col gap-1.5">
      <h2 className="text-sm font-semibold [overflow-wrap:anywhere]">
        “{label}” frees {plural(list.items.length, "item")}
      </h2>
      <ul className="flex flex-col gap-1">
        {list.items.map((each) => (
          <li key={each.key} className="flex flex-col border px-2.5 py-1.5 text-sm [overflow-wrap:anywhere]">
            <span>{each.title}</span>
            <span className="font-mono text-[11px] text-muted-foreground">{each.key}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}
