import { useHashValue } from "./route"

/** Keep a page's controls in its hash and preserve unrelated controls when one changes. */
export function usePageOptions() {
  const [path, query] = useHashValue().split(/\?(.*)/s)
  const options = new URLSearchParams(query)
  const setOptions = (values: Record<string, string | null>) => {
    const next = new URLSearchParams(options)
    for (const [key, value] of Object.entries(values)) {
      if (value !== null) next.set(key, value)
      else next.delete(key)
    }
    const suffix = next.toString()
    history.replaceState(history.state, "", `${path}${suffix ? `?${suffix}` : ""}`)
    dispatchEvent(new HashChangeEvent("hashchange"))
  }
  return { options, setOptions }
}
