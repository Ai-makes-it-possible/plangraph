import { describe, expect, test } from "vitest"
import { textParts } from "./steps"

test("a list may begin at 0", () => {
  expect(textParts("0. Stop the pump.\n1. Open the valve.\n2. Close it.")).toEqual([{ steps: ["Stop the pump.", "Open the valve.", "Close it."], start: 0 }])
})

describe("the numbered steps of a text", () => {
  test.each([
    ["no steps", "Two words.\nMore words.", [{ text: "Two words.\nMore words." }]],
    ["steps between texts", "Do this.\n\n1. Take the key.\n2. Turn it.\n\nThen rest.", [{ text: "Do this." }, { steps: ["Take the key.", "Turn it."], start: 1 }, { text: "Then rest." }]],
    ["blank lines and indented lines", "1. Take the key\n   from the office.\n\n2. Turn it.", [{ steps: ["Take the key from the office.", "Turn it."], start: 1 }]],
    ["one numbered line is no list", "1. The only one.", [{ text: "1. The only one." }]],
    ["from any first number", "7. Seven.\n8. Eight.", [{ steps: ["Seven.", "Eight."], start: 7 }]],
    ["a gap ends the list", "1. a\n2. b\n4. d", [{ steps: ["a", "b"], start: 1 }, { text: "4. d" }]],
    ["a gap begins the next list", "1. a\n2. b\n4. d\n5. e", [{ steps: ["a", "b"], start: 1 }, { steps: ["d", "e"], start: 4 }]],
    [
      "one numbering through headings",
      "Tests, deleted again afterwards\n1. a\n2. b\n3. c\n\nSettings\n4. d\n5. e",
      [{ text: "Tests, deleted again afterwards" }, { steps: ["a", "b", "c"], start: 1 }, { text: "Settings" }, { steps: ["d", "e"], start: 4 }],
    ],
    ["a year is no step", "In\n2030. The pier.", [{ text: "In\n2030. The pier." }]],
    ["nothing", "", []],
  ])("%s", (_name, text, parts) => {
    expect(textParts(text)).toEqual(parts)
  })
})
