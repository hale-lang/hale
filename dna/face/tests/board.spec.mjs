import { test, expect } from './harness.mjs';
import { isWrite } from './command-wire.mjs';

// The face reads through the commands relay too: a POST whose line is a
// read call (`Index`, `Org`, `Tasks`, `Board`, `Amendments`, `AmendmentPreview`, `BatchPreview`) or the describe is no write.
const READ_LINE = /^\s*\{\s*"(describe|call"\s*:\s*"(Index|Org|Uis|Tasks|Board|Amendments|AmendmentPreview|BatchPreview)")/;
const isMutation = request => isWrite(request) && !READ_LINE.test(request.postData() || '');

// The board: a pending Review waits for a verdict, a settled one is done, opening a card shows the Review and its question, and reading
// the board writes nothing.
test('a pending Review awaits a verdict, a settled one is done, and nothing is written', async ({ page, service }, testInfo) => {
  const mutations = [];
  page.on('request', request => { if (isMutation(request)) mutations.push(request.url()); });
  const before = await service.refs();
  await page.goto(service.url('board'));
  const needs = page.getByRole('listitem', { name: 'Awaiting verdict' });
  const settled = page.getByRole('listitem', { name: 'Done' });
  const card = (lane, id) => lane.locator('.card', { hasText: id });
  await expect(card(needs, service.pending_review)).toBeVisible();
  await expect(card(settled, service.review)).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath('board.png'), fullPage: true });
  await card(needs, service.pending_review).locator('a.title').click();
  const inspector = page.getByRole('complementary', { name: 'Inspector' });
  await expect(inspector).toContainText(service.pending_review);
  await expect(inspector).toContainText(service.pending_question);
  await expect(inspector).toContainText(/pending/);
  expect(new URL(page.url()).hash).toContain(encodeURIComponent(service.pending_review));
  await page.goBack();
  await expect(inspector.getByRole('heading', { name: 'Select a card', exact: true })).toBeVisible();
  expect(mutations).toEqual([]);
  expect(await service.refs()).toBe(before);
});

test('the To do lane says why it is empty when the head cannot read tasks', async ({ page, service }) => {
  await page.goto(service.url('board'));
  const handed = page.getByRole('listitem', { name: 'To do' });
  await expect(handed).toContainText(/nothing here|not readable/);
});

// A task that runs the organization's own definition: its steps in order,
// each at its position, the bar and the timeline following them; a verdict
// step is never given by whoever did the work, and when everyone holding
// its position did, the task says it is stuck. The definition is stated by
// an amendment, which the composed head writes.
test.describe('a task that runs a definition', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN || !process.env.HALE_NATIVE_COMMAND_API, 'a definition is the composed head\'s, in memory: HALE_FACE_KNOWLEDGE_BIN and HALE_NATIVE_COMMAND_API');
  test.use({ knowledge: true, composed: true, seats: ['board', 'eng'] });

  test('moves step by step, and its verdict is not the worker\'s', async ({ page, service }) => {
    await page.goto(service.url('board'));
    const reply = await page.evaluate(async path => {
      const head = (await (await fetch('/api/hale/v1/applications', { credentials: 'same-origin' })).json()).source.record_head;
      return (await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
        body: JSON.stringify({ call: 'Amend', payload: { request_id: 'define-ship', record_head: head,
          steps: 'define ship | Ship it | Build @eng work: Build it.; Check @eng verdict: Check the build.\n' } }) })).json();
    }, service.apiPath);
    expect(reply.receipt.structure.state, JSON.stringify(reply)).toBe('applied');
    await page.reload();
    await expect(page.getByRole('region', { name: 'Definitions' })).toContainText(/Ship it\s*Build @ eng → Check @ eng, verdict/);

    await page.getByRole('textbox', { name: 'What needs doing' }).fill('Ship 1.0');
    await page.getByRole('combobox', { name: 'Definition', exact: true }).selectOption('ship');
    await page.getByRole('combobox', { name: 'For position' }).selectOption('position:eng');
    await page.getByRole('button', { name: 'Open task' }).click();
    const lane = name => page.getByRole('listitem', { name });
    const todo = lane('To do').getByRole('article', { name: 'Ship 1.0' });
    await expect(todo).toContainText('Ship it');
    await expect(todo).toContainText('Build · eng');
    await expect(todo.getByRole('img', { name: 'Step 1 of 2' })).toBeVisible();
    await todo.getByRole('button', { name: 'Take' }).click();
    await lane('Doing').getByRole('article', { name: 'Ship 1.0' }).getByRole('button', { name: 'Done: next step' }).click();

    const verdict = lane('Awaiting verdict').getByRole('article', { name: 'Ship 1.0' });
    await expect(verdict).toContainText('Check · eng');
    await expect(verdict.getByRole('img', { name: 'Step 2 of 2' })).toBeVisible();
    await expect(verdict).toContainText('Everyone holding eng worked on this, so no one can give the verdict.');
    await expect(verdict).toContainText('You did the work on this, so you can\'t give the verdict.');
    await expect(verdict.getByRole('button', { name: 'Approve' })).toHaveCount(0);
    await verdict.getByRole('button', { name: /^Steps/ }).click();
    const steps = verdict.getByRole('list', { name: 'Steps of Ship 1.0' });
    await expect(steps).toContainText('Build @ eng · You did it as eng');
    await expect(steps).toContainText('Check @ eng · verdict');

    // the definition filter keeps the tasks that run it
    await page.getByRole('combobox', { name: 'By definition' }).selectOption('one-off');
    await expect(lane('Awaiting verdict')).not.toContainText('Ship 1.0');
    await page.getByRole('combobox', { name: 'By definition' }).selectOption('ship');
    await expect(verdict).toBeVisible();
  });
});
