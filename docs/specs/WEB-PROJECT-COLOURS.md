# WEB-PROJECT-COLOURS

- plan_source: keeper item `plangraph:WEB-PROJECT-COLOURS`
- decision: the owner, 2026-12-23: "Every projects gets its own color and the questions will be colored the same way for faster navigation"

## Rules

- E1 one function gives a project its colour: `ui/src/model/colours.ts::projectColours`. The projects of the plan file, hidden ones included, stand in this order: those without a creation time, by name; then the others by their oldest item (`created_at`), then by name. Projects are dated after 1970. Each takes the next colour of a fixed list. A new project always has a time, so it comes last and no colour moves. A further project without a time would move the colours behind it: without a stored list in the code this cannot be avoided. After the last colour the list starts again.
- E2 the list has 12 colours, each with a value for light and for dark (`ui/src/index.css`, `data-project-colour`). As a mark every value has a contrast of at least 3:1 against every background of the page, and text in the colour of the page on it at least 4.5:1. No two colours of one theme are closer than 0.09 in OKLab.
- E3 the colour groups nothing else: `groups.json` sorts topics inside a project and keeps its own colours on the map.
- E4 a project colour never stands without the name of the project beside it. A project is a square mark or an edge; a state of an item stays a round dot with its word, so the two cannot be taken for each other although both have a blue, a green and a purple.
- E5 the mark stands: in the rows and the head of the page Questions and its History, in the list of projects, in the path of a project's map, in a run of the page Now, at the items of a pull request, in the details panel and in the search.
- E6 the page Questions has a row of project filters in these colours, each with the name and the number of the entries of the list.

## Tests

- T1 `ui/src/model/colours.test.ts`: the order, a tie, a project added later, more projects than colours.
- T2 `ui/src/model/colours.test.ts`: 12 colours in both themes, the three contrasts and the distance, read from `ui/src/index.css`.
- T3 `ui/tests/colours.spec.ts`: one project has one colour on every page, with its name beside it, at three widths.
