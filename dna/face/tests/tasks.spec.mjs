import { test, expect } from './harness.mjs';

// The calls the face sends, by name, reads and the describe left out.
const READS = new Set(['Index', 'Org', 'Uis', 'Tasks', 'Board', 'Amendments', 'AmendmentPreview', 'BatchPreview']);
function commandsSent(page) {
  const sent = [];
  page.on('request', request => {
    if (request.method() !== 'POST' || !request.url().endsWith('/commands')) return;
    let line;
    try { line = JSON.parse(request.postData() || '{}'); } catch { return; }
    if (line.call && !READS.has(line.call)) sent.push(line.call);
  });
  return sent;
}

// Every task runs a definition, a one-off by default: opened for a
// position, its step taken by someone who holds it, handed back, taken
// again and done, each one command, the board showing it without a reload.
// A step at a vacant position is stuck, and says so. The head writes the
// rows to the record's Ledger, which it reaches through memory, so this
// needs the Knowledge fixture program (HALE_FACE_KNOWLEDGE_BIN).
test.describe('tasks for positions', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN, 'the Ledger is memory\'s: HALE_FACE_KNOWLEDGE_BIN was not supplied');
  test.use({ knowledge: true, seats: ['board', 'eng'], vacant: ['ops'] });

  test('open, take, hand back and finish a one-off; a step at a vacant position is stuck', async ({ page, service }, testInfo) => {
    const sent = commandsSent(page);
    await page.goto(service.url('board'));
    const lane = name => page.getByRole('listitem', { name });
    const card = (name, title) => lane(name).getByRole('article', { name: title });
    const inspector = page.getByRole('complementary', { name: 'Inspector' });
    await expect(page.getByRole('combobox', { name: 'Whose tasks' })).toHaveValue('all');
    for (const name of ['To do', 'Doing', 'Awaiting verdict', 'Done']) await expect(lane(name)).toBeVisible();
    await expect(page.getByRole('listitem', { name: 'Backlog' })).toHaveCount(0);
    await expect(page.getByRole('listitem', { name: 'In review' })).toHaveCount(0);

    // open: a one-off for eng, which I hold, waiting on me
    await page.getByRole('textbox', { name: 'What needs doing' }).fill('Write the release notes');
    await expect(page.getByRole('combobox', { name: 'Definition', exact: true })).toHaveValue('one-off');
    await page.getByRole('combobox', { name: 'For position' }).selectOption('position:eng');
    await page.getByRole('button', { name: 'Open task' }).click();
    const notes = card('To do', 'Write the release notes');
    await expect(notes).toContainText('One-off');
    await expect(notes).toContainText('Do it · eng');
    await expect(notes).toContainText('Waiting on');
    await expect(notes).toContainText('You');
    expect(sent).toEqual(['TaskOpen']);
    // the chart counts it on eng's box, a step waiting on the position
    await page.goto(service.url('org'));
    await expect(page.getByRole('region', { name: 'Org chart' }).getByRole('link', { name: /^eng,/ })).toContainText('1 open');
    await page.goto(service.url('board'));

    // take: I hold eng, so the step is mine to take, and it is Doing
    await notes.getByRole('button', { name: 'Take' }).click();
    const doing = card('Doing', 'Write the release notes');
    await expect(doing.locator('.meta')).toContainText(/^Taken by \S* ?You$/);
    // hand back: open again, then taken again
    await doing.getByRole('button', { name: 'Hand back' }).click();
    await expect(card('To do', 'Write the release notes')).toBeVisible();
    await card('To do', 'Write the release notes').getByRole('button', { name: 'Take' }).click();
    expect(sent).toEqual(['TaskOpen', 'TaskTake', 'TaskHandBack', 'TaskTake']);

    // done: the one step is done, so the task is
    await card('Doing', 'Write the release notes').getByRole('button', { name: 'Done', exact: true }).click();
    const done = card('Done', 'Write the release notes');
    await expect(done).toContainText('done');
    await done.getByRole('button', { name: /^Steps/ }).click();
    await expect(done.getByRole('list', { name: 'Steps of Write the release notes' })).toContainText(/Do it @ eng · You did it as eng/);
    expect(sent).toEqual(['TaskOpen', 'TaskTake', 'TaskHandBack', 'TaskTake', 'TaskDone']);

    // a step at the vacant ops: no one can take it, and the board says why
    await page.getByRole('textbox', { name: 'What needs doing' }).fill('Rotate the certificates');
    await page.getByRole('combobox', { name: 'For position' }).selectOption('position:ops');
    await page.getByRole('button', { name: 'Open task' }).click();
    const certs = card('To do', 'Rotate the certificates');
    await expect(certs).toContainText('Ops is vacant, so no one can take this step.');
    await expect(certs.getByRole('button', { name: 'Take' })).toHaveCount(0);
    await expect(page.getByLabel('Counts')).toContainText('Stuck: 1');

    // the filters: waiting on my hats leaves it out; by position and search find it
    const whose = page.getByRole('combobox', { name: 'Whose tasks' });
    await whose.selectOption('mine');
    await expect(lane('To do')).not.toContainText('Rotate the certificates');
    await whose.selectOption('position:ops');
    await expect(certs).toBeVisible();
    await expect(lane('Done')).not.toContainText('Write the release notes');
    await whose.selectOption('all');
    await page.getByRole('searchbox', { name: 'Search' }).fill('release');
    await expect(lane('Done')).toContainText('Write the release notes');
    await expect(lane('To do')).not.toContainText('Rotate the certificates');
    await page.screenshot({ path: testInfo.outputPath('tasks.png'), fullPage: true });
  });

  test('a task for a position the chart does not state is refused', async ({ page, service }) => {
    await page.goto(service.url('board'));
    const reply = await page.evaluate(async ([app]) => {
      const r = await fetch(`/api/hale/v1/applications/${app}/commands`, {
        method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' },
        body: JSON.stringify({ call: 'TaskOpen', payload: { request_id: 'r-unknown', outcome: 'x', position: 'position:nowhere' } }),
      });
      return r.json();
    }, [service.application]);
    expect(JSON.stringify(reply)).toContain('unknown_position');
  });
});
