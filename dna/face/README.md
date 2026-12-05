# The face

The face is the DNA organism's people surface: three static files
(`web/index.html`, `web/app.js`, `web/styles.css`) and one vendored library
(`web/cytoscape.min.js`, see Vendored below) served by the standard face
(`dna/face/standard`) in front of the head (`dna/api/project_service`, which
serves surfaces only). It has no build step, no runtime package dependencies,
no database connection and no domain engine: it reads the head's surface and
sends the record's commands, as the signed-in person, and shows a refusal as
the row answered it. Inspecting a running Hale binary is `hale iris`'s job, not
the face's.

The [design direction](DESIGN.md) describes the intended instrument and its
visual acceptance requirements; the [API contract](CONTRACT.md) is the
browser/service boundary it proposed.

The face is drawn on the **hale UI kit**: voice's `ui/packages/tokens`
(seven themes, every token defined by each: carbon, paper, high contrast
and its light pair, blueprint, VFD, ledger) copied unchanged into the top of
`web/styles.css` with the voice revision it came from, and the rest of the
stylesheet a plain-CSS mirror of voice's components (the shell's rail,
canvas, inspector and evidence strip; cut-corner panels; tables; forms;
status words) under the same class names, so the two apps are one
instrument. The rail's theme picker keeps the choice under
`hale.face.theme` in the kit's shape (follow the system between a light
and a dark theme, or one by name); it is applied at the top of `app.js`
before the first paint, since the face's CSP allows no inline script. To
take a new revision of the tokens, rebuild them in voice (`node
build.mjs` in that package) and paste the result over the block; the
browser test `tokens.spec.mjs` refuses a colour literal anywhere else.
Fonts (IBM Plex) wait on a binary asset path in the head; the stacks fall
back to Inter and the system until then.

## Five screens

