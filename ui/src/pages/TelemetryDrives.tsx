import { useId } from "react"
import type { AgentsFile, Disk } from "@/data/agents"
import { DAY, type DriveForecast, type readTelemetry } from "@/data/telemetry"
import { useFormats } from "@/lib/locale"
import { reasonWords } from "@/model/now"
import { driveAmount, driveForecastText, driveFree, driveLayout, driveReached, driveReserve, unknownBacking } from "@/model/telemetryResources"

const columns = "min-[1150px]:grid-cols-[minmax(0,1fr)_minmax(16rem,1.25fr)_6rem_11rem_repeat(2,6rem)_minmax(0,1.4fr)]"
const labels = ["Used", "Free", "Size", "Keep free"] as const

/** Show the reserve and the prediction alongside labeled drive readings. */
function DriveRow({ disk, forecast, now }: { disk: Disk; forecast?: DriveForecast; now: number }) {
  const { storageNumber } = useFormats()
  const bar = driveLayout(disk)
  const estimate = disk.notUsed ? null : driveForecastText(disk, forecast)
  const reached = disk.notUsed ? null : driveReached(disk, forecast)
  const at = forecast?.at
  const soon = at != null && at >= now && at <= now + 30 * DAY
  const backing = reached ? unknownBacking(disk) : null
  const reason = disk.notUsed ? `not used: ${disk.notUsed}` : disk.reason && reasonWords(disk.reason)
  const amounts = [disk.usedGb, driveFree(disk), disk.totalGb, driveReserve(disk)]
  const free = disk.notUsed ? <span>not used</span> : disk.backingUnknown && disk.freeGb !== null
    ? <small className="block text-[11px] leading-3 text-muted-foreground">
      <span>{driveAmount(disk.freeGb, storageNumber)}</span> free inside Linux, Windows drive not known
    </small>
    : <><span>{driveAmount(amounts[1], storageNumber)}</span>
      {disk.backingDrive && <small className="block text-[11px] leading-3 text-muted-foreground min-[1150px]:ml-1 min-[1150px]:inline">
        on Windows drive {disk.backingDrive}
      </small>}
    </>
  return <li className={`grid min-w-0 grid-cols-2 items-center gap-x-2 gap-y-1 py-2 text-xs leading-[14px] [reading-flow:grid-rows]
    min-[1150px]:gap-y-0 min-[1150px]:py-px ${columns}`}>
    <div className="min-w-0 self-start min-[1150px]:[grid-area:1/1/3/2] min-[1150px]:self-center">
      <h4 title={disk.name} className="font-medium wrap-anywhere min-[1150px]:truncate">{disk.name}</h4>
      {reason && <p title={reason} className="text-muted-foreground wrap-anywhere min-[1150px]:truncate">{reason}</p>}
    </div>
    <div aria-hidden="true" className="col-span-2 row-start-2 min-[1150px]:[grid-area:1/2/3/3] min-[1150px]:self-center">
      {bar && <div className="relative h-2.5 overflow-hidden rounded border bg-muted">
        <span className="absolute inset-y-0 left-0 bg-primary" style={{ width: `${bar.used}%` }} />
        <span className="absolute inset-y-0 right-0 bg-muted-foreground/35" style={{ width: `${bar.free}%` }} />
        {bar.mark !== null && <span className="absolute inset-y-0 border-l-2 border-dashed border-foreground"
          style={{ left: `clamp(0px, ${bar.mark}%, calc(100% - 2px))` }} />}
      </div>}
    </div>
    <dl className="col-span-2 row-start-3 grid min-w-0 grid-cols-4 gap-x-2 tabular-nums wrap-anywhere
      min-[1150px]:[grid-area:1/3/3/7] min-[1150px]:grid-cols-subgrid">
      {labels.map((label, index) => <div key={label}>
        <dt className="text-muted-foreground min-[1150px]:sr-only">{label}</dt>
        <dd>{label === "Free" ? free : driveAmount(amounts[index], storageNumber, label === "Keep free" ? "not set" : undefined)}
          {label === "Keep free" && disk.limitGb !== null && (disk.backingUnknown || (disk.backingDrive && disk.usableFreeGb === null)) &&
            <> <small className="text-[11px] text-muted-foreground">inside Linux</small></>}
        </dd>
      </div>)}
    </dl>
    <p className={`col-start-2 row-start-1 self-start text-right wrap-anywhere min-[1150px]:[grid-area:1/7/3/8]
      min-[1150px]:self-center min-[1150px]:text-left ${reached || soon ? "font-semibold text-warn" : "text-muted-foreground"}`}>
      {estimate && <span>{estimate}</span>}
      {backing && <span className="block text-muted-foreground">{backing}</span>}
    </p>
    {disk.backingDrive && disk.freeGb !== null && <p className="col-span-2 row-start-4 text-[11px] text-muted-foreground wrap-anywhere min-[1150px]:[grid-area:2/2/3/3]">
      {driveAmount(disk.freeGb, storageNumber)} free inside Linux
      {disk.limitGb !== null && `, keeps ${driveAmount(disk.limitGb, storageNumber)} there`}
    </p>}
  </li>
}

/** Keep the fleet's drives visible independently of the chart range and filters. */
export function TelemetryDrives({ agents, forecasts, now }: {
  agents?: AgentsFile
  forecasts?: ReturnType<typeof readTelemetry>["driveForecasts"]
  now: number
}) {
  const heading = useId()
  const matching = forecasts?.inventoryAt === agents?.generatedAt ? forecasts : null
  return <section aria-labelledby={heading} className="grid min-w-0 gap-2 rounded-xl border bg-card p-3">
    <h2 id={heading} className="font-semibold">Drives</h2>
    {!agents?.hosts.length && <p className="text-sm text-muted-foreground">Drive inventory not measured</p>}
    {!!agents?.hosts.length && <div aria-hidden="true" className={`hidden gap-x-2 text-xs text-muted-foreground min-[1150px]:grid ${columns}`}>
      {["Drive", "Space", ...labels, "Full on"].map((label) => <span key={label}>{label}</span>)}
    </div>}
    <div className="grid min-w-0 gap-3 sm:max-[1150px]:grid-cols-2 min-[1150px]:gap-2">
      {agents?.hosts.map((host, index) => {
        const estimates = host.readable ? matching?.hosts.find((entry) => entry.host === host.host)?.disks : undefined
        return <section key={index} className="min-w-0 border-t pt-2 min-[1150px]:pt-1">
          <h3 className="text-sm font-semibold wrap-anywhere">{host.host}</h3>
          {!host.readable && <p className="text-xs text-warn wrap-anywhere">{reasonWords(host.reason)}</p>}
          {host.disks === null && host.readable && <p className="text-xs text-muted-foreground">
            {reasonWords(host.failedSources.find(({ source }) => source === "disks")?.reason ?? null)}
          </p>}
          {host.disks && <ul className="divide-y">
            {host.disks.filter((disk) => disk.reason !== "missing" || disk.profiled).map((disk, slot) =>
              <DriveRow key={disk.index ?? slot} disk={disk} now={now} forecast={estimates?.find(({ index }) => index === disk.index)} />)}
          </ul>}
        </section>
      })}
    </div>
  </section>
}
