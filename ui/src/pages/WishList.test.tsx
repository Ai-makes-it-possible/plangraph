import { wishesByProject } from "@/model/wishes"
import { renderToStaticMarkup } from "react-dom/server"
import { expect, test } from "vitest"
import { readGroups } from "@/data/groups"
import { readPlan } from "@/data/plan"
import { WishList } from "./WishList"

const groups = readGroups({ schema: 1, groups: [] })

test("a plan without the gate renders no wishes section", () => {
  expect(renderToStaticMarkup(<WishList rows={wishesByProject([]).get("kit") ?? []} groups={groups} />)).toBe("")
})

test("open wish titles navigate to the item and finished wishes start folded", () => {
  const { items } = readPlan({ items: [
    { key: "plangraph:OWNER-WISHES", project: "plangraph", state: "open", depends_on: ["kit:fold", "kit:box"] },
    {
      key: "kit:fold", project: "kit", state: "open", title: "Fold paper",
      description: "State 2031-01-05: Waiting for paper.",
    },
    { key: "kit:box", project: "kit", state: "done", title: "Make a box" },
  ] })
  const markup = renderToStaticMarkup(<WishList rows={wishesByProject(items).get("kit")!} groups={groups} />)
  expect(markup).toContain('aria-label="Open wishes"')
  expect(markup).toContain('href="#/project/kit?')
  expect(markup).toContain('item=fold"')
  expect(markup).toContain("Waiting for paper.")
  expect(markup).toContain("no work items yet")
  expect(markup).toContain('aria-label="Details for Fold paper"')
  expect(markup).toContain("Finished wishes (1)")
  expect(markup).not.toContain("Make a box")
})
