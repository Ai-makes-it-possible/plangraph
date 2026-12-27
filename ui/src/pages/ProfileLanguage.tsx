import { useState, type FormEvent } from "react"
import type { Owner } from "@/data/useOwner"

/** Keep the profile fields held by the existing form and store this login's language. */
export function ProfileLanguage({ owner }: { owner: Owner }) {
  const [draft, setDraft] = useState<string>()
  const [notice, setNotice] = useState("")
  const [busy, setBusy] = useState(false)
  const state = owner.state
  if (!state?.loginHeader || !state.login || (!state.canWrite && !state.reader)) return null
  const { profile } = state
  const saved = profile?.language ?? ""
  const language = draft ?? saved
  const save = async (event: FormEvent) => {
    event.preventDefault()
    const service = owner.service()
    setBusy(true)
    setNotice("")
    const result = await service.profile({
      request_id: crypto.randomUUID(), language: language.trim(),
      name: profile?.name ?? "", colours: profile?.colours ?? "system",
      order: profile?.order ?? [], replaces: profile?.seq ?? 0,
    })
    if (!service.current()) return
    const read = await owner.read(true)
    if (!service.current()) return
    setBusy(false)
    if (result.kind === "saved") {
      if (read) setDraft(undefined)
      setNotice("Language saved")
    } else {
      setNotice(result.kind === "refused" || result.kind === "conflict" ? result.reason : "The language save could not be confirmed.")
    }
  }
  return (
    <form onSubmit={save} className="mx-auto flex w-full max-w-5xl flex-wrap items-end gap-2 px-3 pt-3 sm:px-4 sm:pt-4">
      <label className="flex flex-col gap-1 text-sm font-medium">
        Profile language for dates and numbers
        <input value={language} maxLength={12} placeholder="Page default" onChange={(event) => setDraft(event.target.value)}
          className="min-h-10 min-w-0 rounded-lg border bg-card px-2" />
      </label>
      <button type="submit" disabled={busy || language.trim() === saved}
        className="min-h-10 rounded-lg border px-3 text-sm disabled:opacity-50">Save language</button>
      {notice && <p role="status" className="w-full text-sm">{notice}</p>}
    </form>
  )
}