- **Organization** is the org chart as the graph states it, read from
  `Commands::org`, drawn top-down: the purpose at the top, then one box per
  position, per part of the code positions sit under, and per child
  organization, each under what it sits under and joined to it by connector
  lines. A position's box shows its holders as avatars (a person round, an
  agent a dashed square, an organization a square), its model role (the
  org's default until the chart names one) and "n open", the open Tasks
  handed to it or at it; a vacant position is dashed, and so is one the
  record proposes and the Board has not decided. The tree is as wide as it
  needs to be and scrolls sideways inside its own frame, so on a phone the
  page does not; the selected box is brought into view. Each box is a link,
  so the chart reads as nested lists without the drawing. A grafted organism is
  a child organization, linked to its own face through the head's
  `/organisms/<name>/face`, which hands a visitor signed in here into that
  face with its own launch token: the face you open is the
  horizon, and its chart is its own record's. The chart takes the screen's
  width, and selecting a position opens beneath it its
  charter, its holders, its model role, its prompt, its open steps, its
  mandate and what it signs. Every change to the chart is an **amendment**
  (`Amend`): one or more steps, applied or refused as a whole. Selecting a
  position offers its changes (a position under it, fill, vacate, move,
  close, its charter (`charter`, the mandate in force), its description
  (`amend`, the sentence the chart shows), its prompt and its model role),
  and each adds a step to the amendment being drafted beside it, which can
  drop a step or be discarded. On every change the draft is checked as a whole with two
  reads: `BatchPreview`, the chart lines it adds and takes out, and
  `AmendmentPreview`, as the head judges it for the person asking on the
  chart before the change, whether it applies directly (green), goes to
  review (amber, with who decides) or is refused (red), and why, before
  anything is sent. Once sent, the head's answer takes the draft's place in
  the same colours: applied, waiting for whose verdict, or refused. Applying it lands at once; one that goes to review is listed under
  "Waiting for a verdict" (`Amendments`) with who may decide it, the
  positions it touches outlined on the chart, and a person who may decide
  it approves or rejects it there (`AmendmentDecide`). After a change or a
  verdict the face reads the chart, the Reviews and the amendments again
  every 2 s for a minute, so a change decided elsewhere shows without a
  reload.
- **Board** is the head's board (`Commands::board`): every task runs a
  definition, even a one-off, and its column is where its current step
  stands, as the record stores it: `To do` (the step open), `Doing`
  (taken), `Awaiting verdict` (a verdict step; an amendment waiting for a
  verdict is a task here, and so is a Review the Knowledge policy asks
  for) and `Done` (ended, and settled Reviews; the last five, with a
  button for the rest). Above the lanes, the count in each and how many
  are stuck, and filters: whose (everyone's, waiting on my hats, or one
  position's), by definition, and a search over titles, ids and repos.
  A card shows its definition, the step it stands at and where, a bar of
  its steps, who has taken it ("Taken by You", or the holder's name) or
  whom it waits on, and why it is stuck when no one can act (its position
  vacant, or everyone holding the verdict's position did its work); its
  steps open on a click, each with who did it as which position. What its
  steps made in the forge (`links`: a PR, an issue, a tag or a doc) shows
  as chips that open the forge; the task's inspector lists them with the
  step, the position's forge user they were made as and who wore the hat.
  A selected position shows its own forge user (`forge_user`). The
  buttons follow one rule for the person signed in, hold the step's
  position: **Take**, **Hand back** and **Done** (`TaskTake`,
  `TaskHandBack`, `TaskDone`) on a work step, **Approve**, **Request
  changes** and **Reject** (`TaskVerdict`) on a verdict, never for whoever
  did the task's work, nor an amendment's asker, and the card says why.
  **Open task** opens a task with its definition, the position it is for
  and an optional repo (`TaskOpen`). Selecting a card opens it beneath the
  lanes, where its holder posts updates (`TaskNote`) and hands it to
  another position (`TaskHand`); a Review opens there with its verdict
  (`ReviewVerdict`), and a fresh organization's starting chart, all
  pending Reviews, can be approved in one action after the count is shown
  and confirmed. The definitions the tasks run are listed beneath, each as
  its steps in order.
- **Hats** is a position worn by whoever holds it. Pick a position, an
  open step it would pull (`Commands::board`) and who wears it; the screen
  shows the layers the step's context is rendered from, as the head reads
  them (`HatContext`): the org's default, the position's, the wearer's own
  hat, the task and the step's brief, each prompt and model role, then the
  prompt they add up to, the role the last one names and the model the
  habitat maps it to. The position's prompt and model role are the chart's:
  changing them adds amendment steps to the draft shown beside them. The
  wearer's own layer is theirs: the person signed in saves their own hat
  for a position they hold directly (`HatSave`). "Who wears what" lists
  every position with its wearers, its model role and its open steps.
- **Record** is the rows written, newest first, the record's and its
  Ledger's read as one (`RecordRows`): each row's place, kind, entity,
  author, store and the start of its body, older rows on a button. Rows
  written since the screen was last drawn are marked, so a direct
  amendment visibly writes two: its proposal and its application.
- **Knowledge** is every node the record holds, by kind, with search: a node's
  text, author, state, its bindings and edges when memory serves them, and the
  proposals as the record alone holds them when it does not. Proposing,
  revising and retiring a node (`KnowledgeNode*`) go to the record's Knowledge
  policy. The list carries each node's summary (`fields=summary`), not its
  text, which is read when the node is opened; a head without the summary
  list is read whole. Knowledge is the page's first read and holds no other
  screen: the page draws as soon as the application and its reads are known,
  the chart, the board, Hats and the Record say "reading the record…" until
  their own reads land, and Knowledge says "loading knowledge…" until its list
  does.

Every call is `POST /api/hale/v1/applications/<id>/commands` with
`{"call": <name>, "payload": {…}}`, the reads (`Index`, `Org`, `Tasks`) and the
commands alike, relayed by the head to the surface's HTTP exposure under the
visitor's session; the describe slice (`{"describe": true}`) says which calls
the signed-in person may make, and the face offers only those. The footer
names the record head and revision every screen was read at.

## Run locally

With an installed toolchain:

```sh
hale dna head /absolute/path/to/dna-project
```

From this checkout, building the head's seeds from the working tree:

```sh
./dna/face/start.sh /absolute/path/to/dna-project
```

Either prints the face's loopback URL and the sign-in link. `--port` selects
another port; `--help` lists the rest. The launcher serves the assets beside
it; `HALE_FACE_WEBROOT=<dir>` serves another directory instead, and on a
habitat the directory `<habitat>/face-web/` does the same when it holds an
`index.html` (a dev override, said on the face's log). The launcher starts the stub OpenID
provider and signs you in through it; the head's memory DSN
(`HALE_DNA_MEMORY_DSN_HEAD`, as `hale dna memory migrate` prints it) lets
Knowledge read memory's projection; without it the face reads the record's
proposals alone.

The habitat is served the same way: `hale habitat up` starts the face over the
habitat's own head, lands a signed-in visitor on the operator face at `/app/`
and serves this face at `/organization`. A grafted organism's face, which
`hale habitat apply` starts beside its body and head, has no operator face:
it lands on its own organization at `/`, and the habitat's chart links to it
under the organism. Both sign in through the habitat's identity; a face on a
project network reaches it through the host (`HALE_DNA_LOOPBACK_HOST`).

## Vendored

`web/cytoscape.min.js` is [Cytoscape.js](https://js.cytoscape.org) 3.30.4,
MIT, copied from its npm distribution unchanged; the head serves it beside
the three assets when the webroot has it. The Knowledge screen draws its
graph with it, and without it the screen is its list; the org chart is
plain HTML and CSS and needs no library. Update it by replacing the file and this line.

## Development and verification

Edit the three files under `web/`, restart the head to load the changed
assets, then reload the browser. The head serves the three assets, the
vendored library, and nothing else from the directory; URLs never become
filesystem paths.

Browser tests live in `tests/`: Playwright against the real API over a record
the native fixture writes, one spec per screen. From the repository root, with
a compiler and the API built:

```sh
export HALE_BIN="/absolute/path/to/hale"
export HALE_API_BIN="/absolute/path/to/hale-api"   # hale build dna/api -o …
export HALE_DNA_MEMORY_DSN_OWNER="postgres://…"      # a Postgres the fixture may migrate a record into
cd dna/face
npm ci
npx playwright install chromium --only-shell
npm test
```

See [tests/README.md](tests/README.md) for the fixture and its options.
