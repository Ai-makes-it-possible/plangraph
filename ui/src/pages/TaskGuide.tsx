import { useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { copyText } from "@/lib/clipboard"
import type { Guide, Piece } from "@/model/guide"

export const NO_GUIDE = "No guide yet; the session that asked has to write it."

/** How long a task takes and how one sees that the whole of it worked, where its text says so. */
export function GuideSummary({ guide }: { guide: Guide }) {
  if (!guide.takes && !guide.worked.length) return null
  return (
    <div data-testid="guide-summary" className="flex flex-col gap-1 rounded-lg border bg-muted/50 px-3 py-2 text-sm [overflow-wrap:anywhere]">
      {guide.takes && <p>Takes {guide.takes}.</p>}
      {guide.worked.map((sentence, i) => (
        <p key={i}>{sentence}</p>
      ))}
    </div>
  )
}

/** The text of a task: its numbered steps, and a button at every command. Text, never markup. */
export function GuideText({ guide }: { guide: Guide }) {
  return guide.blocks.map((block, i) =>
    "steps" in block ? (
      <ol key={i} start={block.start} className="flex list-decimal flex-col gap-3 pl-6 text-sm">
        {block.steps.map((step, n) => (
          <li key={n}>
            <Pieces pieces={step} />
          </li>
        ))}
      </ol>
    ) : (
      <Pieces key={i} pieces={block.pieces} />
    ),
  )
}

function Pieces({ pieces }: { pieces: Piece[] }) {
  return (
    <div className="flex min-w-0 flex-col gap-2">
      {pieces.map((piece, i) =>
        "command" in piece ? (
          <Command key={`${i} ${piece.command}`} command={piece.command} />
        ) : "output" in piece ? (
          <pre key={i} data-testid="output" className="px-2.5 font-mono text-xs whitespace-pre-wrap text-muted-foreground [overflow-wrap:anywhere]">
            {piece.output}
          </pre>
        ) : (
          <p key={i} className="text-sm whitespace-pre-wrap [overflow-wrap:anywhere]">
            {piece.text}
          </p>
        ),
      )}
    </div>
  )
}

/** One command and the button that copies exactly it. */
function Command({ command }: { command: string }) {
  const [copied, setCopied] = useState<boolean | null>(null)
  const code = useRef<HTMLElement>(null)
  const copy = async () => {
    const done = await copyText(command)
    setCopied(done)
    // Selected, so that it can be copied by hand.
    if (!done && code.current) getSelection()?.selectAllChildren(code.current)
  }
  return (
    <div data-testid="command" className="flex flex-col gap-1">
      <div className="flex items-start gap-2">
        <code ref={code} className="min-w-0 flex-1 rounded-lg border bg-muted px-2.5 py-2.5 font-mono text-xs whitespace-pre-wrap select-all [overflow-wrap:anywhere]">
          {command}
        </code>
        <Button variant="outline" className="h-10 w-20 shrink-0" onClick={copy}>
          {copied ? "Copied" : "Copy"}
        </Button>
      </div>
      <p role="status" className={copied === false ? "text-xs text-warn" : "sr-only"}>
        {copied === false ? "Select the text and copy it." : copied ? "Copied" : ""}
      </p>
    </div>
  )
}
