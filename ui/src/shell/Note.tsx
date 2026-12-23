import type { ReactNode } from "react"

/** A plain sentence in place of content that cannot be shown. */
export function Note({ children }: { children: ReactNode }) {
  return <p className="p-4 text-sm text-muted-foreground sm:p-6">{children}</p>
}
