// The toy org: a small software shop the face's reviews and screenshots are
// shot against, the organization #2274's prototype models. It is set up the
// way a record gets it today: its chart as the rows `ops::GraphNode` and
// `ops::GraphEdge` write (positions, what each sits under, who holds it),
// landed before the head starts, and its tasks through the head's own
// commands (`TaskOpen`, `TaskTake`, `TaskDone`) as the signed-in person.
//
// You hold the Board, so the head's own process is mapped to `you`. Ada and
// Rex are agents: today's graph seats a holder memory knows, of any name, so
// an agent is seated as an `agent:<name>` holder that has written a row of
// its own first. Designer is stated and held by nobody.
//
// Each position's charter is in force (a hold sits on a mandated position,
// GH #2274): the toy org's founding amendment, by you as the Board's only
// person, states them, as the rows an applied amendment writes
// (`amendment.proposed`, then `amendment.applied` with its `mandates`).
//
// Later items extend this as the API grows: definitions and forge links.
import { appendRecordRow, recordState } from './record-memory.mjs';
import { mapPeer } from './record-seats.mjs';

export const YOU = 'you';

// [name, what it sits under ('' for the top), its charter, its holders]
export const TOY_POSITIONS = [
  ['board', '', 'Final say on the org: its shape, its people, its spending.', [YOU]],
  ['lead', 'board', 'Plans the work, triages bugs, merges, writes postmortems.', ['sam']],
  ['reviewer', 'board', 'Reviews changes and verifies fixes before they merge.', ['lee', 'kim']],
  ['engineer-backend', 'lead', 'Builds and fixes the API.', ['agent:ada']],
  ['engineer-frontend', 'lead', 'Builds and fixes the web app.', ['lee']],
  ['ops', 'lead', 'Deploys, on-call, infrastructure, incidents.', ['agent:rex']],
  ['designer', 'lead', 'Owns how the product looks and reads.', []],
];

// [what needs doing, the position it is for, where it ends up]: `open` is
// handed to the position, `taken` is taken by you (only the Board's, which
// you hold), `done` is taken and reported done.
export const TOY_TASKS = [
  ['Fix the login redirect loop', 'engineer-backend', 'open'],
  ['Clean up stale feature flags', 'engineer-backend', 'open'],
  ['Keyboard shortcuts for the editor', 'engineer-frontend', 'open'],
  ['Accessibility pass on the forms', 'engineer-frontend', 'open'],
  ['Write the Q1 plan', 'lead', 'open'],
  ['Update the on-call rota', 'ops', 'open'],
  ['Rotate the deploy keys', 'ops', 'open'],
  ['Empty states for the dashboard', 'designer', 'open'],
  ['Hire a designer', 'board', 'taken'],
  ['Approve the cloud budget for Q1', 'board', 'taken'],
  ['Renew the domain names', 'board', 'done'],
  ['Customer call: onboarding review', 'board', 'done'],
];

const has = (root, needle) => recordState(root).text.includes(needle);

// The chart's rows, each once, before the head starts.
export function seatToyOrg(root, env) {
  mapPeer(root, env, YOU);
  // memory seats only a holder the record knows: each writes a row first
  const holders = [...new Set(TOY_POSITIONS.flatMap(p => p[3]))];
  for (const holder of holders) {
    if (!has(root, `"author": ${JSON.stringify(holder)}`)) {
      appendRecordRow(root, 'browser.fixture', holder.includes(':') ? holder : 'person:' + holder, `${holder} works in the toy org`, holder);
    }
  }
  for (const [name, , text] of TOY_POSITIONS) {
    const node = 'position:' + name;
    if (has(root, `"kind": "graph.node", "entity": ${JSON.stringify(node)}`)) continue;
    appendRecordRow(root, 'graph.node', node, JSON.stringify({ kind: 'position', name, text }));
  }
  for (const [name, under, , seated] of TOY_POSITIONS) {
    const node = 'position:' + name;
    if (under) {
      const parent = 'position:' + under;
      appendRecordRow(root, 'graph.edge', `unfold:${parent}|${node}`,
        JSON.stringify({ kind: 'unfold', members: [{ role: 'parent', node: parent }, { role: 'child', node }] }));
    }
    for (const holder of seated) {
      appendRecordRow(root, 'graph.edge', `holds:${node}|${holder}`,
        JSON.stringify({ kind: 'holds', members: [{ role: 'position', node }, { role: 'holder', node: holder }] }));
    }
  }
  stateCharters(root);
}

// The founding amendment's id, as `Commands::amendments` lists it.
export const TOY_CHARTERS = 'toy-charters';

function stateCharters(root) {
  if (has(root, `"kind": "amendment.applied", "entity": ${JSON.stringify(TOY_CHARTERS)}`)) return;
  const steps = TOY_POSITIONS.map(([name, , text]) => `amend position:${name} | ${text}\n`).join('');
  appendRecordRow(root, 'amendment.proposed', TOY_CHARTERS, JSON.stringify({
    by: YOU, steps, approval: 'self', deciders: YOU,
    why: `${YOU} is the Board's only person, so theirs is the only approval there is`,
  }), YOU);
  appendRecordRow(root, 'amendment.applied', TOY_CHARTERS, JSON.stringify({
    verdict: 'self', by: YOU, rows: [],
    mandates: TOY_POSITIONS.map(([name, , text]) => ({ position: 'position:' + name, text })),
  }), YOU);
}

// The tasks, through the head's commands relay from the signed-in page, as
// the face sends them. The page must be on the shell (its session cookie).
export async function openToyTasks(page, service) {
  const replies = await page.evaluate(async ({ path, tasks }) => {
    const send = async (call, payload) => {
      const res = await fetch(path + '/commands', {
        method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
        body: JSON.stringify({ call, payload }),
      });
      return res.json();
    };
    const out = [];
    for (const [outcome, position, end] of tasks) {
      const opened = await send('TaskOpen', { request_id: 'toy-' + crypto.randomUUID(), outcome, position: 'position:' + position });
      out.push({ call: 'TaskOpen', outcome, reply: opened });
      if (!opened || opened.ok === false || end === 'open') continue;
      out.push({ call: 'TaskTake', outcome, reply: await send('TaskTake', { task_id: opened.task_id }) });
      if (end === 'done') out.push({ call: 'TaskDone', outcome, reply: await send('TaskDone', { task_id: opened.task_id, text: 'done' }) });
    }
    return out;
  }, { path: service.apiPath, tasks: TOY_TASKS });
  const refused = replies.filter(r => !r.reply || r.reply.ok === false);
  if (refused.length) throw new Error('the toy org\'s tasks were refused:\n' + refused.map(r => `${r.call} ${r.outcome}: ${JSON.stringify(r.reply)}`).join('\n'));
}
