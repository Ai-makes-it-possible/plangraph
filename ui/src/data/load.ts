export type Loaded<T> = { ok: true; data: T } | { ok: false; reason: "missing" | "broken" }

export async function loadFile<T>(
  url: string,
  read: (raw: unknown) => T,
  get: (url: string, init?: RequestInit) => Promise<Response> = fetch,
): Promise<Loaded<T>> {
  let response: Response
  try {
    response = await get(url, { cache: "no-cache" })
  } catch {
    return { ok: false, reason: "missing" }
  }
  // Some static servers answer an unknown path with the start page.
  if (!response.ok || response.headers.get("content-type")?.startsWith("text/html")) {
    return { ok: false, reason: "missing" }
  }
  try {
    return { ok: true, data: read(await response.json()) }
  } catch {
    return { ok: false, reason: "broken" }
  }
}
