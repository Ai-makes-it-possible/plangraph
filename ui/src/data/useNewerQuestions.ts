import { useCallback, useEffect, useMemo, useState } from "react"
import { dropStored, readStored, storedKeys, writeStored } from "@/lib/useStored"
import { isRaw, type Raw } from "./check"
import { shownParts, withQuestion, type Item } from "./plan"

const PREFIX = "plangraph-ui.question:"

function load(): Map<string, Raw> {
  return new Map(
    storedKeys(PREFIX).flatMap((stored): [string, Raw][] => {
      try {
        const question: unknown = JSON.parse(readStored(stored) ?? "null")
        return isRaw(question) ? [[stored.slice(PREFIX.length), question]] : []
      } catch {
        return []
      }
    }),
  )
}

/** The login the stored questions were learned for; kept only while there are some. */
const BY = "plangraph-ui.learned-by"

export const learnedBy = () => readStored(BY)

/** What was learned for one login is not kept for another. */
export function forgetQuestions() {
  storedKeys(PREFIX).forEach(dropStored)
  dropStored(BY)
}

/** Questions that the service has shown to be newer than the plan file, each until the file holds the same text. */
export function useNewerQuestions(items: Item[], person: number, login: string | null) {
  const [newer, setNewer] = useState(load)
  // Another `person` starts from what storage still holds.
  useEffect(() => setNewer(load()), [person])
  useEffect(() => {
    const caughtUp = items.filter((item) => {
      const question = newer.get(item.key)
      return question && JSON.stringify(shownParts(question)) === JSON.stringify(item.shown)
    })
    if (!caughtUp.length) return
    for (const item of caughtUp) dropStored(PREFIX + item.key)
    setNewer((old) => new Map([...old].filter(([key]) => !caughtUp.some((item) => item.key === key))))
  }, [items, newer])
  const asked = useMemo(
    () => (newer.size ? items.map((item) => (newer.has(item.key) ? withQuestion(item, newer.get(item.key)!) : item)) : items),
    [items, newer],
  )
  const learn = useCallback(
    (key: string, question: Raw) => {
      writeStored(PREFIX + key, JSON.stringify(question))
      if (login) writeStored(BY, login)
      setNewer((old) => new Map(old).set(key, question))
    },
    [login],
  )
  return { items: asked, learn }
}
