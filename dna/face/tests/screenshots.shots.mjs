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
];
const NOT_YET = { hats: 'the face has no Hats view yet (#2274 F4)', record: 'the face has no Record view yet (#2274 F5)' };

async function everyone(page) {
  const all = page.getByRole('button', { name: 'Everyone\'s' });
  if (await all.count()) await all.click();
}

test.use({ knowledge: true, toyOrg: true });

test('every view of the toy org', async ({ page, service }) => {
  const dir = process.env.HALE_FACE_SHOTS_DIR;
  if (!dir) throw new Error('screenshots.mjs names the directory (HALE_FACE_SHOTS_DIR)');
  mkdirSync(dir, { recursive: true });
  await page.goto(service.shell);
  await openToyTasks(page, service);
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
