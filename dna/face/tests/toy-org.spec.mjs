import { test, expect } from './harness.mjs';
import { TOY_POSITIONS, TOY_TASKS, openToyTasks } from './toy-org.mjs';

// The toy org the screenshots are shot against (`toy-org.mjs`) stays one
// the face draws: every position under what it sits under with its holders,
// the Designer vacant, and its dozen tasks in the board's lanes. Its tasks
// are the Ledger's, which the head reaches through memory, so this needs
// the Knowledge fixture program (HALE_FACE_KNOWLEDGE_BIN).
test.describe('the toy org', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN, 'the Ledger is memory\'s: HALE_FACE_KNOWLEDGE_BIN was not supplied');
  test.use({ knowledge: true, toyOrg: true });

  test('draws its chart and its tasks fill the board', async ({ page, service }) => {
    await page.goto(service.url('org'));
    const chart = page.getByRole('region', { name: 'Org chart' });
    const position = name => chart.getByRole('link', { name: new RegExp('^' + name) });
    for (const [name, , , holders] of TOY_POSITIONS) {
      await expect(position(name)).toBeVisible();
      for (const h of holders) await expect(position(name)).toHaveAccessibleName(new RegExp('held by.*' + h.replace(/^agent:/, '')));
    }
    await expect(position('designer')).toContainText('vacant');
    // the chart is the record's: who holds what, and what sits under what
    const org = await page.evaluate(async path => {
      const res = await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' }, body: JSON.stringify({ call: 'Org', payload: { limit: 50 } }) });
      return JSON.parse((await res.json()).positions);
    }, service.apiPath);
    for (const [name, under, charter, holders] of TOY_POSITIONS) {
      const p = org.find(x => x.id === 'position:' + name);
      expect(p, name).toBeTruthy();
      expect(p.under, name).toBe(under ? 'position:' + under : '');
      expect([...p.holders].sort(), name).toEqual([...holders].sort());
      // its charter is in force, so it can be filled
      expect(p.charter, name).toBe(charter);
    }

    await openToyTasks(page, service);
    // the face read the record before the tasks were opened: read it again
    await page.goto(service.url('board'));
    await page.reload();
    await page.getByRole('button', { name: 'Everyone\'s' }).click();
    const lane = name => page.getByRole('listitem', { name });
    const count = end => TOY_TASKS.filter(t => t[2] === end).length;
    await expect(lane('To do').locator('.card')).toHaveCount(count('open'));
    await expect(lane('In progress').locator('.card')).toHaveCount(count('taken'));
    for (const [outcome, , end] of TOY_TASKS) {
      if (end === 'done') await expect(lane('Done')).toContainText(outcome);
    }
  });
});
