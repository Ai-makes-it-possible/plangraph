/** Draw each consecutive run of measured values as its own path. */
export function trendPaths(values: readonly (number | null)[]): string[] {
  const measured = values.filter((n): n is number => n !== null)
  if (!measured.length) return []
  const low = Math.min(...measured)
  const high = Math.max(...measured)
  const paths: string[] = []
  let path = ""
  values.forEach((value, index) => {
    if (value === null) {
      if (path) paths.push(path)
      path = ""
      return
    }
    const x = 3 + (index / Math.max(1, values.length - 1)) * 294
    const y = high === low ? 24 : 44 - ((value - low) / (high - low)) * 40
    const point = `${x.toFixed(2)} ${y.toFixed(2)}`
    path = path ? `${path} L${point}` : `M${point} h0`
  })
  if (path) paths.push(path)
  return paths
}

/** Read the shape independently of colour, with gaps at missing observations. */
export function Trend({ values, label }: { values: readonly (number | null)[]; label: string }) {
  const paths = trendPaths(values)
  return (
    <svg role="img" aria-label={label} viewBox="0 0 300 48" preserveAspectRatio="none" className="h-12 w-full rounded border text-foreground">
      <desc>Time runs from left to right. Missing readings leave breaks.</desc>
      {paths.map((path, i) => (
        <path key={i} d={path} fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
      ))}
    </svg>
  )
}
