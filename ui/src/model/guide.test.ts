import { describe, expect, test } from "vitest"
import { readGuide, type Block, type Piece } from "./guide"

const lines = (...all: string[]) => all.join("\n")
const said = (piece: Piece) => ("command" in piece ? `> ${piece.command}` : "output" in piece ? `< ${piece.output}` : piece.text)
/** Each block as its pieces; a list as its first number and the pieces of each step. */
const shown = (blocks: Block[]) => blocks.map((block) => ("steps" in block ? [block.start, ...block.steps.map((step) => step.map(said))] : block.pieces.map(said)))
const commands = (text: string) => readGuide(text).blocks.flatMap((block) => ("steps" in block ? block.steps.flat() : block.pieces)).flatMap((p) => ("command" in p ? p.command : []))

const TWO_PARTS = lines(
  "Two settings slow the boats. It takes about 5 minutes and costs nothing.",
  "",
  "A. At the harbour office.",
  "1. Open the terminal and paste this as one line:",
  "",
  'tide --set "high water" && echo OK',
  "",
  "2. Wait up to 3 minutes. It worked when the last word is OK. You can run it twice.",
  "",
  "B. At the shed: the pump is stuck.",
  "1. Right-click the start button and paste:",
  "",
  "Restart-Service Pump -Force",
  "",
  "2. You see that it worked when the next line has no red text.",
  "",
  "We recommend both.",
)

