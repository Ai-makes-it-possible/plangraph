# Web interface

The plan interface served at `/next/`, beside the old page. TypeScript, React 19, Vite, Tailwind 4
and shadcn/ui components. It is a static page: any static server can serve `dist/`, from any folder.

## Build

From a clean checkout (Node 22.18 or newer):

```sh
npm --prefix ui run from-clean
```

The result is `ui/dist/`. No package install script runs, and the built page asks no other server.

## Data

The page reads files that lie beside its `index.html`:

| File | Content | Without it |
| --- | --- | --- |
| `plan.json` | the published plan | the page says that there is no plan data |
| `groups.json` | groups of phases (short and long names), project names, order, hidden, finished and paused projects, phases shown as one box, items not sorted yet | every phase stands in "Not sorted yet" |
| `agents.json` | agents per host | the older `agents_view` of the plan is shown |
| `pull-requests.json` | open pull requests; the item details use its repository for links | the page says that there is no data |

Each file is read and checked by one module in `src/data/`; no other code touches raw JSON.

Addresses are in the hash, so no server rule is needed: `#/`, `#/now`, `#/pulls`,
`#/project/<name>?open=<groups>&phase=<phase>&item=<id>&view=graph` and `#sel=<item key>`.

## Tests

```sh
npm --prefix ui run typecheck
npm --prefix ui test              # unit tests (Vitest)
npm --prefix ui run build
npm --prefix ui run test:browser  # browser tests (Playwright) against the build
```

`UI_BROWSER` names the Chromium executable for the browser tests; without it Playwright uses its
own download (`npx playwright install chromium`). The tests serve `dist/` below a folder, use
invented data and fail on any console error or request to another server.
