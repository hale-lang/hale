import { test, expect } from './harness.mjs';

// Knowledge is the largest read and no other screen waits for it (GH #2297):
// the chart, the board and Hats draw from their own reads while it is still
// arriving, and the Knowledge screen says it is loading, then fills in.
test.describe('knowledge loads beside the other screens', () => {
  test.use({ knowledge: true, toyOrg: true, composed: true });

  test('the chart draws before knowledge lands; Knowledge says it is loading, then fills in', async ({ page, service }) => {
    // hold every knowledge list read until the test lets it go
    let release;
    const held = new Promise(resolve => { release = resolve; });
    await page.route('**/dna/knowledge/nodes?**', async route => {
      if (new URL(route.request().url()).searchParams.has('id')) return route.continue();
      await held;
      await route.continue();
    });
    await page.goto(service.url('org'));
    await expect(page.getByRole('main').getByText('engineer-backend', { exact: true }).first()).toBeVisible();
    await page.goto(service.url('knowledge'));
    await page.reload();
    await expect(page.getByRole('main').getByRole('status').filter({ hasText: 'loading knowledge…' })).toBeVisible();
    release();
    await expect(page.locator('#kn-list').getByRole('link', { name: service.name })).toBeVisible();
    await expect(page.getByRole('main')).not.toContainText('loading knowledge…');
  });

  test('the list carries summaries; an entry opened reads its whole text', async ({ page, service }) => {
    const lists = [], texts = [];
    page.on('request', r => {
      const u = new URL(r.url());
      if (!u.pathname.endsWith('/dna/knowledge/nodes')) return;
      (u.searchParams.has('id') ? texts : lists).push(u.searchParams);
    });
    await page.goto(service.url('knowledge'));
    await page.locator('#kn-list').getByRole('link', { name: service.name }).first().click();
    const node = page.getByRole('region', { name: 'Node' });
    await expect(node.getByRole('heading', { name: service.name, exact: true })).toBeVisible();
    await expect(node).not.toContainText('reading the whole text…');
    expect(await node.locator('p.text').textContent()).toBe(service.text);
    expect(lists.map(q => q.get('fields'))).toEqual(['summary']);
    expect(texts.length).toBe(1);
  });
});

// The saturated case: ~300 nodes of 4–8 KB text, as a grafted organization
// holds. Knowledge is the page's first read after its capabilities, and the
// list is drawn within 2 s of the page asking for it (the head's summary read
// and the face's drawing).
test.describe('a saturated organization\'s knowledge', () => {
  test.use({ knowledge: true, toyOrg: true, composed: true, saturated: true, recordCount: 300 });
  // seeding 300 entries of 4–8 KB, and the head's first reads on them
  test.setTimeout(120_000);

  test('lists its knowledge within 2 s of asking, before any other read', async ({ page, service }) => {
    await page.goto(service.url('knowledge'));
    const list = page.locator('#kn-list');
    // checked on every frame (a test's own polling would add up to a second),
    // timed from the page's request for the list
    const drawn = await page.waitForFunction(() => {
      const shown = [...document.querySelectorAll('#kn-list a')].some(a => /^Knowledge 299(?!\d)/.test(a.textContent));
      if (!shown) return false;
      const reads = performance.getEntriesByType('resource').filter(r => /\/api\/hale\/v1\/applications\//.test(r.name));
      return { now: performance.now(), reads: reads.map(r => [r.name.replace(/^.*applications\/[0-9a-f]+\//, ''), r.startTime, r.responseEnd]) };
    }, null, { polling: 'raf', timeout: 60_000 });
    const { now, reads } = await drawn.jsonValue();
    const order = reads.map(([name]) => name.replace(/\?.*/, ''));
    expect(order.slice(0, 2), 'knowledge is asked for right after the capabilities').toEqual(['capabilities', 'dna/knowledge/nodes']);
    const [, asked, answered] = reads.find(([name]) => name.startsWith('dna/knowledge/nodes'));
    const took = Math.round(now - asked);
    expect(took, `the Knowledge screen drew ${took} ms after asking (the head answered in ${Math.round(answered - asked)} ms)`).toBeLessThan(2_000);
    await expect(list.getByRole('link', { name: /^Knowledge 299\b/ })).toBeVisible();
  });
});
