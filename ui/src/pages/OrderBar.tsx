import { Undo2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import type { Order, Unread } from "@/data/owner"
import type { Owner } from "@/data/useOwner"
import { savedUnder } from "@/lib/format"
import { useFormats } from "@/lib/locale"
import type { OrderStatus, useOrderEdit } from "./useOrderEdit"

const NO_EDIT: Record<Unread, string> = {
  missing: "Saving is not reachable now, so the order cannot be changed.",
  broken: "The saved order could not be read, so it cannot be changed.",
  refused: "This login may not read the saved order, so it cannot be changed.",
}

function words(status: OrderStatus, order: Order | undefined, viewer: string | null, time: (at: string) => string): string {
  switch (status.kind) {
    case "saving":
      return "Saving…"
    case "unconfirmed":
      return "Not confirmed yet"
    case "refused":
      return `Not saved: ${status.reason}`
    case "notUndone":
      return "The order was changed meanwhile. Nothing was undone."
    case "undoneUnread":
      return "The former order is saved, but the page could not read it back. Reload the page."
    case "conflict": {
      const { login, at } = order ?? {}
      return `A newer order is in force. ${login && at ? savedUnder(login, at, viewer, time) : ""}. Do you want to save your order anyway?`
    }
  }
}

/** The buttons above the project list, and what became of the last save. */
export function OrderBar({ owner, edit, start }: { owner: Owner; edit: ReturnType<typeof useOrderEdit>; start: () => void }) {
  const { time } = useFormats()
  const { state, failure, known, canWrite } = owner
  const { draft, status, busy } = edit
  const order = state?.order
  const read = !draft && order && order.seq > 0 && order.login && order.at ? savedUnder(order.login, order.at, state.login, time) : null
  const saved = order?.unreadable ? "A saved order is there, but this page cannot read it yet." : read
  const reason = failure ? NO_EDIT[failure] : known && !canWrite ? "Only the owner can change the order." : null
  const unsendable = busy || !canWrite
  const why = reason && (
    <p data-testid="order-reason" className="text-sm text-muted-foreground">
      {reason}
    </p>
  )
  return (
    <div className="mb-4 flex flex-col gap-2 empty:hidden">
      {(draft || canWrite) && (
        <div className="flex flex-wrap items-center gap-2">
          {status?.kind === "conflict" ? (
            <>
              <Button className="h-10" disabled={unsendable} onClick={edit.saveAnyway}>
                Save my order anyway
              </Button>
              <Button variant="outline" className="h-10" disabled={busy} onClick={edit.keepNewer}>
                Keep the newer order
              </Button>
            </>
          ) : draft ? (
            <>
              <Button className="h-10 min-w-24" disabled={unsendable} onClick={edit.save}>
                Save
              </Button>
              <Button variant="outline" className="h-10 min-w-24" disabled={busy} onClick={edit.cancel}>
                Cancel
              </Button>
            </>
          ) : (
            <>
              <Button variant="outline" className="h-10" disabled={busy} onClick={start}>
                Change order
              </Button>
              {(state?.canUndo || owner.pendingUndo) && (
                <Button variant="ghost" className="h-10" disabled={busy} onClick={edit.undo}>
                  <Undo2 /> Undo
                </Button>
              )}
            </>
          )}
          {draft && why}
        </div>
      )}
      <p role="status" data-testid="order-status" className="text-sm [overflow-wrap:anywhere] empty:hidden">
        {status ? words(status, order, state?.login ?? null, time) : saved}
      </p>
      {!draft && why}
    </div>
  )
}
