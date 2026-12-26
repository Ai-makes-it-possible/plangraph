import { useEffect, useState } from "react"
import { Trend } from "@/components/Trend"
import { loadFile, type Loaded } from "@/data/load"
import { observedRange, readResourceHistory, type HostHistory } from "@/data/resourceHistory"

/** Refresh the optional history each time Now opens. */
export function useResourceHistory() {
  const [file, setFile] = useState<Loaded<ReturnType<typeof readResourceHistory>>>()
  useEffect(() => {
    void loadFile("./resource-history.json", readResourceHistory).then(setFile)
  }, [])
  return file
}

/** Give the time line and its observed range in the units of the card. */
function Track({ label, unit, values }: { label: string; unit: string; values: (number | null)[] }) {
  const range = observedRange(values)
  const formatted = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 })
  return (
    <div className="grid gap-0.5 text-xs">
      <span className="font-medium">{label} · {unit}</span>
      {range ? (
        <>
          <Trend values={values} label={label} />
          <span className="text-muted-foreground">
            Lowest {formatted.format(range[0])} · Median {formatted.format(range[1])} · Highest {formatted.format(range[2])}
          </span>
        </>
      ) : <span className="text-muted-foreground">No readings</span>}
    </div>
  )
}

/** Match disk indices to the same inventory used to identify the computer. */
export function ResourceHistory({ history, disks }: { history: HostHistory; disks: readonly { name: string }[] }) {
  return (
    <div className="grid gap-2 border-t pt-2">
      <p className="text-xs font-semibold">Last 24 hours</p>
      <Track label="Processor load" unit="cores" values={history.cpu} />
      <Track label="Memory used" unit="GiB" values={history.memory} />
      {history.disks.map(({ index, values }) => disks[index] && (
        <Track key={index} label={disks[index].name} unit="GiB used" values={values} />
      ))}
    </div>
  )
}