describe("T1: a task read as a guide", () => {
  test("keeps each command with its step and counts on through commands and blank lines", () => {
    const guide = readGuide(TWO_PARTS)
    expect(shown(guide.blocks)).toEqual([
      ["Two settings slow the boats. It takes about 5 minutes and costs nothing.\n\nA. At the harbour office."],
      [
        1,
        ["Open the terminal and paste this as one line:", '> tide --set "high water" && echo OK'],
        ["Wait up to 3 minutes. It worked when the last word is OK. You can run it twice."],
      ],
      ["B. At the shed: the pump is stuck."],
      [1, ["Right-click the start button and paste:", "> Restart-Service Pump -Force"], ["You see that it worked when the next line has no red text."]],
      ["We recommend both."],
    ])
    expect(guide.steps).toBe(4)
  })

  test("says how long it takes, and leaves a sentence about one step at its step", () => {
    const guide = readGuide(TWO_PARTS)
    expect(guide.takes).toBe("about 5 minutes")
    expect(guide.worked).toEqual([])
    expect(JSON.stringify(shown(guide.blocks))).toContain("It worked when the last word is OK.")
  })

  test.each([
    ["before the steps", "Do both. It worked when the lamp\nis green.\n\n1. Open.\n2. Close.", [["Do both."], [1, ["Open."], ["Close."]]]],
    ["after the steps", "1. Open.\n2. Close.\n\nIt worked when the lamp is green.", [[1, ["Open."], ["Close."]]]],
  ])("takes a sentence about the whole task, %s, out of the text, so that it is said once", (_, text, left) => {
    const guide = readGuide(text)
    expect(guide.worked).toEqual(["It worked when the lamp is green."])
    expect(shown(guide.blocks)).toEqual(left)
  })

  test.each([
    ["It takes about 3 minutes. Then rest.\n\n1. Open.", [["Then rest."], [1, ["Open."]]]],
    ["It takes about 3 minutes and costs nothing.\n\n1. Open.", [["It takes about 3 minutes and costs nothing."], [1, ["Open."]]]],
  ])("does not say a sentence that is nothing but the time a second time: %s", (text, left) => {
    const guide = readGuide(text)
    expect(guide.takes).toBe("about 3 minutes")
    expect(shown(guide.blocks)).toEqual(left)
  })

  test("leaves a sentence between two lists where it stands, because it is about one part", () => {
    const guide = readGuide("1. Open.\n\nIt worked when the lamp is green.\n\nB. The shed.\n1. Close.")
    expect(guide.worked).toEqual([])
    expect(shown(guide.blocks)).toEqual([[1, ["Open."]], ["It worked when the lamp is green.\n\nB. The shed."], [1, ["Close."]]])
  })

  test.each([
    ["Fix the gate. Both are short, together about 10 minutes.", "about 10 minutes"],
    ["This takes 2 to 3 hours.", "2 to 3 hours"],
    ["Step 2 stops everything for about 15 minutes.", null],
    ["1. It takes about 9 minutes to boot.\n2. Then log in.", null],
  ])("takes the time of the whole task only: %s", (text, takes) => {
    expect(readGuide(text).takes).toBe(takes)
  })

  test("has no steps without numbered lines, and nothing to say", () => {
    const guide = readGuide("Fit the new key. The old one is in the drawer.")
    expect([guide.steps, guide.takes, guide.worked]).toEqual([0, null, []])
  })

  test("keeps an indented line with its step and reads a list in brackets' form", () => {
    expect(shown(readGuide("1) Open the gate\n   with the blue key.\n2) Close it.").blocks)).toEqual([[1, ["Open the gate\nwith the blue key."], ["Close it."]]])
  })

  test.each([
    ["a fenced block as one command, exactly as it stands", "Then:\n```sh\n# first\n  gate open\n\ngate \\\n  close\n```\nDone.", ["# first\n  gate open\n\ngate \\\n  close"]],
    ["only the lines with a dollar of a fenced block that has some", "```\n$ gate status\nopen\n  $ gate \\\n    close\nclosed\n```", ["gate status", "gate \\\n    close"]],
    ["a dollar line with its continued lines", "$ gate \\\n  close\nThen wait.", ["gate \\\n  close"]],
    ["a line that begins with a dollar", "$ gate status", ["gate status"]],
    ["a dollar line that ends with an escaped backslash, and no further one", "$ dir C:\\boats\\\\\nThen wait.", ["dir C:\\boats\\\\"]],
    ["only the first line after \"paste\"", "Paste this:\ngate open\ngate close\n\nThen wait.", ["gate open"]],
    ["the first line after \"run\", whatever it ends with", "Then run this:\n\ncd ..\nYou are one folder up.", ["cd .."]],
    ["the first line after \"paste\" and the lines with a dollar behind it", "Paste this:\ngate open\n$ gate close\ngate shut", ["gate open", "gate close"]],
    ["spans between backticks", "Run `git pull`, then `plangraph owner order` and `Get-Service Pump`; or `./mend.sh now` or `gate --open`.", ["git pull", "plangraph owner order", "Get-Service Pump", "./mend.sh now", "gate --open"]],
  ])("finds %s", (_, text, found) => {
    expect(commands(text)).toEqual(found)
  })

  test.each([
    "See `docs/gate.md:38` and `H:` and `GATE-PLAN`.",
    "The folder `F:\\Boats\\Old Ones` is kept.",
    "The field is `not yet` set.",
    "Here is the reason:\nthe gate is old.",
    "Run the numbers past the office: they know.",
  ])("takes no command from: %s", (text) => {
    expect(commands(text)).toEqual([])
  })

  test("shows what a fenced block says beside its commands, to be read and not copied", () => {
    const guide = readGuide("1. Look:\n```\n$ gate status\nIt worked when `gate open` is named.\n```\n2. Close it.")
    expect(shown(guide.blocks)).toEqual([[1, ["Look:", "> gate status", "< It worked when `gate open` is named."], ["Close it."]]])
    expect(guide.worked).toEqual([])
  })

  test.each([
    ["before the first of two lists", "It takes about 3 minutes.\n\n1. Open.\n\nB. The shed.\n1. Close.", "about 3 minutes", [["It takes about 3 minutes."]]],
  ])("says the time once also with several lists, %s", (_, text, takes, gone) => {
    const guide = readGuide(text)
    expect(guide.takes).toBe(takes)
    expect(JSON.stringify(shown(guide.blocks))).not.toContain(gone[0]![0])
  })

  test.each([
    ["between two lists", "1. Open.\n\nIt takes about 3 minutes.\n\n1. Close."],
    ["after the only list", "1. Open.\n2. Close.\n\nIt takes about 3 minutes."],
    ["in a step", "1. It takes about 3 minutes."],
  ])("leaves a time %s where it stands, and the box does not say it", (_, text) => {
    const guide = readGuide(text)
    expect(guide.takes).toBeNull()
    expect(JSON.stringify(shown(guide.blocks))).toContain("It takes about 3 minutes.")
  })

  test("says a time once that a line break cuts", () => {
    const guide = readGuide("It takes about\n3 minutes.\n\n1. Open.")
    expect(guide.takes).toBe("about 3 minutes")
    expect(shown(guide.blocks)).toEqual([[1, ["Open."]]])
  })

  test("keeps a span that is no command as it was written", () => {
    expect(shown(readGuide("See `docs/gate.md` first.").blocks)).toEqual([["See `docs/gate.md` first."]])
  })
})
