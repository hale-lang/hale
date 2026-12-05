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
    const layer = TOY_LAYERS[name] || {};
    appendRecordRow(root, 'graph.node', node, JSON.stringify({ kind: 'position', name, text, ...layer }));
  }
  // the org's default layer of every hat, and what the habitat maps each role to
  if (!has(root, `"kind": "graph.node", "entity": "definition:org"`)) {
    appendRecordRow(root, 'graph.node', 'definition:org', JSON.stringify({ kind: 'definition', name: 'org', ...TOY_ORG_DEFAULT }));
  }
  for (const [role, model, tools] of TOY_MODELS) {
    if (has(root, `"kind": "model.category", "entity": ${JSON.stringify(role)}`)) continue;
    appendRecordRow(root, 'model.category', role, JSON.stringify({ model, endpoint: 'http://gateway.invalid/v1', tool_calls: tools, by: YOU }), YOU);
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

// The hats' layers (GH #2274): the org's default, each position's own
// prompt and model role, and the model the habitat maps each role to
// (`model.category`), so a hat resolves to a model.
export const TOY_ORG_DEFAULT = {
  prompt: 'We are a small software shop. Be direct, and say what you changed and why.',
  model: 'think.standard',
};
export const TOY_LAYERS = {
  lead: { prompt: 'Plan in small steps, and name the biggest risk first.', model: 'think.deep' },
  reviewer: { prompt: 'Block only on real defects, and say which.' },
  'engineer-backend': { prompt: 'Write the failing test before the fix.', model: 'tools.standard' },
  'engineer-frontend': { prompt: 'Check every change on a phone as well.', model: 'tools.standard' },
  ops: { prompt: 'Change one thing at a time, and say how to undo it.' },
};
// `[role, model, returns tool calls]`
export const TOY_MODELS = [
  ['think.standard', 'claude-sonnet-5-5', false],
  ['think.deep', 'claude-opus-5-5', false],
  ['tools.standard', 'claude-sonnet-5-5', true],
];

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

// The toy org's own definitions, as the prototype's: `[name, title, steps]`,
// the steps as an amendment's `define` writes them.
export const TOY_DEFINITIONS = [
  ['change-request', 'Change request', 'Implement @assignee work: Open a PR.; Review @reviewer verdict: Only real blockers.; Merge @lead work: Merge it.'],
  ['bug', 'Bug', 'Triage @lead work: Reproduce it and say how bad.; Fix @assignee work: Fix it, with a test.; Verify @reviewer verdict: Check the fix.'],
];
// Tasks that run them: `[title, definition, position, repo]`.
export const TOY_RUNS = [
  ['Rate-limit the public API', 'change-request', 'engineer-backend', 'api'],
  ['Dark mode for settings', 'change-request', 'engineer-frontend', 'web'],
  ['Login fails on Safari', 'bug', 'engineer-frontend', 'web'],
  ['Disk fills on the build runner', 'bug', 'ops', 'infra'],
];

// What the Board's own change made in the forge: `[kind, ref, url]`.
export const TOY_FORGE = [
  ['pr', 'web#12', 'https://forge.example/toy/web/pulls/12'],
  ['doc', 'pricing.md', 'https://forge.example/toy/web/src/branch/main/docs/pricing.md'],
];

// Through the composed head, which writes amendments: you, the Board's only
// person, state the definitions and put Sam on the Board in one amendment
// (applied directly); the tasks above are opened; then Kim's fill of the
// Designer waits for Sam's verdict.
export async function amendToyOrg(page, service) {
  const replies = await page.evaluate(async ([path, defs, runs, forge]) => {
    const headNow = async () => (await (await fetch('/api/hale/v1/applications', { credentials: 'same-origin' })).json()).source.record_head;
    const call = async (name, payload) => (await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
      body: JSON.stringify({ call: name, payload }) })).json();
    const amend = async steps => call('Amend', { request_id: 'toy-' + crypto.randomUUID(), record_head: await headNow(), steps });
    const out = [await amend(defs.map(([n, t, s]) => `define ${n} | ${t} | ${s}\n`).join('') + 'fill position:board sam\n')];
    for (const [title, definition, position, repo] of runs) {
      out.push(await call('TaskOpen', { request_id: 'toy-' + crypto.randomUUID(), outcome: title, position: 'position:' + position, definition, repo }));
    }
    // a change you implement on the Board: taken, and what it made in the forge linked
    const own = await call('TaskOpen', { request_id: 'toy-' + crypto.randomUUID(), outcome: 'Publish the pricing page', position: 'position:board', definition: 'change-request', repo: 'web' });
    out.push(own);
    if (own && own.task_id) {
      out.push(await call('TaskTake', { task_id: own.task_id }));
      for (const [kind, ref, url] of forge) out.push(await call('TaskLink', { task_id: own.task_id, kind, ref, url, step: -1 }));
    }
    out.push(await amend('fill position:designer kim\n'));
    return out;
  }, [service.apiPath, TOY_DEFINITIONS, TOY_RUNS, TOY_FORGE]);
  const state = r => r && r.receipt && (r.receipt.structure || r.receipt).state;
  const opened = replies.slice(1, -1);
  if (state(replies[0]) !== 'applied' || state(replies[replies.length - 1]) !== 'review' || opened.some(r => !r || r.ok === false)) {
    throw new Error('the toy org\'s amendments: ' + JSON.stringify(replies));
  }
}
