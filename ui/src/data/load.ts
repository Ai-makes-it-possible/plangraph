export type Failure = "missing" | "broken"
export type Loaded<T> = { ok: true; data: T } | { ok: false; reason: Failure }

export const LIMIT_MS = 20_000

/** "missing" is a file that is not there; every other failure means it could not be read. */
export async function loadFile<T>(
  url: string,
  read: (raw: unknown) => T,
  get: (url: string, init?: RequestInit) => Promise<Response> = fetch,
  limit = LIMIT_MS,
): Promise<Loaded<T>> {
  try {
    // A redirect could lead to another server, so none is followed.
    const response = await get(url, { cache: "no-cache", redirect: "error", signal: AbortSignal.timeout(limit) })
    if (response.status === 404) return { ok: false, reason: "missing" }
    if (!response.ok) return { ok: false, reason: "broken" }
    // Some static servers answer an unknown path with the start page.
    if (response.headers.get("content-type")?.startsWith("text/html")) return { ok: false, reason: "missing" }
    return { ok: true, data: read(await response.json()) }
  } catch {
    return { ok: false, reason: "broken" }
  }
}
