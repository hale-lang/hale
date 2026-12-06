import { test as base, expect } from '@playwright/test';
import { mkdtemp, readFile, rm, mkdir, copyFile, writeFile, rename } from 'node:fs/promises';
import { spawn, execFile, execFileSync } from 'node:child_process';
import { promisify } from 'node:util';
import { createHash } from 'node:crypto';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { isolatedEnvironment, boundedNative, memoryOwner, launchToken, graftEnvironment, ensureHabitat, graft } from './environment.mjs';
import { seatGraph, seatRecord, statePositions, unseatGraph } from './record-seats.mjs';
import { YOU, seatToyOrg } from './toy-org.mjs';
import { recordState, ledgerRows, appendRecordRow } from './record-memory.mjs';
import { freePorts, commandsAnnounced } from './command-wire.mjs';

// An organization fixture's ownership (GH #1123): acme holds the
// organization, partner holds support; alice is acme's, bob partner's.
const OWNERSHIP = 'position:org organization:acme\nposition:org/support organization:partner\norganization:acme alice\norganization:partner bob\n';

const execute = promisify(execFile);
const executeNative = (command, args, options, limits) => {
  const bounded = boundedNative(command, args, limits);
  return execute(bounded.command, bounded.args, options);
};
const face = fileURLToPath(new URL('../', import.meta.url));
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
// A TCP relay between the API and memory's Postgres. It is how a test makes
// memory stop answering the API and answer again on the same address — the
// API's head DSN names the relay, never the database directly.
async function memoryRelay(host, port) {
  const sockets = new Set();
  let server, address = 0;
  const open = async () => {
    server = net.createServer(client => {
      const upstream = net.connect(port, host);
      const end = () => { client.destroy(); upstream.destroy(); sockets.delete(client); sockets.delete(upstream); };
      for (const socket of [client, upstream]) { sockets.add(socket); socket.on('error', end); socket.on('close', end); }
      client.pipe(upstream); upstream.pipe(client);
    });
    await new Promise((resolve, reject) => { server.once('error', reject); server.listen(address, '127.0.0.1', resolve); });
    address = server.address().port;
  };
  const close = async () => {
    if (!server) return;
    const closed = new Promise(resolve => server.close(resolve));
    for (const socket of sockets) socket.destroy();
    sockets.clear(); await closed; server = undefined;
  };
  await open();
  return { port: () => address, open, close };
}
// Where the head's DSN points, and the same DSN pointed through a relay.
function headDsn(text) {
  const parts = /^(postgres(?:ql)?:\/\/[^@/\s]+@)([^:/@\s]+):([0-9]+)(\/\S*)$/.exec(text);
  if (!parts) throw new Error('The Knowledge fixture printed no head DSN.');
  return { host: parts[2], port: Number(parts[3]), through: port => `${parts[1]}127.0.0.1:${port}${parts[4]}` };
}
async function stop(child) {
  if (!child?.pid || child.exitCode !== null || child.signalCode) return;
  const closed = new Promise(resolve => child.once('close', resolve));
  child.kill('SIGTERM');
  const timer = setTimeout(() => child.kill('SIGKILL'), 1_000);
  await closed;
  clearTimeout(timer);
}

