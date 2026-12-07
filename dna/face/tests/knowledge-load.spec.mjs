import { test, expect } from './harness.mjs';
import { waitScale } from './environment.mjs';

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

test.describe('the knowledge overview', () => {
  test.use({ knowledge: true, toyOrg: true, composed: true });

  test('reads each entry\'s relations once on a first load, however often it is drawn', async ({ page, service }) => {
    const relations = [];
    page.on('request', r => {
      const u = new URL(r.url());
      if (/\/dna\/knowledge\/(edges|bindings)$/.test(u.pathname)) relations.push(u.pathname.split('/').pop() + ' ' + u.searchParams.get('id'));
    });
    await page.goto(service.url('knowledge'));
    await expect(page.locator('#kn-list').getByRole('link', { name: service.name })).toBeVisible();
    // the calls and the remaining reads land, each drawing Knowledge again
    await page.waitForLoadState('networkidle');
    await page.waitForTimeout(1000);
    expect(relations.length).toBeGreaterThan(0);
    expect(relations.length, relations.join('\n')).toBe(new Set(relations).size);
  });
});

// Reads held back to land in a chosen order (GH #2305 review).
function holder(page, pattern, when = () => true) {
  let release; const held = new Promise(r => { release = r; });
  const seen = [];
  page.route(pattern, async route => {
    if (!when(new URL(route.request().url()))) return route.continue();
    seen.push(route.request().url());
    await held;
    await route.continue();
  });
  return { release, seen };
}

// The removal the toy org's head does not carry out, accepted: the face's
// own path after a write (the receipt, the reload) is what is tested.
async function acceptRemoval(page, held = Promise.resolve()) {
  await page.route('**/commands', async route => {
    if (!(route.request().postData() || '').includes('"KnowledgeNodeRetire"')) return route.fallback();
    await held;
    await route.fulfill({ json: { ok: true, head: 'f'.repeat(40), revision: 99 } });
  });
}

