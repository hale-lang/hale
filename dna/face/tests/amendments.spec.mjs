import { test, expect } from './harness.mjs';
import { isWrite } from './command-wire.mjs';

// An amendment is the one way the chart changes (GH #2274). Selecting a
// position offers its changes; each adds a step to a draft, which the head
// checks as a whole with two reads: `BatchPreview`, the chart lines it adds
// and takes out, and `AmendmentPreview`, whether it applies directly, goes
// to review (and who decides) or is refused, and why.
// Submitting sends it as one `Amend`.

// The face's reads, the draft's check among them, are no writes.
const READ_LINE = /^\s*\{\s*"(describe|call"\s*:\s*"(Index|Org|Uis|Tasks|Board|Amendments|AmendmentPreview|BatchPreview)")/;
const isMutation = request => isWrite(request) && !READ_LINE.test(request.postData() || '');
// The calls the face sends that write, by name.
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
const regions = page => ({
  chart: page.getByRole('region', { name: 'Org chart' }),
  inspector: page.getByRole('complementary', { name: 'Inspector' }),
  draft: page.getByRole('region', { name: 'Amendment draft' }),
});
// The head's verdict on the draft before it is sent (`AmendmentPreview`):
// green when it applies directly, amber when it goes to review, with the
// reason and who decides.
async function expectVerdict(draft, kind, word, decider) {
  const status = draft.getByRole('status', { name: 'Approval' });
  await expect(status).toContainText(word);
  await expect(status).toHaveClass(new RegExp('\\b' + kind + '\\b'));
  if (decider) await expect(status.locator('.deciders')).toContainText(decider);
}
const box = (chart, name) => chart.getByRole('link', { name: new RegExp('^' + name.replace('/', '\\/') + ',') });

test.describe('drafting an amendment', () => {
  test.use({ seats: ['board', 'api', 'api/dev'], vacant: ['api/qa'] });

  test('a position\'s changes add steps to a draft the head checks, and nothing is written', async ({ page, service }) => {
    const mutations = [];
    page.on('request', request => { if (isMutation(request)) mutations.push(request.url()); });
    const before = await service.refs();
    await page.goto(service.url('org', { id: 'position:api/dev' }));
    const { inspector, draft } = regions(page);
    await expect(draft).toContainText('0 steps');
    const changes = inspector.getByRole('group', { name: 'Change this position' });
    for (const name of ['+ Position under', 'Fill', 'Vacate', 'Move', 'Close', 'Charter', 'Description', 'Prompt', 'Model role']) {
      await expect(changes.getByRole('button', { name, exact: true })).toBeVisible();
    }
    // move api/dev under board: one step, and the chart lines it changes
    await changes.getByRole('button', { name: 'Move', exact: true }).click();
    const move = inspector.getByRole('form', { name: 'Move api/dev' });
    await move.getByRole('combobox', { name: 'under' }).selectOption('position:board');
    await move.getByRole('button', { name: 'Add to amendment' }).click();
    await expect(draft).toContainText('1 step');
    await expect(draft).toContainText('Move api/dev under board');
    await expect(draft.locator('.diff')).toContainText('+ under position:api/dev position:board');
    await expect(draft.getByRole('status')).toBeVisible();
    // and a second: a model role for the vacant api/qa
    await page.goto(service.url('org', { id: 'position:api/qa' }));
    await expect(inspector.getByRole('group', { name: 'Change this position' }).getByRole('button', { name: 'Vacate', exact: true })).toHaveCount(0);
    await inspector.getByRole('button', { name: 'Model role', exact: true }).click();
    await inspector.getByRole('combobox', { name: 'model role' }).fill('think.deep');
    await inspector.getByRole('button', { name: 'Add to amendment' }).click();
    await expect(draft).toContainText('2 steps');
    await expect(draft).toContainText('api/qa\'s model role: think.deep');
    // a step comes out of the draft, and the draft is checked again
    await draft.getByRole('button', { name: 'Remove step 1' }).click();
    await expect(draft).toContainText('1 step');
    await expect(draft).not.toContainText('Move api/dev under board');
    await draft.getByRole('button', { name: 'Discard' }).click();
    await expect(draft).toContainText('0 steps');
    expect(mutations).toEqual([]);
    expect(await service.refs()).toBe(before);
  });
});

