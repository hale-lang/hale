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
});

// The saturated case: ~300 nodes of 4–8 KB text, as a grafted organization
// holds. The Knowledge screen is drawn within 2 s, and an entry opened shows
// its whole text.
test.describe('a saturated organization\'s knowledge', () => {
  test.use({ knowledge: true, toyOrg: true, composed: true, saturated: true, recordCount: 300 });

  test('renders within 2 s, and an entry opened shows its whole text', async ({ page, service }) => {
    const started = Date.now();
    await page.goto(service.url('knowledge'));
    const list = page.locator('#kn-list');
    await expect(list.getByRole('link', { name: /^Knowledge 299\b/ })).toBeVisible({ timeout: 60_000 });
    const took = Date.now() - started;
    expect(took, `the Knowledge screen drew in ${took} ms`).toBeLessThan(2_000);
    await list.getByRole('link', { name: /^Knowledge 299\b/ }).click();
    const node = page.getByRole('region', { name: 'Node' });
    await expect(node.getByRole('heading', { name: 'Knowledge 299', exact: true })).toBeVisible();
    // the seed's text for entry 299 is 4096 + (299 * 977) % 4097 bytes
    const size = 4096 + (299 * 977) % 4097;
    await expect(node.locator('p.text')).toHaveText(new RegExp(`^Knowledge 299 records what`));
    expect((await node.locator('p.text').textContent()).length).toBe(size);
  });
});