test.describe('late reads on the Knowledge screen', () => {
  test.use({ knowledge: true, toyOrg: true, composed: true });

  test('an entry opened by link reads its text once, and what is typed outlives the reads after it', async ({ page, service }) => {
    const text = holder(page, '**/dna/knowledge/nodes?**', u => u.searchParams.has('id'));
    const practices = holder(page, '**/dna/practices?**');
    // the head's calls are held until the text read is out
    const calls = holder(page, '**/commands', () => true);
    let indexAsked = false;
    page.on('request', r => { if ((r.postData() || '').includes('"Index"')) indexAsked = true; });
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    await expect(node).toContainText('reading the whole text…');
    await expect.poll(() => text.seen.length).toBe(1);
    // the calls land while the text is out (the reads after them start): the
    // screen is drawn again, and asks for the text no second time
    calls.release();
    await expect.poll(() => indexAsked, { timeout: 30_000 }).toBe(true);
    await page.waitForTimeout(300);
    expect(text.seen.length).toBe(1);
    text.release();
    // the head answers one request at a time: the calls released before it
    // are answered first
    await expect(node).not.toContainText('reading the whole text…', { timeout: 30_000 });
    await expect(node.locator('p.text')).toHaveText(service.text);
    const why = node.getByPlaceholder('why it goes, in a line');
    await why.fill('kept while the rest lands');
    practices.release();
    await page.waitForFunction(() => performance.getEntriesByType('resource').some(r => r.name.includes('/dna/practices?')));
    await page.waitForTimeout(500);
    await expect(why).toHaveValue('kept while the rest lands');
    expect(text.seen.length).toBe(1);
  });

  test('entered by link, the header gains the organization when the index lands', async ({ page, service }) => {
    // the index, held back, answers with the organization's name
    let release; const held = new Promise(r => { release = r; });
    await page.route('**/commands', async route => {
      if (!(route.request().postData() || '').includes('"Index"')) return route.continue();
      await held;
      const answer = await route.fetch();
      const body = await answer.json();
      await route.fulfill({ response: answer, json: { ...body, name: 'Toy Works' } });
    });
    const index = { release };
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    await expect(node.getByRole('heading', { name: service.name, exact: true })).toBeVisible();
    await expect(page.locator('#horizon .org')).toContainText('record ');
    index.release();
    await expect(page.locator('#horizon .org')).toHaveText('Toy Works', { timeout: 30_000 });
  });

  test('a knowledge write keeps its receipt on the screen it settles on', async ({ page, service }) => {
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    const why = node.getByPlaceholder('why it goes, in a line');
    await expect(why).toBeVisible({ timeout: 30_000 });
    await acceptRemoval(page);
    await why.fill('superseded by the handbook');
    await node.getByRole('button', { name: 'Submit removal for approval' }).click();
    const receipt = page.locator('.receipt').filter({ hasText: 'retirement of' });
    await expect(receipt.first()).toBeVisible({ timeout: 30_000 });
    // the reload after the write lands, knowledge last: the receipt stays
    await page.waitForLoadState('networkidle');
    await page.waitForTimeout(500);
    await expect(receipt.first()).toBeVisible();
  });

  test('a write from an open entry keeps its receipt when the entry\'s text is read again', async ({ page, service }) => {
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    const why = node.getByPlaceholder('why it goes, in a line');
    await expect(why).toBeVisible({ timeout: 30_000 });
    // from here the entry's text read is held: the list read after the write
    // carries its summary only
    await acceptRemoval(page);
    let armed = true;
    const text = holder(page, '**/dna/knowledge/nodes?**', u => armed && u.searchParams.has('id'));
    await why.fill('superseded by the handbook');
    await node.getByRole('button', { name: 'Submit removal for approval' }).click();
    const receipt = page.locator('.receipt').filter({ hasText: 'retirement of' });
    await expect(receipt.first()).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => text.seen.length, { timeout: 30_000 }).toBeGreaterThan(0);
    armed = false;
    text.release();
    await expect(node).not.toContainText('reading the whole text…');
    await expect(node.locator('p.text')).toHaveText(service.text);
    await expect(receipt.first()).toBeVisible();
  });

  test('a write\'s receipt stays with its entry when another is opened while the text is read', async ({ page, service }) => {
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    const why = node.getByPlaceholder('why it goes, in a line');
    await expect(why).toBeVisible({ timeout: 30_000 });
    await acceptRemoval(page);
    let armed = true;
    const text = holder(page, '**/dna/knowledge/nodes?**', u => armed && u.searchParams.has('id'));
    await why.fill('superseded by the handbook');
    await node.getByRole('button', { name: 'Submit removal for approval' }).click();
    const receipt = page.locator('.receipt').filter({ hasText: 'retirement of' });
    await expect(receipt.first()).toBeVisible({ timeout: 30_000 });
    await expect.poll(() => text.seen.length, { timeout: 30_000 }).toBeGreaterThan(0);
    // another entry, opened while the first one's text is still being read
    await page.locator('#kn-list').getByRole('link', { name: /^Knowledge 0\b/ }).click();
    await expect(node.getByRole('heading', { name: 'Knowledge 0', exact: true })).toBeVisible();
    await expect(receipt).toHaveCount(0);
    armed = false;
    text.release();
    await expect(node).not.toContainText('reading the whole text…');
    await page.waitForTimeout(500);
    await expect(node.getByRole('heading', { name: 'Knowledge 0', exact: true })).toBeVisible();
    await expect(receipt).toHaveCount(0);
  });

  test('a write answered after another entry is opened leaves its receipt off that entry', async ({ page, service }) => {
    await page.goto(service.url('knowledge', { id: service.knowledge }));
    const node = page.getByRole('region', { name: 'Node' });
    const why = node.getByPlaceholder('why it goes, in a line');
    await expect(why).toBeVisible({ timeout: 30_000 });
    let answer; const held = new Promise(r => { answer = r; });
    await acceptRemoval(page, held);
    await why.fill('superseded by the handbook');
    const asked = page.waitForRequest(r => (r.postData() || '').includes('"KnowledgeNodeRetire"'));
    await node.getByRole('button', { name: 'Submit removal for approval' }).click();
    await asked;
    // another entry, its text read, while the head has not answered the write
    await page.locator('#kn-list').getByRole('link', { name: /^Knowledge 0\b/ }).click();
    await expect(node.getByRole('heading', { name: 'Knowledge 0', exact: true })).toBeVisible();
    await expect(node).not.toContainText('reading the whole text…', { timeout: 30_000 });
    const reloaded = page.waitForResponse(r => /\/dna\/knowledge\/nodes\?/.test(r.url()) && r.url().includes('fields=summary'), { timeout: 30_000 });
    answer();
    await reloaded;
    await page.waitForLoadState('networkidle');
    await page.waitForTimeout(500);
    await expect(node.getByRole('heading', { name: 'Knowledge 0', exact: true })).toBeVisible();
    await expect(page.locator('.receipt').filter({ hasText: 'retirement of' })).toHaveCount(0);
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

  // 2 s on a quiet machine, widened by the wait scale the DNA fixtures use
  // (`dna::wait_scale()`, HALE_DNA_WAIT_SCALE): a shared CI runner answered
  // the same read in 3-4 s (GH #2330)
  const scale = waitScale(process.env.HALE_DNA_WAIT_SCALE);
  const budget = 2_000 * scale;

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
    expect(took, `the Knowledge screen drew ${took} ms after asking (the head answered in ${Math.round(answered - asked)} ms; budget ${budget} ms, wait scale ${scale})`).toBeLessThan(budget);
    await expect(list.getByRole('link', { name: /^Knowledge 299\b/ })).toBeVisible();
  });
});

// The budget's multiplier reads HALE_DNA_WAIT_SCALE as `dna::wait_scale()`
// does, so a malformed value cannot widen it (GH #2330): `3s` is 1, as
// Hale's parse_int refuses it, not the 3 a prefix parse would take.
test('the wait scale reads like dna::wait_scale', () => {
  // explicit inputs only: CI sets HALE_DNA_WAIT_SCALE=3, which none of these read
  const cases = [['3', 3], ['3s', 1], ['', 1], ['0', 1], ['-1', 1], [undefined, 1], ['3\n', 3], [' 3', 3], ['+3', 3], ['03', 3], ['x', 1], ['1.5', 1]];
  for (const [raw, want] of cases) expect(waitScale(raw), JSON.stringify(raw)).toBe(want);
});
