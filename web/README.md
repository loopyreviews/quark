# Quark dashboard

The web dashboard for Quark: a single-page app (React 19, Vite, TypeScript, plain CSS) that the
server embeds and serves. It speaks the API in [`docs/api.md`](../docs/api.md) and nothing else.

```sh
npm install
npm run dev          # http://localhost:5180, against the built-in mock API
npm run typecheck
npm test
npm run build        # dist/, which the server embeds, with the docs site in dist/docs/
npm run docs:dev     # the docs site alone, http://localhost:5212/docs
```

## Running it

`npm run dev` serves the app with a mock of `/api/v1` (see [The mock](#the-mock)), so the whole
dashboard works without a server or a cluster.

To develop against a real Quark instead, point the dev server at it:

```sh
QUARK_API=http://localhost:8080 npm run dev
```

Requests to `/api` are then proxied to that origin and the mock is not loaded. The proxy keeps the
browser on the dev server's origin, so the server's session and CSRF cookies work as they would in
production.

## Layout

| Path | What |
|---|---|
| `src/ui/` | The kit: tokens, base styles, and every component pages are built from. |
| `src/ui/icons/` | `Icon` and the generated path table. Regenerate with `npm run icons`. |
| `src/shell/` | The signed-in frame: header, navigation, account menu, palette, shortcuts, brand. |
| `src/api/` | The API client, the hand-mirrored wire types and the live event stream. |
| `src/lib/` | Logic without markup: data loading, formatting, quantities, validation, logs, estimates. |
| `src/pages/` | One file per page, plus `parts.tsx` for pieces several pages share. |
| `src/kit/` | The `/kit` page, which shows every component. Development builds only. |
| `mock/` | The development mock API. Never part of a production build. |
| `scripts/` | Icon generation, the screenshot tour and the docs' screenshots. |
| `docs-site/` | The docs site's generator, which turns `docs/` into `dist/docs/`. See [its README](docs-site/README.md). |

The artwork comes from [`brand/`](../brand) at the repository root and is not copied here;
`src/shell/Brand.tsx` inlines it, following `brand/README.md`. `Logo` is the lockup and `Mark` the
star (the small cut below 24 px); both fill with `currentColor`, so they are ink on a light ground
and near-white on night, the same artwork in both themes. The night tile is the app icon only:
the favicon and touch icon. Those, and the link-preview image, are served from `brand/` in
development and copied into `dist/brand/` by the build.

## Conventions

The look comes from the Rex canvas, whose values are the tokens in
[`src/ui/tokens.css`](src/ui/tokens.css); the behaviour comes from Qubit's dashboard. When the two
disagree, Rex wins on values and Qubit wins on behaviour.

- **Tokens, not values.** Colours, radii, easing and type sizes are CSS custom properties in
  `src/ui/tokens.css`, with a dark set built from Rex's night colour. A page never writes a hex
  value or its own easing.
- **Extend the kit, don't style pages.** If a page needs something the kit lacks, add it to
  `src/ui`, show it on `/kit`, then use it. Page files carry almost no CSS of their own.
- **One weight.** Text is Geist and JetBrains Mono at 400. Only the primary pill and badges use 500.
  No all-caps labels apart from the short solid badges.
- **No browser chrome.** No native `select`, checkbox, `confirm`, `alert`, `title` tooltip or
  `details`. Use `Picker`, `Switch`/`CheckRow`, `Modal`, `Tooltip` and the toast.
- **Labels, not prose.** Titles, buttons, tabs and menu items are one or two words. A setting
  gets one short line of why beside it, and only when the choice needs it.
- **Errors say what to do next.** Every message is a full sentence that doesn't blame the reader.
  Field errors sit under their field; anything the server rejects that maps to no field goes in
  the line under the form.

### A page

Every page has the same shape:

```tsx
export function Queue() {
  useTitle("Queue");
  const queue = useResource((signal) => getQueue(pool, { signal }), [pool], { live: { topics: ["queue", "job"] } });
  return (
    <Page>
      <PageHeader title="Queue" />
      {queue.loading ? <RowsSkeleton rows={6} /> : queue.error ? <ErrorState error={queue.error} onRetry={queue.reload} /> : ...}
    </Page>
  );
}
```

- `PageHeader` holds the title and the page's one main action. Nothing goes between it and the
  content.
- `useResource` loads on mount and whenever its dependencies change. It cancels the request in
  flight when they change again or the page unmounts, and drops stale answers. With `live`, it
  refetches quietly when `GET /events` reports a matching change, so pages never poll.
- The loading state is a skeleton shaped like the content, not a spinner.
- Routes live in `src/router.ts`. Every page has a real URL; filters and tabs are in the query
  string, so reload and back work.

### Forms

`useForm` in `src/ui/form.ts` keeps values, runs the same rules the server runs (mirrored in
`src/lib/validation.ts` and `src/lib/quantity.ts`), and maps the server's `violations` back onto
fields by their JSON path. A required field stays quiet until it is left or the form is submitted;
a value that is wrong speaks as soon as it is typed; editing a field clears the server's complaint
about it. Submit stays disabled while anything is wrong.

### The API client

`src/api/client.ts` sends cookies, echoes the `quark_csrf` cookie as `X-Quark-CSRF` on unsafe
methods, sets `Idempotency-Key` on creates, and turns every failure into an `ApiError` with the
envelope's code, message, hint and violations. A network failure is an `ApiError` with code
`network`. A `401` from anything but the sign-in routes ends the session, and the app returns to
sign-in. Every call takes an `AbortSignal`.

The wire types in `src/api/types.ts` are written by hand from `quark-model`. A change to that crate
is a contract change and updates this file in the same commit.

### Keyboard

| Keys | Does |
|---|---|
| `⌘K` / `Ctrl K` | Command palette: pages, actions and job search. |
| `/` | Focus the page's search field, or open the palette. |
| `g` then `o j q s p i d n u` | Go to Overview, Jobs, Queue, Services, Pipelines, Images, Dashboards, Nodes, Usage. |
| `g a` | Account. |
| `c` | New job. |
| In a log: `n` / `N`, `/`, `End` | Next or previous match, search, back to the tail. |

## The mock

`mock/plugin.ts` is a Vite dev-server middleware that speaks the real contract: session and CSRF
cookies, the error envelope with violations, idempotency keys, the `GET /events` stream and
streamed logs. `mock/world.ts` holds the fixtures and a small simulation, so jobs start, run, log
and finish while you watch.

`vite.config.ts` loads the mock only for `vite` (serve), so `vite build` never sees it.

| Sign in as | Role |
|---|---|
| `ada` | Admin |
| `grace`, `linus`, `tomas` | Member |
| `noor` | Viewer |

Every password is `correct-horse-battery`. Other fixtures:

- First-run setup token: `dev-setup-token`.
- Invite link: `/invite/welcome-mira`.
- Device code: `WXYZ-2345`.

Scenarios change the whole world. Set one with `MOCK_SCENARIO=<name> npm run dev`, or switch a
running server with `/__mock/scenario?name=<name>`:

| Scenario | What |
|---|---|
| `default` | A busy cluster: every job state and wait reason, services, tokens, usage. |
| `setup` | A fresh install that needs its first admin. |
| `empty` | Signed in, nothing submitted yet. |
| `down` | The server answers nothing, to check the outage screens. |
| `slow` | Every answer takes a while, to check skeletons and cancellation. |

## Screenshots

```sh
npm run shots -- <output-dir> [name]
```

Starts its own dev server on port 5199, drives a local Chrome through every page and the kit, in
light and dark, at 1440×900 and 390×844, and saves PNGs to `<output-dir>`. The optional `name`
keeps only shots whose file name contains it. The script stops the server and the browser when it
finishes or fails. Set `CHROME` to a Chrome binary if it isn't in the usual place.

## Tests

`npm test` runs Vitest with jsdom. Tests sit next to the code they cover and focus on where logic
lives: the API client's error handling, the log viewer, ANSI parsing, form violation mapping,
relative times, the estimate's debounce and cancellation, and the parsers behind the submit form.

## Licences

Icons are from [Tabler Icons](https://tabler.io/icons) (MIT). Geist and JetBrains Mono are
self-hosted through Fontsource under the SIL Open Font License 1.1.
