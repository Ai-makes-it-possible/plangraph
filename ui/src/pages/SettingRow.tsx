import { Check, Circle, TriangleAlert } from "lucide-react"
import type { Setting, SettingChange } from "@/data/settings"
import type { Owner } from "@/data/useOwner"
import { useFormats } from "@/lib/locale"
import { stateOf } from "@/model/settings"
import { SettingEdit, type SettingEditState } from "./SettingEdit"

const MARKS = {
  yes: [Check, "In force"],
  no: [TriangleAlert, "Differs"],
  unknown: [Circle, "Not known"],
} as const

/** Give one setting a compact summary, with source, running value and edit on demand. */
export function SettingRow({ setting, now, owner, change, open, toggle, edit, update }: {
  setting: Setting; now: number; owner: Owner; change?: SettingChange; open: boolean
  toggle: (open: boolean) => void; edit?: SettingEditState; update: (change: Partial<SettingEditState>) => void
}) {
  const { duration, number } = useFormats()
  const { name, value, file, line, hosts, projects, inForce, hidden } = setting
  const [Icon, label] = MARKS[inForce]
  const visible = hidden ? "hidden" : value ?? "not set"
  const changed = !hidden && setting.default !== null && value !== setting.default
  return (
    <li data-testid="setting" className="min-w-0">
      <details open={open} onToggle={(event) => {
        if (event.currentTarget.open !== open) toggle(event.currentTarget.open)
      }}>
        <summary className="flex h-10 min-w-0 cursor-pointer items-center gap-2 px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring">
          <Icon className={`size-4 shrink-0 ${inForce === "no" ? "text-warn" : "text-muted-foreground"}`} aria-label={label} role="img" />
          <span className="min-w-0 flex-1 truncate font-medium">{name}</span>
          {changed && <span className="rounded border px-1 text-xs text-muted-foreground">changed</span>}
          <span className="max-w-[40%] truncate font-mono text-xs">{visible}</span>
        </summary>
        <div className="grid gap-1 border-t px-3 py-2 text-sm wrap-anywhere">
          <p className="font-mono">{visible}</p>
          <p className={inForce === "no" ? "text-warn" : "text-muted-foreground"}>{stateOf(setting, now, duration)}</p>
          <p>Running value: {hidden ? "hidden" : setting.running ?? "not known"}</p>
          <p>Default: {hidden ? "hidden" : setting.default ?? "not recorded"}</p>
          <p className="text-xs text-muted-foreground">Computers: {hosts} · Projects: {projects} · {file}{line !== null && ` line ${number(line)}`}</p>
          {owner.state?.canWrite && !hidden && (
            <SettingEdit setting={setting} bounds={owner.state.editableSettings?.get(setting.id)}
              wish={owner.state.settings?.get(setting.id)} {...{ owner, change, edit, update }} />
          )}
        </div>
      </details>
    </li>
  )
}
