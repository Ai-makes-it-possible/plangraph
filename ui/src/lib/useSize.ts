import { useLayoutEffect, useState } from "react"

/** The size of an element in steps of 40 px, so that small changes do not rearrange. */
export function useSize(element: HTMLElement | null) {
  const [size, setSize] = useState<{ width: number; height: number }>()
  useLayoutEffect(() => {
    if (!element) return
    const read = () => {
      const width = Math.round(element.clientWidth / 40) * 40
      const height = Math.round(element.clientHeight / 40) * 40
      if (width && height) setSize((old) => (old?.width === width && old.height === height ? old : { width, height }))
    }
    read()
    const observer = new ResizeObserver(read)
    observer.observe(element)
    return () => observer.disconnect()
  }, [element])
  return size
}
