# The face: browser tests

Playwright runs Chromium against the real API (`dna/api`, built) over a record
a native Hale writer seeds (`tests/record/main.hl`, which imports the HTTP
suite's fixtures and writes real practice receipts and record rows into memory).
No organization body, model or external identity provider runs; the API signs
the browser in with its launch token.

```sh
export HALE_BIN="/absolute/path/to/hale"
export HALE_API_BIN="/absolute/path/to/hale-api"
export HALE_DNA_MEMORY_DSN_OWNER="postgres://…"   # the fixture migrates a record there and drops it after
cd dna/face
npm ci
npx playwright install chromium --only-shell
npm test                        # every spec
npm test -- board.spec.mjs      # one
```

`tests/run.mjs` builds the record writer and the memory fixture into temporary
storage, then runs `playwright.config.mjs` (one serial worker, no retries,
1440×980). Each test owns its record, its API child on a free port and its
scratch directory, and removes them when it ends.

## The fixture

`harness.mjs` extends Playwright's `test` with `service`: the API's origin,
`url(view, params)` (the signed-in shell at `#/<view>?app=…`), the seeded
practice (`name`, `text`, `practice`, `review`, `question`) and a pending one
(`pending_practice`, `pending_review`, `pending_question`), `refs()` (the
record's head and the project's Git refs, to prove a read wrote nothing) and
`mutate(action)` (the writer's actions: `advance`, `redact`, …). Options, set
with `test.use`:

- `seats`: positions the head's own person holds, as `graph.node` and `holds`
  rows the record takes before the API starts (`record-seats.mjs`); the chart
  draws them, and the person's forwarded commands pass their gates.
- `vacant`: positions the chart states that nobody holds (`graph.node` rows
  alone), somewhere to hand work.
- `composed`: the composed head (`dna/api/practice_review`,
  `HALE_NATIVE_COMMAND_API`) in place of the plain API, with an authority
  policy granting the signed-in person the Board, so chart changes reach
  the record's command service.
- `toyOrg`: the toy org (`toy-org.mjs`), the small software shop #2274's
  prototype models: Board (you), Lead, Reviewer (two people), two
  Engineers, Ops, and a vacant Designer, its charters and what sits under
  what, landed as graph rows before the head starts, with the head's own
  person mapped to `you`, and its charters in force through a founding
  amendment's rows (a hold sits on a mandated position). With `composed`,
  the head's grant names `you`. The agents (Ada, Rex) are `agent:<name>` holders.
  `openToyTasks(page, service)` opens its dozen tasks through the head's
  task commands from the signed-in page, some taken and done by you.
  `amendToyOrg(page, service)`, through the composed head, states its
  definitions (Change request, Bug) and puts Sam on the Board in one
  amendment, opens tasks that run them, and leaves Kim's fill of the
  Designer waiting for Sam's verdict.
- `recordCount`: how many practices the writer seeds.
- `saturated`: each seeded node's text is 4–8 KB, as a grafted
  organization's knowledge is; with `recordCount` up to 400.
- `knowledge`, `organization`, `definitions`, `workflows`, `commandAdapter`:
  the provider lanes (`HALE_FACE_KNOWLEDGE_BIN`, …), each skipped when its
  binary is not supplied.

The `page` fixture fails a test on any unhandled JavaScript error.
`command-wire.mjs` has `isWrite(request)` for proving a screen sent no
mutation.

## The specs

- `organization.spec.mjs`: the chart draws the record's seated positions with
  their holders, the inspector shows a position and its mandate state, an
  unknown id selects nothing, and reading writes nothing.
- `board.spec.mjs`: a pending Review awaits a verdict and a settled one is
  done, a card opens its Review with its question, the To do lane says why
  it is empty on a head that cannot read the Ledger; with the composed head,
  a task running a definition an amendment states moves step by step, its
  bar and steps following, and its verdict is barred to the one who did its
  work, who is told why, the task saying it is stuck.
- `tasks.spec.mjs`: a one-off opened for a position, taken ("Taken by
  You"), handed back, taken again and done, one command each, on the board
  without a reload, its steps saying who did each as which position; one at
  a vacant position is stuck and says why; the whose, by-position and
  search filters; a task for a position the chart does not state is
  refused. It needs memory through the Knowledge fixture program
  (`HALE_FACE_KNOWLEDGE_BIN`), and is skipped without it.
- `amendments.spec.mjs`: a selected position's changes add steps to a
  draft the head checks with `BatchPreview` (a read: nothing is written),
  a step comes out, the draft is discarded; with the composed head
  (`HALE_NATIVE_COMMAND_API`), a new position with its holder applies at
  once as one `Amend`, a charter restated (`charter`) applies and the
  inspector shows it, and on the toy org, once the Board has a second
  person, the next amendment waits for that person's verdict, listed with
  its deciders and outlined on the chart, and on the board a task awaiting
  a verdict that is not its asker's to give. Before each is sent, the draft
  shows the head's verdict (`AmendmentPreview`): applies directly, goes to
  review with who decides, or, for the same steps proposed again, refused.
  An amendment an agent asked for on your behalf (stated in the record
  before the head starts, through the harness's `rows`) is yours to decide:
  Approve sends one `AmendmentDecide` and the chart changes; from its
  Board card, Approve sends one `TaskVerdict` and the task is done.
- `hats.spec.mjs`: on the toy org with the composed head, the Hats screen
  shows a hat's prompt and model-role layers and what they resolve to
  (`HatContext`); the position's model role goes to the draft and applies
  as one amendment; your own hat saves directly (`HatSave`). Back on a
  saved hat, with the head answering slowly, its form opens with the
  saved layer and changing only the model role keeps the prompt.
- `toy-org.spec.mjs`: the toy org stays one the face draws: every position
  with its holders and its parent (in the chart and in the `Org` read), the
  Designer vacant, its tasks in the board's lanes.
- `forge.spec.mjs`: with the composed head, a PR linked to a task
  (`TaskLink`, answered with the `hale-task:` line, an unknown kind
  refused) is a chip on its card that opens the forge, and its inspector
  names the forge user it was made as and who wore the hat.
- `record.spec.mjs`: with the composed head, a direct amendment shows on
  the Record as two new rows, applied above proposed, for one entity.
- `knowledge.spec.mjs`: the record's nodes by kind, a node's literal text with
  injected markup rendered as text, search narrows the list, and reading
  writes nothing.
- `knowledge-load.spec.mjs`: knowledge holds no other screen (the chart draws
  while its list is held back, and Knowledge says it is loading), the list
  carries summaries and an opened entry reads its whole text, and on a
  saturated org (300 entries of 4–8 KB) knowledge is the first read after the
  capabilities and its list is drawn within 2 s of asking.

## Screenshots

`tests/screenshots.mjs` shoots every view of the face over the toy org, at
1440 px and at a phone's 390 px, for a person to review. It takes the
environment `npm test` does and runs the same fixture through `run.mjs`
with its own Playwright config (`screenshots.config.mjs`, the cases in
`screenshots.shots.mjs`, which `npm test` never runs):

```sh
npm run screenshots -- /tmp/face-shots   # a directory outside the repository
```

It prints `SCREENSHOTS <dir>` and the PNGs' paths, and lists them in
`<dir>/index.txt` with the views the face does not serve yet. Without a
directory it makes one under the system's temporary directory, and it
refuses one inside the repository.
