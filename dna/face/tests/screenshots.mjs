// Screenshots of every view of the face over the toy org (`toy-org.mjs`),
// at desktop and phone width, into a directory outside the repository for
// a person to review:
//
//   node tests/screenshots.mjs [<dir>]
//
// It takes the environment `npm test` does (HALE_BIN, HALE_API_BIN,
// HALE_FACE_KNOWLEDGE_BIN, HALE_DNA_MEMORY_DSN_OWNER) and builds and runs
// the same fixture through `run.mjs`. Without <dir> it makes one under the
// system's temporary directory. It prints the PNGs' paths, and lists them
// in <dir>/index.txt with the views not shot yet.
import { mkdtempSync, readFileSync, realpathSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const face = fileURLToPath(new URL('../', import.meta.url));
const repo = realpathSync(path.resolve(face, '../..'));
const dir = path.resolve(process.argv[2] || mkdtempSync(path.join(os.tmpdir(), 'hale-face-shots.')));
const real = p => { try { return realpathSync(p); } catch { return path.resolve(p); } };
if ((real(dir) + path.sep).startsWith(repo + path.sep)) {
  console.error(`screenshots go outside the repository, not to ${dir}`);
  process.exit(2);
}
const run = spawnSync(process.execPath, [path.join(face, 'tests/run.mjs')], {
  cwd: face, stdio: 'inherit',
  env: { ...process.env, HALE_FACE_SHOTS_DIR: dir, HALE_FACE_PLAYWRIGHT_CONFIG: 'tests/screenshots.config.mjs' },
});
if (run.status !== 0) process.exit(run.status ?? 1);
console.log(`SCREENSHOTS ${dir}`);
process.stdout.write(readFileSync(path.join(dir, 'index.txt'), 'utf8'));