// The composed head writes amendments, in memory.
test.describe('submitting an amendment', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN || !process.env.HALE_NATIVE_COMMAND_API, 'an amendment is the composed head\'s, in memory: HALE_FACE_KNOWLEDGE_BIN and HALE_NATIVE_COMMAND_API');

  test.describe('as the Board\'s only person', () => {
    test.use({ knowledge: true, composed: true, seats: ['board'] });

    test('a new position with its holder applies at once, as one amendment', async ({ page, service }) => {
      const sent = commandsSent(page);
      await page.goto(service.url('org', { id: 'position:board' }));
      const { chart, inspector, draft } = regions(page);
      await inspector.getByRole('button', { name: '+ Position under', exact: true }).click();
      const open = inspector.getByRole('form', { name: 'New position under board' });
      await open.getByRole('textbox', { name: 'name' }).fill('support');
      await open.getByRole('textbox', { name: 'charter' }).fill('Answers the people who use it.');
      await open.getByRole('combobox', { name: 'held by' }).fill(process.env.USER);
      await open.getByRole('button', { name: 'Add to amendment' }).click();
      await expect(draft).toContainText('2 steps');
      await expect(draft).toContainText('Open support under board');
      await expect(draft).toContainText(`${process.env.USER} holds support`);
      await expectVerdict(draft, 'direct', 'Applies directly');
      await draft.getByRole('button', { name: 'Apply amendment' }).click();
      const support = box(chart, 'support');
      await expect(support).toBeVisible();
      await expect(support).toHaveAccessibleName(new RegExp(`held by ${process.env.USER}`));
      await expect(draft).toContainText('0 steps');
      expect(sent).toEqual(['Amend']);
    });

    // `charter` restates a position's charter (its mandate); `amend` its
    // description. The inspector shows the charter in force.
    test('a charter restated applies at once, and the inspector shows it', async ({ page, service }) => {
      const sent = commandsSent(page);
      await page.goto(service.url('org', { id: 'position:board' }));
      const { inspector, draft } = regions(page);
      await inspector.getByRole('button', { name: 'Charter', exact: true }).click();
      const form = inspector.getByRole('form', { name: 'Charter of board' });
      await form.getByRole('textbox', { name: 'charter' }).fill('Sets direction and decides what changes.');
      await form.getByRole('button', { name: 'Add to amendment' }).click();
      await expect(draft).toContainText("board's charter: Sets direction and decides what changes.");
      await expect(draft).toContainText('charter position:board | Sets direction and decides what changes.');
      await expectVerdict(draft, 'direct', 'Applies directly');
      await draft.getByRole('button', { name: 'Apply amendment' }).click();
      await expect(draft).toContainText('0 steps');
      await expect(inspector.locator('.charter')).toHaveText('Sets direction and decides what changes.');
      expect(sent).toEqual(['Amend']);
    });
  });

  // The toy org: you hold the Board alone, so putting Sam on it applies at
  // once; after that the Board has another person, and the next change
  // waits for Sam's verdict, shown on the chart and beside the draft.
  test.describe('once the Board has a second person', () => {
    test.use({ knowledge: true, composed: true, toyOrg: true });

    test('the next amendment goes to review, decided by the other person', async ({ page, service }) => {
      const sent = commandsSent(page);
      await page.goto(service.url('org', { id: 'position:board' }));
      const { chart, inspector, draft } = regions(page);
      await inspector.getByRole('button', { name: 'Fill', exact: true }).click();
      await inspector.getByRole('combobox', { name: 'who' }).fill('sam');
      await inspector.getByRole('button', { name: 'Add to amendment' }).click();
      await expectVerdict(draft, 'direct', 'Applies directly');
      await draft.getByRole('button', { name: 'Apply amendment' }).click();
      await expect(box(chart, 'board')).toHaveAccessibleName(/held by .*sam/);

      await box(chart, 'designer').click();
      await inspector.getByRole('button', { name: 'Fill', exact: true }).click();
      await inspector.getByRole('combobox', { name: 'who' }).fill('kim');
      await inspector.getByRole('button', { name: 'Add to amendment' }).click();
      await expectVerdict(draft, 'review', 'Goes to review', 'sam');
      await draft.getByRole('button', { name: 'Propose amendment' }).click();
      const waiting = page.getByRole('region', { name: 'Waiting for a verdict' });
      await expect(waiting).toContainText('kim');
      // the same steps again: refused before anything is sent, and why
      await box(chart, 'designer').click();
      await inspector.getByRole('button', { name: 'Fill', exact: true }).click();
      await inspector.getByRole('combobox', { name: 'who' }).fill('kim');
      await inspector.getByRole('button', { name: 'Add to amendment' }).click();
      await expectVerdict(draft, 'blocked', 'Can\'t be applied');
      await expect(draft.getByRole('status', { name: 'Approval' })).toContainText('already proposed');
      await expect(draft.getByRole('button', { name: /amendment$/ })).toHaveCount(0);
      await draft.getByRole('button', { name: 'Discard' }).click();
      await expect(waiting).toContainText('fill');
      await expect(waiting).toContainText('kim');
      await expect(waiting).toContainText('Decided by');
      await expect(waiting).toContainText('sam');
      // you asked for it, so it is not yours to decide
      await expect(waiting.getByRole('button', { name: 'Approve' })).toHaveCount(0);
      // the chart marks the position, still vacant until the verdict
      await expect(box(chart, 'designer')).toHaveClass(/\bpending\b/);
      await expect(box(chart, 'designer')).toContainText('vacant');
      expect(sent).toEqual(['Amend', 'Amend']);
      // on the board it is a task awaiting the Board's verdict, not yours to give
      await page.goto(service.url('board'));
      const task = page.getByRole('listitem', { name: 'Awaiting verdict' }).getByRole('article', { name: /^Amendment: / });
      await expect(task).toContainText('Amendment');
      await expect(task).toContainText('Waiting on');
      await expect(task).toContainText('sam');
      await expect(task).toContainText('You asked for this amendment');
      await expect(task.getByRole('button', { name: 'Approve' })).toHaveCount(0);
    });
  });

  // An agent asked for this one on your behalf: the record keeps you as
  // who asked, with `agent` set, and the head lets you decide what your
  // agent asked. On the toy org's Board of one, the face must offer you
  // the verdict, or the amendment could never be decided.
  test.describe('an agent\'s amendment', () => {
    const steps = 'fill position:designer kim\n';
    test.use({ knowledge: true, composed: true, toyOrg: true, rows: [['amendment.proposed', 'agent-charter', JSON.stringify({
      by: 'you', agent: 'true', steps, approval: 'review', deciders: 'you',
      why: 'your agent asked, so you decide',
    }), 'you']] });

    test('is decided by the person it asked for', async ({ page, service }) => {
      const sent = commandsSent(page);
      await page.goto(service.url('org', { id: 'position:designer' }));
      const waiting = page.getByRole('region', { name: 'Waiting for a verdict' });
      const item = waiting.getByRole('listitem').filter({ hasText: 'agent-charter' });
      await expect(item).toContainText('(their agent)');
      await expect(item.locator('.deciders')).toContainText(/Decided by \S*you/);
      const answered = page.waitForResponse(r => r.url().endsWith('/commands') && /"AmendmentDecide"/.test(r.request().postData() || ''));
      await item.getByRole('button', { name: 'Approve' }).click();
      const reply = await (await answered).json();
      expect(reply.receipt.structure.state, JSON.stringify(reply)).toBe('applied');
      await expect(box(page.getByRole('region', { name: 'Org chart' }), 'designer')).toHaveAccessibleName(/held by .*kim/);
      await expect(page.getByRole('region', { name: 'Waiting for a verdict' })).toHaveCount(0);
      expect(sent).toEqual(['AmendmentDecide']);
    });

    // The same amendment on the Board: its task awaits your verdict, and
    // its card offers it, as the Org screen's list does.
    test('is decided from its Board card by the person it asked for', async ({ page, service }) => {
      const sent = commandsSent(page);
      await page.goto(service.url('board'));
      const lane = name => page.getByRole('listitem', { name });
      const card = lane('Awaiting verdict').locator('.card', { hasText: 'designer' });
      await expect(card).toBeVisible();
      await expect(card).not.toContainText('You asked for this amendment');
      const answered = page.waitForResponse(r => r.url().endsWith('/commands') && /"TaskVerdict"/.test(r.request().postData() || ''));
      await card.getByRole('button', { name: 'Approve' }).click();
      const reply = await (await answered).json();
      expect(reply.ok, JSON.stringify(reply)).toBe(true);
      await expect(lane('Done').locator('.card', { hasText: 'designer' })).toBeVisible();
      await expect(lane('Awaiting verdict').locator('.card', { hasText: 'designer' })).toHaveCount(0);
      expect(sent).toEqual(['TaskVerdict']);
    });
  });
});
