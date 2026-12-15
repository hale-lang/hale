import { test, expect } from './harness.mjs';
import { openToyTasks } from './toy-org.mjs';

// Hats (GH #2274): a position worn by whoever holds it. The Hats screen
// shows the layers a step's context is rendered from, as the head reads
// them (`HatContext`): the org's default, the position's, the wearer's own,
// the task, the step; then the role they resolve to and its model. The
// position's prompt and model role change by amendment; the wearer's own
// layer is saved directly (`HatSave`). On the toy org, through the composed
// head.
test.describe('hats', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN || !process.env.HALE_NATIVE_COMMAND_API, 'hats are the composed head\'s, in memory: HALE_FACE_KNOWLEDGE_BIN and HALE_NATIVE_COMMAND_API');
  test.use({ knowledge: true, composed: true, toyOrg: true });

  // Thoughts (dna/core/thoughts.hl): as the Board, which you hold, set a
  // goal on lead, directly under it, and add an initiative of the Board's
  // own; lead's hat then carries the goal in its thoughts layer.
  test('sets a goal on a position below and adds an initiative, as a position you hold', async ({ page, service }) => {
    await page.goto(service.url('hats', { id: 'position:board' }));
    await page.reload();
    const thoughts = page.getByRole('region', { name: 'Thoughts' });
    await thoughts.getByRole('combobox', { name: 'Goal for' }).selectOption('position:lead');
    await thoughts.getByRole('textbox', { name: 'Goal', exact: true }).fill('Ship the first release this week.');
    await thoughts.getByRole('button', { name: 'Set the goal' }).click();
    // a write redraws the view: type the next one into the redrawn panel
    await expect(page.getByText('The goal is set.')).toBeVisible();
    await page.getByRole('region', { name: 'Thoughts' }).getByRole('textbox', { name: 'Initiative', exact: true }).fill('Read every plan lead writes.');
    await page.getByRole('region', { name: 'Thoughts' }).getByRole('button', { name: 'Add the initiative' }).click();
    await expect(page.getByRole('region', { name: 'Thoughts' }).getByRole('list', { name: 'Its initiatives' })).toContainText('Read every plan lead writes.');
    const layers = page.getByRole('region', { name: 'Layers' });
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Thoughts');
    await layers.getByRole('combobox', { name: 'Position' }).selectOption('position:lead');
    await expect(page.getByRole('region', { name: 'Thoughts' }).getByRole('list', { name: 'Goals set for it' })).toContainText('Ship the first release this week.');
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Ship the first release this week.');
  });

  test('shows the layers, changes the position\'s by amendment and saves your own', async ({ page, service }) => {
    await page.goto(service.url('org'));
    await openToyTasks(page, service);
    await page.goto(service.url('hats', { id: 'position:engineer-backend' }));
    await page.reload();
    const layers = page.getByRole('region', { name: 'Layers' });
    await expect(layers.getByRole('combobox', { name: 'Position' })).toHaveValue('position:engineer-backend');
    await expect(layers.getByRole('combobox', { name: 'Worn by' })).toHaveValue('agent:ada');
    const prompts = layers.getByRole('list', { name: 'Prompt layers' });
    for (const name of ['Org default', 'Position', 'Hat (ada)', 'Task', 'Step']) await expect(prompts).toContainText(name);
    // the position names tools.standard, which the habitat maps to a model
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Write the failing test before the fix.');
    await expect(layers.getByRole('status', { name: 'Resolves to' })).toContainText('tools.standard');
    await expect(layers.getByRole('status', { name: 'Resolves to' })).toContainText('claude-sonnet-5-5');
    // the hat layer is ada's own: not yours to save
    const change = page.getByRole('region', { name: 'Change the hat' });
    await expect(change.getByRole('form', { name: 'Your layer' })).toHaveCount(0);
    await expect(change).toContainText('only they save it');

    // the position's model role: an amendment step, applied by the Board's only person
    await change.getByRole('combobox', { name: 'Position model role' }).fill('think.deep');
    await change.getByRole('button', { name: 'Add to amendment' }).click();
    const draft = page.getByRole('region', { name: 'Amendment draft' });
    await expect(draft).toContainText('set position:engineer-backend model think.deep');
    await draft.getByRole('button', { name: /amendment$/ }).click();
    await expect(draft).toContainText('0 steps');
    await expect(layers.getByRole('list', { name: 'Model role layers' })).toContainText('think.deep');
    await expect(layers.getByRole('status', { name: 'Resolves to' })).toContainText('think.deep');
    await expect(layers.getByRole('status', { name: 'Resolves to' })).toContainText('claude-opus-5-5');

    // the Board, worn by you, pulling a step there: your own layer saves directly
    await layers.getByRole('combobox', { name: 'Position' }).selectOption('position:board');
    await expect(layers.getByRole('combobox', { name: 'Worn by' })).toHaveValue('you');
    const pulling = layers.getByRole('combobox', { name: 'Pulling' });
    const step = await pulling.locator('option').nth(1).getAttribute('value');
    await pulling.selectOption(step);
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Do what the task says, then mark it done.');
    const mine = change.getByRole('form', { name: 'Your layer' });
    await mine.getByRole('textbox', { name: 'Your hat\'s prompt' }).fill('Keep every answer to three lines.');
    await mine.getByRole('button', { name: 'Save my hat' }).click();
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Keep every answer to three lines.');
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Hat (You)');

    // away and back: the form shows the hat as saved, and changing only its
    // model role keeps its prompt (HatSave replaces the whole layer). The
    // head answers the layers slowly here, so the form must wait for them.
    await page.route('**/commands', async route => {
      if (/"HatContext"/.test(route.request().postData() || '')) await new Promise(r => setTimeout(r, 1500));
      await route.continue();
    });
    await layers.getByRole('combobox', { name: 'Position' }).selectOption('position:lead');
    await expect(layers.getByRole('combobox', { name: 'Position' })).toHaveValue('position:lead');
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Plan in small steps, and name the biggest risk first.');
    await layers.getByRole('combobox', { name: 'Position' }).selectOption('position:board');
    await expect(mine.getByRole('textbox', { name: 'Your hat\'s prompt' })).toHaveValue('Keep every answer to three lines.');
    await expect(mine.getByRole('button', { name: 'Save my hat' })).toBeEnabled();
    await mine.getByRole('combobox', { name: 'Your hat\'s model role' }).fill('think.deep');
    await mine.getByRole('button', { name: 'Save my hat' }).click();
    await expect(layers.getByRole('list', { name: 'Model role layers' })).toContainText('think.deep');
    await expect(layers.getByRole('list', { name: 'Prompt layers' })).toContainText('Keep every answer to three lines.');
    await expect(layers.getByRole('status', { name: 'Resolves to' })).toContainText('think.deep');

    // who wears what: every position and its wearers
    const wears = page.getByRole('region', { name: 'Who wears what' });
    for (const name of ['board', 'lead', 'reviewer', 'engineer-backend', 'designer']) await expect(wears.getByRole('link', { name, exact: true })).toBeVisible();
    await expect(wears.getByRole('row', { name: /^designer/ })).toContainText('nobody');
  });
});
