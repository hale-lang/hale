import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { test, expect } from './harness.mjs';
import { amendToyOrg, openToyTasks } from './toy-org.mjs';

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
  ['board', 'board', ''],
  ['board-mine', 'board', '', async page => { await page.getByRole('combobox', { name: 'Whose tasks' }).selectOption('mine'); }],
  ['board-task', 'board', '', async page => {
    const card = page.getByRole('listitem', { name: 'Doing' }).locator('.card.task').first();
    await card.getByRole('button', { name: /^Steps/ }).click();
    await page.getByRole('listitem', { name: 'Doing' }).locator('.card.task').first().locator('a.title').click();
  }],
  ['knowledge', 'knowledge', ''],
  ['record', 'record', '', async page => { await expect(page.getByRole('list', { name: 'Rows' })).toBeVisible(); }],
  // an agent's hat, and yours pulling a step on the Board
  ['hats', 'hats', 'position:engineer-backend', async page => { await expect(page.getByRole('status', { name: 'Resolves to' })).toBeVisible(); }],
  ['hats-pulling', 'hats', 'position:board', async page => {
    const pulling = page.getByRole('combobox', { name: 'Pulling' });
    await pulling.selectOption(await pulling.locator('option').nth(1).getAttribute('value'));
    await expect(page.getByRole('status', { name: 'Resolves to' })).toBeVisible();
  }],
  // an amendment being drafted on the selected position, the head's check beside it
  ['chart-draft', 'org', 'position:lead', async page => {
    const insp = page.getByRole('complementary', { name: 'Inspector' });
    await insp.getByRole('button', { name: 'Model role', exact: true }).click();
    await insp.getByRole('combobox', { name: 'model role' }).fill('think.standard');
    await insp.getByRole('button', { name: 'Add to amendment' }).click();
    await insp.getByRole('button', { name: '+ Position under', exact: true }).click();
    await insp.getByRole('textbox', { name: 'name' }).fill('support');
    await insp.getByRole('textbox', { name: 'charter' }).fill('Answers customers within a day.');
    await insp.getByRole('button', { name: 'Add to amendment' }).click();
    await expect(page.getByRole('region', { name: 'Amendment draft' }).getByRole('status')).toBeVisible();
  }],
];
const NOT_YET = {};

// The composed head, when given, writes amendments: the shots then show
// the toy org's definitions and tasks that run them, and an amendment
// waiting for a verdict (`amendToyOrg`).
const composed = !!process.env.HALE_NATIVE_COMMAND_API;
test.use({ knowledge: true, toyOrg: true, composed });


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
