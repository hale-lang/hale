import { test, expect } from './harness.mjs';
import { isWrite } from './command-wire.mjs';

// The face reads through the commands relay too: a POST whose line is a
// read call (`Index`, `Org`, `Tasks`, `BatchPreview`) or the describe is no write.
const READ_LINE = /^\s*\{\s*"(describe|call"\s*:\s*"(Index|Org|Uis|Tasks|BatchPreview)")/;
const isMutation = request => isWrite(request) && !READ_LINE.test(request.postData() || '');

// The org chart top-down, as the graph states it: the purpose at the top,
// each position a box under what it sits under (`api/dev` under `api`),
// joined by connector lines; a box shows its holders as avatars, a vacant
// one is dashed, and selecting one opens its charter and actions. Reading
// the chart writes nothing.
test.describe('the org chart', () => {
  test.use({ seats: ['board', 'api', 'api/dev'], vacant: ['api/qa'] });

  // A position's box: a link named for the position, then who holds it.
  const box = (chart, name) => chart.getByRole('link', { name: new RegExp('^' + name.replace('/', '\\/') + ',') });

  test('draws a tree of boxes with holders and vacancies, and writes nothing', async ({ page, service }, testInfo) => {
    const mutations = [];
    page.on('request', request => { if (isMutation(request)) mutations.push(request.url()); });
    const before = await service.refs();
    await page.goto(service.url('org'));
    const chart = page.getByRole('region', { name: 'Org chart' });
    for (const name of ['board', 'api', 'api/dev', 'api/qa']) await expect(box(chart, name)).toBeVisible();
    // a parent's children are the boxes of the list under its own
    const kids = box(chart, 'api').locator('xpath=..').locator(':scope > ul > li > a.box');
    await expect(kids).toHaveCount(2);
    await expect(kids.nth(0)).toHaveAccessibleName(/^api\/dev,/);
    await expect(kids.nth(1)).toHaveAccessibleName(/^api\/qa,/);
    await expect(box(chart, 'board').locator('xpath=..').locator(':scope > ul')).toHaveCount(0);
    // and sit below it
    const parent = await box(chart, 'api').boundingBox();
    const child = await box(chart, 'api/dev').boundingBox();
    expect(child.y).toBeGreaterThan(parent.y + parent.height);
    // a held position shows its holder as an avatar; a vacant one is dashed
    await expect(box(chart, 'board')).toHaveAccessibleName(new RegExp(`held by ${process.env.USER}`));
    await expect(box(chart, 'board').locator('.av.person')).toHaveCount(1);
    await expect(box(chart, 'board')).toContainText('org default');
    await expect(box(chart, 'api/qa')).toHaveClass(/\bvacant\b/);
    await expect(box(chart, 'api/qa')).toContainText('vacant');
    await expect(box(chart, 'api/qa').locator('.av')).toHaveCount(0);
    expect(await box(chart, 'api/qa').evaluate(e => getComputedStyle(e).borderTopStyle)).toBe('dashed');
    await page.screenshot({ path: testInfo.outputPath('chart.png'), fullPage: true });
    // selecting a box opens its charter and actions in the inspector
    await box(chart, 'board').click();
    await expect(box(chart, 'board')).toHaveAttribute('aria-current', 'true');
    await expect(box(chart, 'api')).not.toHaveAttribute('aria-current', 'true');
    const inspector = page.getByRole('complementary', { name: 'Inspector' });
    await expect(inspector.getByRole('heading', { name: 'board', exact: true })).toBeVisible();
    await expect(inspector).toContainText('No charter yet.');
    await expect(inspector).toContainText('position:board');
    await expect(inspector).toContainText(process.env.USER);
    await expect(inspector).toContainText(/mandate/);
    expect(decodeURIComponent(new URL(page.url()).hash)).toContain('position:board');
    await page.goBack();
    await expect(inspector.getByRole('heading', { name: 'Select a position', exact: true })).toBeVisible();
    await expect(chart.locator('[aria-current="true"]')).toHaveCount(0);
    expect(mutations).toEqual([]);
    expect(await service.refs()).toBe(before);
  });

  // On a phone the chart keeps its shape: wider than the screen, it
  // scrolls sideways inside its own frame and the page does not, and the
  // selected box is brought into view.
  test('scrolls sideways inside its own frame on a phone', async ({ page, service }, testInfo) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(service.url('org', { id: 'position:api/qa' }));
    const chart = page.getByRole('region', { name: 'Org chart' });
    const frame = chart.getByRole('group', { name: 'The chart, top down' });
    await expect(box(chart, 'api/qa')).toHaveAttribute('aria-current', 'true');
    const sizes = await frame.evaluate(f => ({ scroll: f.scrollWidth, client: f.clientWidth, left: f.scrollLeft }));
    expect(sizes.scroll).toBeGreaterThan(sizes.client);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
    const f = await frame.boundingBox();
    const b = await box(chart, 'api/qa').boundingBox();
    expect(b.x).toBeGreaterThanOrEqual(f.x);
    expect(b.x + b.width).toBeLessThanOrEqual(f.x + f.width);
    await page.screenshot({ path: testInfo.outputPath('chart-phone.png'), fullPage: true });
    await frame.evaluate(e => { e.scrollLeft = 0; });
    await expect(box(chart, 'board')).toBeInViewport();
  });

  // Drawing the chart by hand: a stated position offers to say what it
  // does, to move, and to retire; checking a change previews the chart
  // lines it would add without writing anything.
  test('a position offers its changes, and checking one writes nothing', async ({ page, service }) => {
    const mutations = [];
    page.on('request', request => { if (isMutation(request)) mutations.push(request.url()); });
    const before = await service.refs();
    await page.goto(service.url('org', { id: 'position:api/dev' }));
    const inspector = page.getByRole('complementary', { name: 'Inspector' });
    await expect(inspector.getByRole('heading', { name: 'api/dev', exact: true })).toBeVisible();
    await expect(inspector.getByRole('heading', { name: /Describe this position|Change its description/ })).toBeVisible();
    await expect(inspector.getByRole('heading', { name: 'Move it under another position', exact: true })).toBeVisible();
    await expect(inspector.getByRole('heading', { name: 'Remove this position', exact: true })).toBeVisible();
    await expect(inspector.getByRole('combobox', { name: 'under', exact: true })).toContainText('board');
    await inspector.getByPlaceholder('one sentence on what this position does').fill('Keeps the api correct and fast.');
    await inspector.getByRole('button', { name: 'Preview' }).first().click();
    await expect(inspector).toContainText('+ keeps position:api/dev Keeps the api correct and fast.');
    await expect(inspector.getByRole('button', { name: 'Submit for approval' }).first()).toBeVisible();
    expect(mutations).toEqual([]);
    expect(await service.refs()).toBe(before);
  });

  test('a position the chart shows is one the record states', async ({ page, service }) => {
    await page.goto(service.url('org', { id: 'position:nowhere' }));
    const inspector = page.getByRole('complementary', { name: 'Inspector' });
    await expect(inspector.getByRole('heading', { name: 'Select a position', exact: true })).toBeVisible();
    await expect(box(page.getByRole('region', { name: 'Org chart' }), 'board')).toBeVisible();
  });
});