export const test = base.extend({
  page: async ({ page }, use) => {
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    await use(page);
    expect(errors, 'the face raised no unhandled JavaScript errors').toEqual([]);
  },
  recordCount: [3, { option: true }],
  // Each seeded neighbour's text is 4–8 KB, as a grafted organization's
  // knowledge is (with `recordCount` up to 400): the saturated case.
  saturated: [false, { option: true }],
  organization: [false, { option: true }],
  organizationDrafts: [false, { option: true }],
  definitions: [false, { option: true }],
  knowledge: [false, { option: true }],
  workflows: [false, { option: true }],
  commandSubject: [false, { option: true }],
  commandAdapter: [false, { option: true }],
  // Positions the head's own person holds, so its forwarded commands pass
  // their gates (GH #1104 piece 5); none by default, as a fresh record.
  seats: [[], { option: true }],
  // Positions the chart states that nobody holds.
  vacant: [[], { option: true }],
  // The toy org (`toy-org.mjs`): its chart seated before the head starts,
  // the head's own person mapped to `you`, who holds the Board.
  toyOrg: [false, { option: true }],
  // Record rows stated before the head starts, `[kind, entity, body,
  // author]`, after the chart: what the head reads as already written.
  rows: [[], { option: true }],
  // The composed head (`dna/api/practice_review`, HALE_NATIVE_COMMAND_API)
  // in place of the plain API, so chart changes reach the record's command
  // service: its authority policy grants the signed-in person the Board.
  composed: [false, { option: true }],
  service: async ({ recordCount, saturated, organization, organizationDrafts, definitions, knowledge, workflows, commandSubject, commandAdapter, seats, vacant, composed, toyOrg, rows }, use, testInfo) => {
    const root = await mkdtemp('/tmp/hale-face-browser.');
    const env = isolatedEnvironment();
    if (organizationDrafts) env.HALE_DNA_ORG_DRAFTS = "1";
    env.XDG_CACHE_HOME = path.join(root, '.hale/face-cache');
    const native = workflows ? process.env.HALE_FACE_WORKFLOWS_BIN : knowledge ? process.env.HALE_FACE_KNOWLEDGE_BIN : process.env.HALE_FACE_RECORD_BIN;
    const api = composed ? process.env.HALE_NATIVE_COMMAND_API : commandAdapter ? process.env.HALE_FACE_COMMAND_BIN : definitions ? process.env.HALE_FACE_CATALOG_BIN : process.env.HALE_API_BIN;
    if (commandAdapter) env.HALE_FACE_SCRIPTED_COMMANDS = '1';
    if (!native || !api) throw new Error('Use npm test: it prepares the native Record writer and API paths.');
    // Knowledge lives in memory (GH #985). The fixture program migrates the
    // record with the owner's DSN, projects it the way the spine's tick
    // does, and prints the head's DSN; the API reads with that alone. The
    // owner's DSN goes to the fixture program and to nothing else.
    // An organization fixture's ownership is the graph's (GH #1123), which
    // the API reads from memory too: the Knowledge fixture program projects it.
    // GH #1590: every record is memory's, so every fixture program migrates
    // one with the owner's DSN and the record's schema is dropped at the
    // end; the API reads it with the head's DSN the project keeps.
    const organized = organization === true || organization === 'large';
    const memory = knowledge || organized;
    const memoryNative = knowledge ? native : process.env.HALE_FACE_KNOWLEDGE_BIN;
    const dropNative = memory ? memoryNative : process.env.HALE_FACE_MEMORY_BIN;
    const owner = memoryOwner();
    if (!owner) throw new Error('The record is memory\'s: set HALE_DNA_MEMORY_DSN_OWNER to a Postgres the fixture may migrate a record into.');
    if (memory && !memoryNative) throw new Error('Organization fixtures project the graph with the Knowledge fixture program: supply HALE_FACE_KNOWLEDGE_BIN.');
    if (!dropNative) throw new Error('Use npm test: it builds the memory fixture that drops a record (HALE_FACE_MEMORY_BIN).');
    const fixtureEnv = { ...env, HALE_DNA_MEMORY_DSN_OWNER: owner };
    let child;
    let relay;
    let seeded = false;
    let ownership = OWNERSHIP;
    let dropped = false;
    let log = '';
    let memoryLog = '';
    // Leave no schema or role behind, even when this process is exiting.
    const dropSync = () => {
      if (!seeded || dropped) return;
      dropped = true;
      const bounded = boundedNative(dropNative, [root, 'drop'], { lock: false });
      try { execFileSync(bounded.command, bounded.args, { env: fixtureEnv, timeout: 15_000, stdio: 'ignore' }); } catch { /* exiting: there is no test left to fail */ }
    };
    const exitCleanup = () => {
      if (child?.exitCode === null) child.kill('SIGKILL');
      dropSync();
    };
    process.once('exit', exitCleanup);
    try {
      if (organization === 'generated') {
        // The birth runs under the runner's own cache, not this case's
        // empty one: the graft builds the toolchain's host into its
        // cache on first use, and in the per-case cache that was a cold
        // host build (minutes on a CI runner) inside this one case, for a
        // binary nothing here runs. The API below still reads the case's
        // own cache, and the project's bytes do not depend on which cache
        // the host was built in.
        const birthEnv = { ...env, HALE_DNA_MEMORY_DSN_OWNER: owner };
        if (process.env.XDG_CACHE_HOME) birthEnv.XDG_CACHE_HOME = process.env.XDG_CACHE_HOME;
        else delete birthEnv.XDG_CACHE_HOME;
        const grafting = graftEnvironment(birthEnv);
        ensureHabitat(env.HALE_BIN, birthEnv);
        await executeNative(env.HALE_BIN, graft(root), { env: grafting, timeout: 300_000, maxBuffer: 2_097_152 }, { build: true });
      }
      await executeNative(native, [root, 'seed', String(recordCount), ...(commandSubject ? ['commands'] : []), ...(saturated ? ['saturated'] : [])], { env: fixtureEnv, timeout: saturated ? 300_000 : 30_000 });
      seeded = true;
      if (seats.length) seatRecord(root, env, env.USER, seats);
      if (vacant.length) statePositions(root, env, vacant);
      if (toyOrg) seatToyOrg(root, env);
      for (const [kind, entity, body, author] of rows) appendRecordRow(root, kind, entity, body, author);
      if (composed) {
        const policy = path.join(root, '.hale/authority.json');
        await mkdir(path.dirname(policy), { recursive: true });
        await writeFile(policy, JSON.stringify({ format: 'dna.practice-review-authority/1', application_id: JSON.parse(await readFile(path.join(root, 'fixture.json'), 'utf8')).application,
          grants: [{ mode: 'local', name: toyOrg ? YOU : env.USER, authority: 'board', practice_propose: true, review_verdict: true, recover: true }] }));
        env.HALE_DNA_COMMAND_POLICY = policy;
      }
      const data = JSON.parse(await readFile(path.join(root, 'fixture.json'), 'utf8'));
      // One tick of the spine's projection; the first names the head's DSN.
      const project = async () => {
        const projected = await executeNative(memoryNative, [root, 'project'], { env: fixtureEnv, timeout: 30_000 });
        memoryLog += projected.stderr;
        if (relay) return;
        const head = headDsn(projected.stdout.trim().split('\n').pop());
        relay = await memoryRelay(head.host, head.port);
        env.HALE_DNA_MEMORY_DSN_HEAD = head.through(relay.port());
      };
      if (knowledge) await project();
      const git = async args => (await execute('git', ['-C', root, ...args], { env, timeout: 5_000 })).stdout.trim();
      // What a case holds still: the record's head (memory's, GH #1590)
      // and the project's Git refs, of which there may be none.
      const refs = async () => `record ${recordState(root).head}\n` + await execute('git', ['-C', root, 'show-ref'], { env, timeout: 5_000 })
        .then(r => r.stdout, error => { if (error.code === 1) return ''; throw error; });
      const orgSource = path.join(root, 'dna/org/main.hl');
      let originalOrganization;
      const dependency = path.join(root, 'vendor/dna/assembly.hl');
      let originalDependency;
      if (organization === true || organization === 'large') {
        await mkdir(path.dirname(orgSource), { recursive: true });
        await copyFile(path.join(face, 'tests/organization/main.hl'), orgSource);
        originalOrganization = await readFile(orgSource, 'utf8');
        if (organization === 'large') {
          const members = Array.from({ length: 30 }, (_, i) => `        extra_${String(i).padStart(2, '0')}: Reviewer = Reviewer { };`).join('\n');
          originalOrganization = originalOrganization.replace('        metrics: Metrics', `${members}\n        metrics: Metrics`);
          await writeFile(orgSource, originalOrganization);
        }
        // A DNA project has a manifest at its root, as a graft writes
        // one, and the compiler names a program's files relative to it. In a
        // tree with none it names them relative to the seed (`main.hl`), so
        // the organization's source would not be `dna/org/main.hl`.
        const manifest = path.join(root, 'hale.toml');
        try { await readFile(manifest); } catch { await writeFile(manifest, '[package]\nname = "face-organization"\nversion = "0.0.0"\n'); }
        await git(['add', 'dna/org', 'hale.toml']);
        await git(['commit', '-q', '-m', 'Declare browser organization fixture']);
        data.organizationHead = await git(['rev-parse', 'HEAD']);
        // Domain ownership names intentionally do not equal compiler instance
        // paths. The UI must expose the graph's ownership without inventing
        // their binding (GH #1123).
        seatGraph(root, env, ownership);
        await project();
      } else if (organization === 'generated') {
        originalOrganization = await readFile(orgSource, 'utf8');
        originalDependency = await readFile(dependency, 'utf8');
        await git(['add', '--', '.gitignore', 'hale.toml', 'hale.lock', 'main.hl', 'tests', 'dna']);
        await git(['commit', '-q', '-m', 'Commit generated DNA project']);
        data.organizationHead = await git(['rev-parse', 'HEAD']);
        if (await git(['check-ignore', 'vendor/dna/assembly.hl']) !== 'vendor/dna/assembly.hl') {
          throw new Error('Generated fixture must exercise a gitignored native DNA dependency.');
        }
      }
      let origin;
      for (let attempt = 0; attempt < 3 && !origin; attempt++) {
        // the reads and the head's api binding each take a port of their own
        // (GH #1135), chosen together so they are never the same one
        const [port, commandsPort] = await freePorts(2);
        const candidate = `http://127.0.0.1:${port}`;
        const bounded = boundedNative(api, [root, String(port), path.join(face, 'web')], { lock: false });
        // the head's api binding takes a port of its own (GH #1135)
        child = spawn(bounded.command, bounded.args, {
          env: { ...env, HALE_DNA_COMMANDS_PORT: String(commandsPort) }, cwd: root, stdio: ['ignore', 'pipe', 'pipe'],
        });
        let spawnError;
        child.once('error', error => { spawnError = error; });
        let announced = '';
        const capture = chunk => { log = (log + chunk).slice(-262_144); announced = (announced + chunk).slice(-65_536); };
        child.stdout.on('data', capture);
        child.stderr.on('data', capture);
        const deadline = Date.now() + 10_000;
        while (Date.now() < deadline && child.exitCode === null && !spawnError) {
          try {
            const response = await fetch(`${candidate}/api/hale/v1/applications`, { signal: AbortSignal.timeout(500) });
            const payload = await response.json();
            // A response from another process occupying the released probe
            // port is never accepted as this fixture's readiness.
            // and ready only once this process has said its commands port
            // answers: a head whose transport could not hold it never says so
            if (response.ok && payload.source.record_id === data.application && child.exitCode === null && commandsAnnounced(announced, commandsPort)) {
              origin = candidate;
              break;
            }
          } catch { /* startup has not reached its listener yet */ }
          await delay(25);
        }
        if (!origin) await stop(child);
        if (spawnError) throw spawnError;
      }
      if (!origin) throw new Error(`Owned API failed readiness.\n${log}`);
      const apiPath = `/api/hale/v1/applications/${data.application}`;
      // The local session's launch token (GH #989): the shell opens at the
      // URL the head printed, which sets the session cookie every POST needs.
      const token = await launchToken(root);
      const shell = `${origin}/?token=${token}`;
      await use({
        ...data, origin, apiPath, token, shell,
        // Each mutation projects again, as the spine's next tick would.
        mutate: action => executeNative(native, [root, action], { env: fixtureEnv, timeout: 15_000 }),
        // Memory stops answering the API, and answers again on the same DSN.
        memoryUnreachable: () => { if (!relay) throw new Error('This test did not request Knowledge in memory.'); return relay.close(); },
        memoryReachable: () => { if (!relay) throw new Error('This test did not request Knowledge in memory.'); return relay.open(); },
        changeCatalog: async mode => {
          if (!definitions || !['original', 'updated', 'unavailable', 'invalid'].includes(mode)) {
            throw new Error('This operation requires a catalog fixture and a declared mode.');
          }
          await writeFile(path.join(root, 'catalog-mode'), mode);
        },
        changeCommandMode: async mode => {
          if (!commandAdapter || !['recorded', 'approve_pending', 'adopted', 'activation_refused', 'unavailable', 'malformed', 'forbidden', 'verdict_pending', 'verdict_settled', 'verdict_refused_after_adoption'].includes(mode)) {
            throw new Error('This operation requires the explicitly scripted command adapter fixture.');
          }
          await writeFile(path.join(root, 'command-mode'), mode);
        },
        // GH #1123: what the graph says who owns, replaced — retired edges
        // out, new ones in — and projected, as the spine's next tick does
        changeOwnership: async lines => {
          if (!organized) throw new Error('This test did not request an organization fixture.');
          unseatGraph(root, env, ownership);
          seatGraph(root, env, lines);
          ownership = lines;
          await project();
          return recordState(root).head;
        },
        changeOrganization: async ({ valid = true, commit = true } = {}) => {
          if (!organization) throw new Error('This test did not request an organization fixture.');
          await writeFile(orgSource, valid ? originalOrganization.replace('observed: Int = 0', 'observed: Int = 2') : 'main locus Broken { invalid source\n');
          if (commit) {
            await git(['add', 'dna/org/main.hl']);
            await git(['commit', '-q', '-m', 'Change organization source']);
          }
          return git(['rev-parse', 'HEAD']);
        },
        changeDependency: async mode => {
          if (organization !== 'generated') throw new Error('This test did not request generated dependencies.');
          if (mode === 'missing') await rename(path.join(root, 'vendor/dna'), path.join(root, 'vendor/dna.saved'));
          else if (mode === 'restore-missing') await rename(path.join(root, 'vendor/dna.saved'), path.join(root, 'vendor/dna'));
          else await writeFile(dependency, mode === 'invalid' ? 'locus InvalidDependency { invalid source\n' : originalDependency + (mode === 'comment' ? '\n// Browser fixture changed ignored dependency bytes.\n' : ''));
        },
        projectState: async () => ({
          refs: await refs(), status: await git(['status', '--porcelain']),
          dependency: organization === 'generated' ? await readFile(dependency)
            .then(bytes => createHash('sha256').update(bytes).digest('hex')).catch(() => null) : null,
        }),
        refs, ledger: () => ledgerRows(root),
        url: (view = 'practices', extra = {}) => `${shell}#/${view}?${new URLSearchParams({ app: data.application, ...extra })}`,
      });
    } finally {
      await stop(child);
      await relay?.close();
      let dropFailure;
      if (seeded && !dropped) {
        dropped = true;
        try { memoryLog += (await executeNative(dropNative, [root, 'drop'], { env: fixtureEnv, timeout: 15_000 })).stderr; }
        catch (error) { dropFailure = error; memoryLog += String(error.stderr || error.message); }
      }
      process.removeListener('exit', exitCleanup);
      if (testInfo.status !== testInfo.expectedStatus || dropFailure) {
        await testInfo.attach('api.log', { body: log, contentType: 'text/plain' });
        await testInfo.attach('memory.log', { body: memoryLog, contentType: 'text/plain' });
      }
      await rm(root, { recursive: true, force: true });
      if (dropFailure) throw new Error(`The fixture could not drop its record's memory.\n${memoryLog}`);
    }
  },
});
export { expect };
export const errorBody = (code, message) => ({
  api_version: 'hale.v1', error: { code, message, retryable: code === 'record_unavailable' },
});
