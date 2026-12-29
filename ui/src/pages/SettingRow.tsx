import { Check, TriangleAlert } from "lucide-react"
import type { Setting, SettingChange } from "@/data/settings"
import type { Owner } from "@/data/useOwner"
import { bytes, storage } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import { READ_BY_COMPUTER, stateOf } from "@/model/settings"
import { SettingEdit, type SettingEditState } from "./SettingEdit"

const MARKS = {
  yes: [Check, "In force"],
  no: [TriangleAlert, "Differs"],
  unknown: [null, "Not known"],
} as const

/** Keep exact strings for editing and round only the closed row's display. */
function summaryValue(setting: Setting, visible: string, { number, locale }: Pick<ReturnType<typeof useFormats>, "number" | "locale">) {
  const { hidden, value, name, id } = setting
  if (hidden || !value || !/^-?\d+(?:\.\d+)?$/.test(value)) return visible
  const amount = Number(value)
  if (/(?:^|[ _.,-])bytes\b/i.test(`${name} ${id}`)) {
    if (amount < 1e6 || !Number.isFinite(amount)) return visible
    if (amount < 1e9) return bytes(amount, number)
    const { amounts, unit } = storage([amount / 1e9], number)
    return `${amounts[0]} ${unit}`
  }
  return Math.abs(amount) >= 1000 && Number.isSafeInteger(amount) ? new Intl.NumberFormat(locale).format(amount) : visible
}

/** Give one setting a compact summary, with source, running value and edit on demand. */
export function SettingRow({ setting, now, owner, change, open, toggle, edit, update }: {
  setting: Setting; now: number; owner: Owner; change?: SettingChange; open: boolean
  toggle: (open: boolean) => void; edit?: SettingEditState; update: (change: Partial<SettingEditState>) => void
}) {
  const { duration, number, locale } = useFormats()
  const { name, value, file, line, hosts, projects, inForce, hidden } = setting
  const [Icon, mark] = MARKS[inForce]
  const label = setting.registry && inForce === "yes" ? READ_BY_COMPUTER : mark
  const visible = hidden ? "hidden" : value ?? "not set"
  const compact = summaryValue(setting, visible, { number, locale })
  const changed = !hidden && setting.default !== null && value !== setting.default
  return (
    <li data-testid="setting" className="min-w-0">
      <details open={open} onToggle={(event) => {
        if (event.currentTarget.open !== open) toggle(event.currentTarget.open)
      }}>
        <summary className="disclosure h-10 min-w-0 cursor-pointer items-center gap-2 px-3 text-sm focus-visible:outline-2 focus-visible:outline-ring">
          {Icon && <Icon className={`size-4 shrink-0 ${inForce === "no" ? "text-warn" : "text-muted-foreground"}`} aria-label={label} role="img" />}
          <span className="min-w-0 flex-1 truncate font-medium">{name}</span>
          {changed && <span className="rounded border px-1 text-xs text-muted-foreground">changed</span>}
          <span className="max-w-[40%] truncate font-mono text-xs">{compact}</span>
        </summary>
        <div className="grid gap-1 border-t px-3 py-2 text-sm wrap-anywhere">
          <p className="font-mono">{visible}</p>
          <p className={inForce === "no" ? "text-warn" : "text-muted-foreground"}>{stateOf(setting, now, duration)}</p>
          <p>{setting.registry ? READ_BY_COMPUTER : "Running value"}: {hidden ? "hidden" : setting.running ?? "not known"}</p>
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
