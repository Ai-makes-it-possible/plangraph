import type { ReactNode } from "react"

/** Give the page one visible title and keep its controls beside it when space permits. */
export function PageTitle({ children, controls }: { children: ReactNode; controls?: ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-between">
      <h1 className="min-w-0 text-xl font-semibold wrap-anywhere">{children}</h1>
      {" "}
      {controls}
    </div>
  )
}
