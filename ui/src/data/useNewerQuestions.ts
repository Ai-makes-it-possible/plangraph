import { useCallback, useEffect, useMemo, useState } from "react"
import { dropStored, readStored, storedKeys, writeStored } from "@/lib/useStored"
import { isRaw, type Raw } from "./check"
import { shownParts, withQuestion, type Item } from "./plan"

const PREFIX = "plangraph-ui.question:"
const EMPTY = new Map<string, Raw>()

/** Read the cached questions once their login has been admitted. */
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

/** The stored questions have no owner when the login marker is missing. */
export const learnedBy = () => readStored(BY)

/** What was learned for one login is not kept for another. */
export function forgetQuestions() {
  storedKeys(PREFIX).forEach(dropStored)
  dropStored(BY)
}

/** Questions that the service has shown to be newer than the plan file, each until the file holds the same text. */
export function useNewerQuestions(items: Item[], person: number, login: string | null) {
  const [held, setHeld] = useState<{ person: number; login: string; questions: Map<string, Raw> } | null>(null)
  const newer = login && held?.person === person && held.login === login ? held.questions : EMPTY
  useEffect(() => {
    const by = learnedBy()
    if (!by || (login && login !== by)) forgetQuestions()
    setHeld(login ? { person, login, questions: login === by ? load() : EMPTY } : null)
  }, [person, login])
  useEffect(() => {
    const caughtUp = items.filter((item) => {
      const question = newer.get(item.key)
      return question && JSON.stringify(shownParts(question)) === JSON.stringify(item.shown)
    })
    if (!caughtUp.length) return
    for (const item of caughtUp) dropStored(PREFIX + item.key)
    if (!storedKeys(PREFIX).length) dropStored(BY)
    setHeld((old) => old && {
      ...old,
      questions: new Map([...old.questions].filter(([key]) => !caughtUp.some((item) => item.key === key))),
    })
  }, [items, newer])
  const asked = useMemo(
    () => (newer.size ? items.map((item) => (newer.has(item.key) ? withQuestion(item, newer.get(item.key)!) : item)) : items),
    [items, newer],
  )
  const learn = useCallback(
    (key: string, question: Raw) => {
      if (!login) return
      if (learnedBy() !== login) forgetQuestions()
      writeStored(PREFIX + key, JSON.stringify(question))
      writeStored(BY, login)
      setHeld((old) => {
        const same = old?.person === person && old.login === login
        return { person, login, questions: new Map(same ? old.questions : EMPTY).set(key, question) }
      })
    },
    [login, person],
  )
  return { items: asked, learn }
}
