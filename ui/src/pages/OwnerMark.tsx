import { Hand, MessageSquare } from "lucide-react"
import { hrefOf } from "@/lib/route"

/** The mark of an item that waits for the owner; it leads to the question. */
export function OwnerMark({ itemKey, compact = false }: { itemKey: string; compact?: boolean }) {
  return (
    <a
      href={hrefOf({ page: "questions", key: itemKey })}
      aria-label={compact ? "waits for the owner" : undefined}
      className="flex min-h-10 w-fit min-w-10 items-center gap-1 rounded-md text-xs font-medium text-destructive underline underline-offset-4 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
    >
      <Hand className="size-3.5" aria-hidden />{!compact && " waits for the owner"}
    </a>
  )
}

/** The way from an item to what the owner answered. */
export function AnswerLink({ itemKey }: { itemKey: string }) {
  return (
    <a
      href={hrefOf({ page: "questions", key: itemKey })}
      className="flex min-h-10 w-fit min-w-10 items-center gap-1 rounded-md text-xs font-medium underline underline-offset-4 outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
    >
      <MessageSquare className="size-3.5" aria-hidden /> your answer
    </a>
  )
}
