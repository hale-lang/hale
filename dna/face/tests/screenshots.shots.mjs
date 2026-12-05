import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test, expect } from './harness.mjs';
import { openToyTasks } from './toy-org.mjs';

// Every view of the face over the toy org, at a desktop's width and a
// phone's, as PNGs in HALE_FACE_SHOTS_DIR for a person to review. Run by
// `screenshots.mjs`, never by `npm test`. A view the face does not serve
// yet is listed with the reason and shot when it lands.
const WIDTHS = { desktop: { width: 1440, height: 980 }, phone: { width: 390, height: 844 } };
const VIEWS = [
  // [file name, hash view, hash id, what to do once it is drawn]
  ['chart', 'org', ''],
  ['chart-selected', 'org', 'position:reviewer'],
  ['chart-vacant', 'org', 'position:designer'],
  ['board', 'board', '', everyone],
  ['board-task', 'board', '', async page => { await everyone(page); await page.getByRole('listitem', { name: 'In progress' }).locator('.card').first().click(); }],
  ['knowledge', 'knowledge', ''],
  // an amendment being drafted on the selected position, the head's check beside it
  ['chart-draft', 'org', 'position:lead', async page => {
    const insp = page.getByRole('complementary', { name: 'Inspector' });
    await insp.getByRole('button', { name: 'Model role', exact: true }).click();
    await insp.getByRole('combobox', { name: 'model role' }).fill('think.deep');
    await insp.getByRole('button', { name: 'Add to amendment' }).click();
    await insp.getByRole('button', { name: '+ Position under', exact: true }).click();
    await insp.getByRole('textbox', { name: 'name' }).fill('support');
    await insp.getByRole('textbox', { name: 'charter' }).fill('Answers customers within a day.');
    await insp.getByRole('button', { name: 'Add to amendment' }).click();
    await expect(page.getByRole('region', { name: 'Amendment draft' }).getByRole('status')).toBeVisible();
  }],
];
const NOT_YET = { hats: 'the face has no Hats view yet (#2274 F4)', record: 'the face has no Record view yet (#2274 F5)' };

async function everyone(page) {
  const all = page.getByRole('button', { name: 'Everyone\'s' });
  if (await all.count()) await all.click();
}

// The composed head, when given, writes amendments: the shots then show
// one waiting for a verdict (Sam joins the Board, then Kim's fill of the
// Designer waits for Sam).
const composed = !!process.env.HALE_NATIVE_COMMAND_API;
test.use({ knowledge: true, toyOrg: true, composed });

async function amendToyOrg(page, service) {
  const replies = await page.evaluate(async path => {
    const head = (await (await fetch('/api/hale/v1/applications', { credentials: 'same-origin' })).json()).source.record_head;
    const send = async (steps, at) => (await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
      body: JSON.stringify({ call: 'Amend', payload: { request_id: 'shots-' + crypto.randomUUID(), record_head: at, steps } }) })).json();
    const first = await send('fill position:board sam\n', head);
    const next = (await (await fetch('/api/hale/v1/applications', { credentials: 'same-origin' })).json()).source.record_head;
    return [first, await send('fill position:designer kim\n', next)];
  }, service.apiPath);
  const states = replies.map(r => r && r.receipt && (r.receipt.structure || r.receipt).state);
  if (states[0] !== 'applied' || states[1] !== 'review') throw new Error('the shots\' amendments: ' + JSON.stringify(replies));
}

test('every view of the toy org', async ({ page, service }) => {
  const dir = process.env.HALE_FACE_SHOTS_DIR;
  if (!dir) throw new Error('screenshots.mjs names the directory (HALE_FACE_SHOTS_DIR)');
  mkdirSync(dir, { recursive: true });
  await page.goto(service.shell);
  await openToyTasks(page, service);
  if (composed) await amendToyOrg(page, service);
  const shot = [];
  for (const [name, size] of Object.entries(WIDTHS)) {
    await page.setViewportSize(size);
    for (const [file, view, id, then] of VIEWS) {
      // a new hash is no new page: reload, so each view reads the record
      await page.goto(service.url(view, id ? { id } : {}));
      await page.reload();
      await expect(page.locator('main')).not.toContainText('reading the record');
      if (then) await then(page);
      // the chart frame's and the graph's own drawing settle
      await page.waitForTimeout(400);
      const out = path.join(dir, `${file}-${name}.png`);
      await page.screenshot({ path: out, fullPage: true });
      shot.push(out);
    }
  }
  writeFileSync(path.join(dir, 'index.txt'), shot.join('\n') + '\n'
    + Object.entries(NOT_YET).map(([v, why]) => `not shot: ${v}: ${why}`).join('\n') + '\n');
});
