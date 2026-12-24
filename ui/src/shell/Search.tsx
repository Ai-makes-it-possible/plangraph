import { Search as SearchIcon } from "lucide-react"
import { useDeferredValue, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react"
import { STATE } from "@/graph/states"
import type { Item } from "@/data/plan"
import { ProjectMark } from "@/pages/ProjectMark"
import { chosen, search, type PlainTitle } from "@/model/search"

interface Props {
  items: Item[]
  project: string | null
  /** The name to show for a project. */
  nameOf: (project: string) => string
  plainOf: PlainTitle
  pick: (item: Item) => void
}

export function Search({ items, project, nameOf, plainOf, pick }: Props) {
  const input = useRef<HTMLInputElement>(null)
  const [query, setQuery] = useState("")
  const [active, setActive] = useState(0)
  const [shown, setShown] = useState(false)
  const wanted = useDeferredValue(query)
  const results = useMemo(() => search(items, wanted, project, plainOf), [items, wanted, project])
  const open = shown && wanted.trim().length >= 2

  useEffect(() => {
    const focus = (event: globalThis.KeyboardEvent) => {
      const target = event.target as HTMLElement | null
      if (event.key !== "/" || event.ctrlKey || event.metaKey || target?.closest("input, textarea")) return
      event.preventDefault()
      input.current?.focus()
    }
    addEventListener("keydown", focus)
    return () => removeEventListener("keydown", focus)
  }, [])

  useEffect(() => {
    document.getElementById(`hit-${active}`)?.scrollIntoView({ block: "nearest" })
  }, [active])

  const choose = (item: Item | undefined) => {
    if (!item) return
    setQuery("")
    input.current?.blur()
    pick(item)
  }

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault()
      const step = event.key === "ArrowDown" ? 1 : -1
      setActive((i) => (results.length ? (i + step + results.length) % results.length : 0))
    } else if (event.key === "Enter") {
      // The rows on screen may still be those of what was typed before.
      choose(chosen(items, query, { query: wanted, results }, active, project, plainOf))
    } else if (event.key === "Escape") {
      event.preventDefault()
      setQuery("")
      input.current?.blur()
    }
  }

  return (
    <div className="relative min-w-0 flex-1 sm:max-w-md">
      <SearchIcon className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" />
      <input
        ref={input}
        type="search"
        role="combobox"
        aria-label="Search items"
        aria-expanded={open}
        aria-controls="search-results"
        aria-activedescendant={open && results.length ? `hit-${active}` : undefined}
        placeholder="Search items  ( / )"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value)
          setActive(0)
          setShown(true)
        }}
        onFocus={() => setShown(true)}
        onBlur={() => setShown(false)}
        onKeyDown={onKeyDown}
        className="h-10 w-full rounded-lg border bg-card pr-3 pl-9 text-sm outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
      />
      {open && (
        <ul
          id="search-results"
          role="listbox"
          aria-label="Search results"
          className="absolute top-11 left-0 z-30 max-h-[70dvh] w-full overflow-auto rounded-lg border bg-card shadow-lg max-sm:fixed max-sm:inset-x-2 max-sm:top-14 max-sm:w-auto"
        >
          {results.map((item, i) => (
            <li
              key={item.key}
              id={`hit-${i}`}
              role="option"
              aria-selected={i === active}
              // Keeps the focus, so the list is still there when the click arrives.
              onPointerDown={(e) => e.preventDefault()}
              onClick={() => choose(item)}
              onPointerEnter={() => setActive(i)}
              className="flex min-h-12 cursor-pointer flex-col justify-center gap-0.5 border-b px-3 py-1.5 last:border-b-0 aria-selected:bg-muted"
            >
              <span className="flex items-center gap-2 text-xs text-muted-foreground">
                <span className={`size-2 shrink-0 rounded-full ${STATE[item.state].dot}`} />
                <span className="shrink-0">{STATE[item.state].label}</span>
                <span className="min-w-0 truncate font-mono">{item.id}</span>
                <span className="ml-auto flex max-w-[40%] shrink-0 items-center gap-1.5">
                  <ProjectMark project={item.project} />
                  <span className="truncate">{nameOf(item.project)}</span>
                </span>
              </span>
              <span className="truncate text-sm" title={plainOf(item) ? item.title : undefined}>
                {plainOf(item) ?? item.title}
              </span>
            </li>
          ))}
          {!results.length && <li className="px-3 py-3 text-sm text-muted-foreground">No item matches.</li>}
        </ul>
      )}
    </div>
  )
}
