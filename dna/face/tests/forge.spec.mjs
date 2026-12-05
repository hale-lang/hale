import { test, expect } from './harness.mjs';

// What a task's steps made in the forge (GH #2274 §5): a PR, an issue, a
// tag or a doc, linked to the task by whoever wears the step's hat
// (`TaskLink`, which the forge tooling calls), shown on the card as a chip
// that opens the forge, and in the task's inspector with the position's
// forge user it was made as. Through the composed head.
test.describe('forge links', () => {
  test.skip(!process.env.HALE_FACE_KNOWLEDGE_BIN || !process.env.HALE_NATIVE_COMMAND_API, 'links are the composed head\'s, in memory: HALE_FACE_KNOWLEDGE_BIN and HALE_NATIVE_COMMAND_API');
  test.use({ knowledge: true, composed: true, seats: ['board', 'eng'] });

  test('a linked PR is a chip on its card that opens the forge', async ({ page, service }) => {
    await page.goto(service.url('board'));
    const replies = await page.evaluate(async path => {
      const call = async (name, payload) => (await fetch(path + '/commands', { method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-Hale-Command': '1' }, body: JSON.stringify({ call: name, payload }) })).json();
      const opened = await call('TaskOpen', { request_id: 'forge-1', outcome: 'Fix the login redirect', position: 'position:eng', definition: 'one-off', repo: 'web' });
      return [opened, await call('TaskTake', { task_id: opened.task_id }),
        await call('TaskLink', { task_id: opened.task_id, kind: 'pr', ref: 'web#7', url: 'https://forge.example/acme/web/pulls/7', step: -1 }),
        await call('TaskLink', { task_id: opened.task_id, kind: 'wiki', ref: 'x', url: 'https://forge.example/x', step: -1 })];
    }, service.apiPath);
    expect(replies[2].ok, JSON.stringify(replies[2])).toBe(true);
    expect(replies[2].line).toBe('hale-task: ' + replies[0].task_id);
    expect(replies[3].ok).toBe(false);
    await page.reload();
    const card = page.getByRole('listitem', { name: 'Doing' }).getByRole('article', { name: 'Fix the login redirect' });
    const chip = card.getByRole('link', { name: 'PR web#7' });
    await expect(chip).toHaveAttribute('href', 'https://forge.example/acme/web/pulls/7');
    await expect(chip).toHaveAttribute('target', '_blank');
    await card.locator('a.title').click();
    const inspector = page.getByRole('complementary', { name: 'Inspector' });
    await expect(inspector).toContainText('in the forge');
    await expect(inspector).toContainText(/Do it · made as \S+, worn by You/);
  });
});
