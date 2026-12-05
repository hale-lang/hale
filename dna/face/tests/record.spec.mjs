import { test, expect } from './harness.mjs';

// The Record (GH #2274): the rows written, newest first, the record's and
// its Ledger's read as one (`RecordRows`). A direct amendment writes two,
// its proposal and its application, and the screen marks the rows written
// since it was last drawn. Through the composed head.
test.describe('the record', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN || !process.env.HALE_NATIVE_COMMAND_API, 'the composed head writes amendments, in memory: HALE_FACE_KNOWLEDGE_BIN and HALE_NATIVE_COMMAND_API');
  test.use({ knowledge: true, composed: true, seats: ['board'] });

  test('a direct amendment shows as two new rows, newest first', async ({ page, service }) => {
    await page.goto(service.url('record'));
    const record = page.getByRole('region', { name: 'Record' });
    const rows = record.getByRole('list', { name: 'Rows' }).getByRole('listitem');
    await expect(rows.first()).toBeVisible();
    const reply = await page.evaluate(async path => {
      const head = (await (await fetch('/api/hale/v1/applications', { credentials: 'same-origin' })).json()).source.record_head;
      return (await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
        body: JSON.stringify({ call: 'Amend', payload: { request_id: 'record-1', record_head: head, steps: 'open support under position:board | Answers the people who use it.\n' } }) })).json();
    }, service.apiPath);
    expect(reply.receipt.structure.state, JSON.stringify(reply)).toBe('applied');
    // away and back: the screen reads the record again
    await page.getByRole('link', { name: 'Organization' }).click();
    await page.getByRole('link', { name: 'Record' }).click();
    await expect(record.getByRole('status')).toHaveText('2 new rows since you last looked');
    await expect(rows.nth(0)).toContainText('amendment.applied');
    await expect(rows.nth(1)).toContainText('amendment.proposed');
    const entity = await rows.nth(0).locator('.entity').textContent();
    await expect(rows.nth(1).locator('.entity')).toHaveText(entity);
    await expect(rows.nth(0)).toHaveClass(/\bnew\b/);
    await expect(rows.nth(2)).not.toHaveClass(/\bnew\b/);
  });
});
