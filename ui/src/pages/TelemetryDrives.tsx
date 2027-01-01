import { useId } from "react"
import type { AgentsFile, Disk } from "@/data/agents"
import type { DriveForecast, readTelemetry } from "@/data/telemetry"
import { useFormats } from "@/lib/locale"
import { reasonWords } from "@/model/now"
import { driveAmount, driveForecastText, driveLayout, unknownBacking } from "@/model/telemetryResources"

/** Show a measured drive and its reserve in the same scale, with explicit text for each value. */
function DriveRow({ disk, forecast }: { disk: Disk; forecast?: DriveForecast }) {
  const { storageNumber } = useFormats()
  const bar = driveLayout(disk)
  const estimate = driveForecastText(disk, forecast)
  const backing = forecast?.status === "reached" ? unknownBacking(disk) : null
  const figures = [
    ["Used", driveAmount(disk.usedGb, storageNumber)],
    ["Free", driveAmount(disk.freeGb, storageNumber)],
    ["Size", driveAmount(disk.totalGb, storageNumber)],
    ["Limit", driveAmount(disk.limitGb, storageNumber, "no limit set")],
  ]
  return <li className="grid min-w-0 gap-1 py-2">
    <h4 className="text-sm font-medium wrap-anywhere">{disk.name}</h4>
    {bar && <div aria-hidden="true" className="relative h-3 overflow-hidden rounded border bg-muted">
      <span className="absolute inset-y-0 left-0 bg-primary" style={{ width: `${bar.used}%` }} />
      <span className="absolute inset-y-0 right-0 bg-muted-foreground/35" style={{ width: `${bar.free}%` }} />
      {bar.mark !== null && <span className="absolute inset-y-0 border-l-2 border-dashed border-foreground"
        style={{ left: `clamp(0px, ${bar.mark}%, calc(100% - 2px))` }} />}
    </div>}
    <dl className="grid grid-cols-2 gap-x-2 gap-y-1 text-xs tabular-nums wrap-anywhere">
      {figures.map(([label, value]) => <div key={label}>
        <dt className="text-muted-foreground">{label}</dt>
        <dd>{value}</dd>
      </div>)}
    </dl>
    {disk.backingDrive && disk.usableFreeGb !== null &&
      <p className="text-xs wrap-anywhere">{driveAmount(disk.usableFreeGb, storageNumber)} usable with Windows drive {disk.backingDrive}</p>}
    {backing && <p className="text-xs text-muted-foreground">{backing}</p>}
    {disk.reason && <p className="text-xs text-muted-foreground">{reasonWords(disk.reason)}</p>}
    {estimate && <p className={forecast?.status === "reached" ? "text-xs font-semibold text-warn" : "text-xs text-muted-foreground"}>
      {estimate}
    </p>}
  </li>
}

/** Keep the whole published fleet visible independently of the chart range and filters. */
export function TelemetryDrives({ agents, forecasts }: {
  agents?: AgentsFile
  forecasts?: ReturnType<typeof readTelemetry>["driveForecasts"]
}) {
  const heading = useId()
  const matching = forecasts?.inventoryAt === agents?.generatedAt ? forecasts : null
  return <section aria-labelledby={heading} className="grid min-w-0 gap-2 rounded-xl border bg-card p-3">
    <h2 id={heading} className="font-semibold">Drives</h2>
    {!agents?.hosts.length && <p className="text-sm text-muted-foreground">Drive inventory not measured</p>}
    <div className="grid min-w-0 gap-3 sm:grid-cols-2 min-[1150px]:grid-cols-4">
      {agents?.hosts.map((host, index) => {
        const estimates = host.readable ? matching?.hosts.find((entry) => entry.host === host.host)?.disks : undefined
        return <section key={index} className="min-w-0 border-t pt-2">
          <h3 className="text-sm font-semibold wrap-anywhere">{host.host}</h3>
          {!host.readable && <p className="text-xs text-warn wrap-anywhere">{reasonWords(host.reason)}</p>}
          {host.disks === null && host.readable && <p className="text-xs text-muted-foreground">
            {reasonWords(host.failedSources.find(({ source }) => source === "disks")?.reason ?? null)}
          </p>}
          {host.disks && <ul className="divide-y">
            {host.disks.map((disk, slot) => <DriveRow key={disk.index ?? slot} disk={disk}
              forecast={estimates?.find(({ index }) => index === disk.index)} />)}
          </ul>}
        </section>
      })}
    </div>
  </section>
}
