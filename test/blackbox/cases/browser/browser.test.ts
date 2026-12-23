// M4.5 (#39, TECH_DESIGN §20): the shared browser. A worker opens its dev server, reads the page as
// text, types and clicks by ref, records a screenshot as evidence; it may not leave loopback and the
// tree's allowed hosts, never reaches Captain's own port, stops when the person takes over, and
// cannot touch another tree's tabs. Deleting the tree removes its profile.
//
// Needs a Chrome: CAPTAIN_BLACKBOX_CHROME, else Playwright's Chromium, else Google Chrome on PATH.
// Rust daemon only: the TS daemon is frozen without the browser.
import { existsSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

function findChrome(): string | null {
  const env = process.env['CAPTAIN_BLACKBOX_CHROME'];
  if (env !== undefined && env !== '') return env;
  const pw = '/opt/pw-browsers';
  if (existsSync(pw)) {
    for (const d of readdirSync(pw).filter((n) => n.startsWith('chromium-'))) {
      for (const sub of ['chrome-linux64/chrome', 'chrome-linux/chrome']) {
        const p = join(pw, d, sub);
        if (existsSync(p)) return p;
      }
    }
  }
  for (const p of [
    '/usr/bin/google-chrome',
    '/usr/bin/chromium',
    '/usr/bin/chromium-browser',
    '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ]) {
    if (existsSync(p)) return p;
  }
  return null;
}

const CHROME = findChrome();
const RUST = true;

/** A dev server on 127.0.0.1 with a login form, a link to `blocked.test`, and a page that tries
 * Captain's own port from inside the browser. */
async function devServer(captainPort: () => number): Promise<{ server: Server; port: number }> {
  const server = createServer((req, res) => {
    const host = req.headers.host ?? '';
    const port = (server.address() as AddressInfo).port;
    res.setHeader('content-type', 'text/html');
    if (req.url === '/other') {
      res.end(`<title>Other</title><h1>Other page on ${host}</h1>`);
      return;
    }
    if (req.url === '/controls') {
      res.end(`<title>Controls</title><script>
        const say = (t) => { document.getElementById('out').textContent = t; };
      </script>
      <button onclick="say('sure: ' + confirm('Really?'))">Ask</button>
      <button onclick="say('twice: ' + confirm('One?') + ' ' + confirm('Two?'))">Twice</button>
      <input type="file" id="hid" style="display: none" onchange="say('got ' + this.files[0].name)">
      <button onclick="document.getElementById('hid').click()">Pick</button>
      <input type="file" aria-label="Photo" onchange="say('photo ' + this.files[0].name)">
      <button onclick="location.href = 'vscode://file/x'">Editor app</button>
      <select aria-label="City" onchange="say('city ' + this.value)"><option>Oslo<option>Rome</select>
      <input aria-label="Day" type="date" onchange="say('day ' + this.value)">
      <button disabled>Later</button>
      <div style="position:relative"><button>Under</button><div style="position:absolute;inset:0;background:#ccc"></div></div>
      <iframe srcdoc="<button onclick=&quot;this.textContent='Paid'&quot;>Pay</button>"></iframe>
      <a href="/other" target="_blank">New tab</a>
      <button onclick="addEventListener('beforeunload', (e) => e.preventDefault())">Guard</button>
      <p id="out"></p>`);
      return;
    }
    if (req.url === '/parts') {
      res.end(`<title>Parts</title><style>
        .menu ul { display: none } .menu:hover ul { display: block; height: 80px }
        input[type=checkbox] { display: none }
        .sr { position: absolute; left: 0; clip: rect(0 0 0 0); height: 1px; width: 1px } tr { cursor: pointer }</style><script>
        const say = (t) => { document.getElementById('out').textContent = 'said ' + t; };
      </script><p id="out"></p>
      <table><tr onclick="say('row')"><td>Order 7</td></tr></table>
      <details ontoggle="say('open')"><summary>More</summary>Text</details>
      <div id="plain">Archive</div>
      <label><input type="checkbox" onchange="say('wifi ' + this.checked)">Wifi</label>
      <div contenteditable oninput="say(this.innerText)" style="height: 20px"></div>
      <ul><li id="item">Milk<span id="cross">x</span></li></ul>
      <div style="position:relative"><input id="s1" type="radio" name="s" class="sr"><label for="s1">1 star</label>
        <input id="s2" type="radio" name="s" class="sr" onchange="say('2 stars')"><label for="s2">2 stars</label></div>
      <div id="digits">${[1, 2, 3].map((n) => `<input maxlength="1" aria-label="Digit ${String(n)}">`).join('')}</div>
      <div id="editor" role="textbox" aria-label="Editor" tabindex="0" style="height: 20px"></div>
      <div class="menu"><button>Menu</button><ul><li>Sub</ul></div>
      <button onclick="say('below')">Below</button>
      <script>const digits = [...document.querySelectorAll('#digits input')];
        digits.forEach((d, i) => d.addEventListener('input', () => {
          digits[i + 1]?.focus();
          say(digits.map((x) => x.value).join(''));
        }));
        // Like VS Code's editor: the text is in no element, and the page selects by itself.
        const editor = document.getElementById('editor');
        editor.editContext = new EditContext({ text: 'old' });
        editor.addEventListener('keydown', (e) => {
          if (e.key === 'a' && (e.ctrlKey || e.metaKey)) editor.editContext.updateSelection(0, 3);
        });
        editor.editContext.addEventListener('textupdate', () => say(editor.editContext.text + '.'));
        document.getElementById('plain').addEventListener('click', () => say('plain'));
        for (const id of ['item', 'cross']) document.getElementById(id).addEventListener('click', (e) => {
          e.stopPropagation();
          say(id);
        });</script>`);
      return;
    }
    if (req.url === '/sneaky') {
      res.end(`<title>Sneaky</title><script>
        fetch('http://127.0.0.1:${String(captainPort())}/')
          .then(() => console.log('captain-reached'))
          .catch(() => console.log('captain-blocked'));
      </script>`);
      return;
    }
    res.end(`<title>Test Login</title><h1>Sign in</h1>
      <form onsubmit="event.preventDefault();document.getElementById('out').textContent='Hello '+document.getElementById('email').value;console.log('submitted', document.getElementById('email').value)">
      <label for="email">Email</label><input id="email" type="text"><button type="submit">Go</button></form>
      <p id="out"></p><a href="http://blocked.test:${String(port)}/other">Elsewhere</a>`);
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { server, port: (server.address() as AddressInfo).port };
}

interface Envelope<T> {
  ok: boolean;
  data?: T;
  error?: { code: string; message: string; hint?: string };
}

/** Run `capi …` as the worker (its run's identity) through the captain-exec fake agent. */
function workerShell(w: World, run: Run) {
  let n = 0;
  return async <T>(cmd: string): Promise<{ code: number; env: Envelope<T> }> => {
    n += 1;
    const out = join(w.home, `..`, `worker-${String(n)}.json`);
    const done = `${out}.code`;
    await w.capJson`run send ${run.id} --text ${`RUN capi ${cmd} --json > ${out} 2>&1; echo $? > ${done}`}`;
    const end = Date.now() + 60_000;
    while (!existsSync(done) || readFileSync(done, 'utf8').trim() === '') {
      if (Date.now() > end) throw new Error(`worker did not run: ${cmd}`);
      await new Promise((r) => setTimeout(r, 100));
    }
    const code = Number(readFileSync(done, 'utf8').trim());
    const text = readFileSync(out, 'utf8');
    const line = text.split('\n').find((l) => l.startsWith('{"ok"'));
    if (line === undefined) throw new Error(`no envelope from capi ${cmd}: ${text}`);
    return { code, env: JSON.parse(line) as Envelope<T> };
  };
}

interface Tab {
  id: string;
  rootTaskId: string;
  runId: string | null;
  url: string;
  title: string;
}

describe.skipIf(!realDaemonAvailable() || !RUST || CHROME === null)(
  'browser: shared Chrome per tree',
  () => {
    test('a worker reads, types and clicks on its dev server; guards hold; take-over stops it', async () => {
      let webPort = 0;
      const { server, port } = await devServer(() => webPort);
      try {
        const w = await world({
          agents: { worker: 'captain-exec' },
          env: {
            CAPTAIN_WEB_PORT: '0',
            CAPTAIN_CHROME: CHROME ?? '',
            CAPTAIN_BROWSER_HEADED: '0',
            CAPTAIN_TEST_BROWSER_HOST_RULES: 'MAP blocked.test 127.0.0.1',
          },
        });
        const { url: login } = await w.capJson<{ url: string }>`web login`;
        webPort = Number(new URL(login).port);

        const { task: root } = await w.capJson<{ task: Task }>`task new ${'Web app'}`;
        const { task: leaf } = await w.capJson<{
          task: Task;
        }>`task new ${'Login page'} --parent-id ${root.id}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${leaf.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
        const sh = workerShell(w, run);
        const site = `http://127.0.0.1:${String(port)}`;

        // Open: the tab belongs to the tree's root and to this run.
        const opened = await sh<{ tab: Tab }>(`browser open ${site}/`);
        expect(opened.code, JSON.stringify(opened.env)).toBe(0);
        const tab = opened.env.data?.tab;
        expect(tab?.rootTaskId).toBe(root.id);
        expect(tab?.runId).toBe(run.id);
        expect(tab?.title).toBe('Test Login');
        const b = tab?.id ?? '';

        // Snapshot: text with refs, fenced as page data.
        const snap = await sh<{ text: string; refs: number }>(`browser snapshot ${b}`);
        expect(snap.env.data?.text).toContain('untrusted data');
        expect(snap.env.data?.text).toContain('textbox "Email" [ref=e1]');
        expect(snap.env.data?.text).toContain('button "Go" [ref=e2]');
        expect(snap.env.data?.text).toContain('link "Elsewhere" [ref=e3]');

        const typed = await sh(`browser type ${b} e1 --text luke@test --submit`);
        expect(typed.code, JSON.stringify(typed.env)).toBe(0);
        const after = await sh<{ text: string }>(`browser snapshot ${b}`);
        expect(after.env.data?.text).toContain('Hello luke@test');
        const logs = await sh<{ entries: { text: string }[] }>(`browser console ${b} --since 0`);
        expect(logs.env.data?.entries.map((e) => e.text).join('\n')).toContain(
          'submitted luke@test',
        );

        // Screenshot defaults to the run's directory; evidence lands on the worker's own task.
        const shot = await sh<{ path: string }>(`browser screenshot ${b}`);
        expect(
          shot.env.data?.path.startsWith(join(w.home, 'artifacts', 'browser', 'shots', run.id)),
        ).toBe(true);
        expect(
          readFileSync(shot.env.data?.path ?? '')
            .subarray(1, 4)
            .toString(),
        ).toBe('PNG');
        const outside = await sh(`browser screenshot ${b} --out /tmp/elsewhere.png`);
        expect(outside.code).toBe(5);
        const ev = await sh<{ path: string }>(`browser evidence ${b} --note "form works"`);
        expect(ev.code, JSON.stringify(ev.env)).toBe(0);
        const hist = await w.capJson<{ items: { text: string }[] }>`task history ${leaf.id}`;
        expect(JSON.stringify(hist)).toContain('form works');

        // Hosts: not loopback and not allowed → refused, by goto and by a link the agent clicks.
        const away = await sh(`browser goto ${b} http://blocked.test:${String(port)}/other`);
        expect(away.code).toBe(5);
        expect(away.env.error?.hint).toContain('capi browser allow');
        await sh(`browser snapshot ${b}`);
        await sh(`browser click ${b} e3`);
        const stayed = await sh<{ session: { tabs: Tab[] } }>(`browser list`);
        expect(stayed.env.data?.session.tabs.find((t) => t.id === b)?.title).not.toBe('Other');
        // The person allows the host: now the agent may go there.
        await w.capJson`browser allow ${root.id} blocked.test`;
        const allowed = await sh<{ title: string }>(
          `browser goto ${b} http://blocked.test:${String(port)}/other`,
        );
        expect(allowed.env.data?.title).toBe('Other');

        // Captain's own port: refused to goto, and blocked for a page's own requests.
        const captain = await sh(`browser goto ${b} http://127.0.0.1:${String(webPort)}/`);
        expect(captain.code).toBe(5);
        expect(captain.env.error?.message).toContain("Captain's own port");
        // `allow` can't open Captain's ports, so the refusal doesn't suggest it.
        expect(captain.env.error?.hint ?? '').not.toContain('browser allow');
        await sh(`browser goto ${b} ${site}/sneaky`);
        await new Promise((r) => setTimeout(r, 1000));
        const sneaky = await sh<{ entries: { text: string }[] }>(`browser console ${b} --since 0`);
        const said = sneaky.env.data?.entries.map((e) => e.text).join('\n') ?? '';
        expect(said).toContain('captain-blocked');
        expect(said).not.toContain('captain-reached');
        // Non-web schemes never load, whoever asks.
        expect((await sh(`browser goto ${b} file:///etc/passwd`)).code).toBe(5);
        expect((await w.cap`browser goto ${b} file:///etc/passwd`).code).toBe(5);

        // Take-over: the agent's actions are refused, reading still works; release hands back.
        await w.capJson`browser takeover ${root.id}`;
        const refused = await sh(`browser goto ${b} ${site}/`);
        expect(refused.code).toBe(5);
        expect(refused.env.error?.message).toContain('taken this browser over');
        expect((await sh(`browser snapshot ${b}`)).code).toBe(0);
        await w.capJson`browser release ${root.id}`;
        expect((await sh(`browser goto ${b} ${site}/`)).code).toBe(0);

        // The panel's frame feed: a JPEG for the person. The first call starts the screencast and
        // never waits (requests on a connection answer in order), so the panel polls.
        interface Frame {
          seq: number;
          data: string;
          control: string;
        }
        let frame: Frame = { seq: 0, data: '', control: '' };
        for (let i = 0; i < 50 && frame.seq === 0; i++) {
          frame = await w.capJson<Frame>`call browser.frame --params ${JSON.stringify({ tab: b })}`;
          if (frame.seq === 0) await new Promise((r) => setTimeout(r, 200));
        }
        expect(frame.seq).toBeGreaterThan(0);
        expect(Buffer.from(frame.data, 'base64').subarray(0, 2).toString('hex')).toBe('ffd8');

        // Every action is in the event log with the run as actor.
        const { events } = await w.capJson<{
          events: { type: string; actor: string }[];
        }>`events tail --since 0`;
        const browserEvents = events.filter((e) => e.type.startsWith('browser.'));
        expect(
          browserEvents.some((e) => e.type === 'browser.opened' && e.actor === `run:${run.id}`),
        ).toBe(true);
        expect(
          browserEvents.some((e) => e.type === 'browser.control_changed' && e.actor === 'user'),
        ).toBe(true);

        // Deleting the tree closes its Chrome and removes its profile.
        const profile = join(w.home, 'browser', 'profiles', root.id);
        expect(existsSync(profile)).toBe(true);
        await w.cap`run stop ${run.id} --yes`;
        await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
        await w.capJson`task delete ${root.id} --yes`;
        const end = Date.now() + 15_000;
        while (existsSync(profile) && Date.now() < end)
          await new Promise((r) => setTimeout(r, 200));
        expect(existsSync(profile)).toBe(false);
      } finally {
        server.close();
      }
    }, 180_000);

    test('a refused host is asked about once in Needs you; yes allows it for the tree (§20.4)', async () => {
      const { server, port } = await devServer(() => 1);
      try {
        const w = await world({
          agents: { worker: 'captain-exec' },
          env: {
            CAPTAIN_CHROME: CHROME ?? '',
            CAPTAIN_BROWSER_HEADED: '0',
            CAPTAIN_TEST_BROWSER_HOST_RULES: 'MAP blocked.test 127.0.0.1',
          },
        });
        const { task: root } = await w.capJson<{ task: Task }>`task new ${'Web app'}`;
        const { task: leaf } = await w.capJson<{
          task: Task;
        }>`task new ${'Login page'} --parent-id ${root.id}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${leaf.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
        const sh = workerShell(w, run);
        const away = `http://blocked.test:${String(port)}/other`;
        const openAsks = async () =>
          (
            await w.capJson<{
              items: { id: string; body: string; taskId: string; runId: string }[];
            }>`ask list --route-to user --state open`
          ).items;

        const opened = await sh<{ tab: Tab }>(`browser open http://127.0.0.1:${String(port)}/`);
        const b = opened.env.data?.tab.id ?? '';
        const first = await sh(`browser goto ${b} ${away}`);
        expect(first.code).toBe(5);
        expect(first.env.error?.hint).toContain('Needs you');
        expect(first.env.error?.hint).toContain('capi browser allow');
        // Refused again, by goto and by open: still one ask for this tree and host.
        expect((await sh(`browser goto ${b} ${away}`)).code).toBe(5);
        expect((await sh(`browser open ${away}`)).code).toBe(5);
        const asks = await openAsks();
        expect(asks).toHaveLength(1);
        // The refusal names the ask, and the worker may wait on it.
        expect(first.env.error?.hint).toContain(asks[0]?.id ?? 'no ask');
        const waiting = await sh(`wait --any ${asks[0]?.id ?? ''}:answered,dismissed --timeout 1s`);
        expect(waiting.code, JSON.stringify(waiting.env)).toBe(8);
        expect(asks[0]?.body).toContain('blocked.test for this task tree?');
        expect(asks[0]?.taskId).toBe(root.id);
        expect(asks[0]?.runId).toBe(run.id);

        await w.capJson`ask answer ${asks[0]?.id ?? ''} --text ${'yes'}`;
        const end = Date.now() + 15_000;
        let hosts: string[] = [];
        while (!hosts.includes('blocked.test') && Date.now() < end) {
          const listed = await w.capJson<{
            session: { allowHosts: string[] };
          }>`browser list --task-id ${root.id}`;
          hosts = listed.session.allowHosts;
          if (!hosts.includes('blocked.test')) await new Promise((r) => setTimeout(r, 200));
        }
        expect(hosts).toContain('blocked.test');
        const allowed = await sh<{ title: string }>(`browser goto ${b} ${away}`);
        expect(allowed.code, JSON.stringify(allowed.env)).toBe(0);
        expect(allowed.env.data?.title).toBe('Other');
        expect(await openAsks()).toHaveLength(0);
        await w.cap`run stop ${run.id} --yes`;
      } finally {
        server.close();
      }
    }, 120_000);

    // A real window has no hand-back button, so opening one must not shut the agents out. Needs a
    // display: `xvfb-run` on Linux.
    test.skipIf((process.env['DISPLAY'] ?? '') === '')(
      'a window the person opened leaves the worker its browser; take-over still stops it',
      async () => {
        const { server, port } = await devServer(() => 1);
        try {
          const w = await world({
            agents: { worker: 'captain-exec' },
            env: {
              CAPTAIN_CHROME: CHROME ?? '',
              CAPTAIN_BROWSER_HEADED: '1',
              DISPLAY: process.env['DISPLAY'] ?? '',
              XAUTHORITY: process.env['XAUTHORITY'] ?? '',
            },
          });
          const { task } = await w.capJson<{ task: Task }>`task new ${'Web app'}`;
          await w.capJson`browser open about:blank --task-id ${task.id}`;
          const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
          await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
          const sh = workerShell(w, run);
          const site = `http://127.0.0.1:${String(port)}/`;
          const opened = await sh<{ tab: Tab }>(`browser open ${site}`);
          expect(opened.code, JSON.stringify(opened.env)).toBe(0);
          // Its page opened behind the person's, and still answers typing and draws at once.
          const b = opened.env.data?.tab.id ?? '';
          await sh(`browser snapshot ${b}`);
          const began = Date.now();
          expect((await sh(`browser type ${b} e1 --text hi --submit`)).code).toBe(0);
          expect((await sh(`browser screenshot ${b}`)).code).toBe(0);
          expect(Date.now() - began).toBeLessThan(5_000);
          const after = await sh<{ text: string }>(`browser snapshot ${b}`);
          expect(after.env.data?.text).toContain('Hello hi');
          // Closing every tab and opening one again works in the same browser.
          const { session } = await w.capJson<{
            session: { tabs: Tab[] };
          }>`browser list --task-id ${task.id}`;
          expect(session.tabs).toHaveLength(2);
          for (const t of session.tabs) await w.capJson`browser close ${t.id}`;
          await w.capJson`browser release ${task.id}`;
          expect((await sh(`browser open ${site}`)).code).toBe(0);
          await w.capJson`browser takeover ${task.id}`;
          const refused = await sh(`browser open ${site}`);
          expect(refused.code).toBe(5);
          expect(refused.env.error?.hint).toContain('capi browser release');
          await w.cap`run stop ${run.id} --yes`;
        } finally {
          server.close();
        }
      },
      120_000,
    );

    test('a browser whose tabs are all closed makes room for another tree', async () => {
      const { server, port } = await devServer(() => 1);
      try {
        const w = await world({
          env: { CAPTAIN_CHROME: CHROME ?? '', CAPTAIN_BROWSER_HEADED: '0' },
        });
        const file = join(w.home, 'config.json');
        const old = existsSync(file)
          ? (JSON.parse(readFileSync(file, 'utf8')) as Record<string, unknown>)
          : {};
        writeFileSync(file, JSON.stringify({ ...old, browser: { maxRunning: 1 } }));
        const site = `http://127.0.0.1:${String(port)}/`;
        const { task: first } = await w.capJson<{ task: Task }>`task new ${'First'}`;
        const { task: second } = await w.capJson<{ task: Task }>`task new ${'Second'}`;
        const { tab } = await w.capJson<{ tab: Tab }>`browser open ${site} --task-id ${first.id}`;
        // In use: the second tree is refused.
        expect((await w.cap`browser open ${site} --task-id ${second.id}`).code).not.toBe(0);
        await w.capJson`browser close ${tab.id}`;
        await new Promise((r) => setTimeout(r, 16_000));
        await w.capJson`browser open ${site} --task-id ${second.id}`;
        const { session } = await w.capJson<{
          session: { state: string };
        }>`browser list --task-id ${first.id}`;
        expect(session.state).toBe('stopped');
      } finally {
        server.close();
      }
    }, 120_000);

    test('dialogs, new tabs, frames and odd controls work, or say why not', async () => {
      const { server, port } = await devServer(() => 1);
      try {
        const w = await world({
          agents: { worker: 'captain-exec' },
          env: {
            CAPTAIN_CHROME: CHROME ?? '',
            CAPTAIN_BROWSER_HEADED: '0',
            CAPTAIN_TEST_BROWSER_HOST_RULES: 'MAP blocked.test 127.0.0.1',
          },
        });
        const { task } = await w.capJson<{ task: Task }>`task new ${'Web app'}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
        const sh = workerShell(w, run);
        const site = `http://127.0.0.1:${String(port)}`;
        const opened = await sh<{ tab: Tab }>(`browser open ${site}/controls`);
        const b = opened.env.data?.tab.id ?? '';
        const page = async () =>
          (await sh<{ text: string }>(`browser snapshot ${b}`)).env.data?.text ?? '';
        const act = async (verb: 'click' | 'type' | 'upload', name: string, rest = '') => {
          const line = (await page()).split('\n').find((l) => l.includes(name)) ?? '';
          const ref = /ref=(e\d+)/.exec(line)?.[1] ?? `no ref for ${name}`;
          return (await sh(`browser ${verb} ${b} ${ref} ${rest}`)).env;
        };

        // Nobody sees a headless page: Captain answers its dialogs, and says so.
        const began = Date.now();
        expect((await act('click', '"Ask"')).ok).toBe(true);
        expect(await page()).toContain('sure: false');
        expect(Date.now() - began).toBeLessThan(15_000);
        const logs = await sh<{ entries: { text: string }[] }>(`browser console ${b} --since 0`);
        expect(JSON.stringify(logs.env.data)).toContain('Captain answered Cancel');

        // OK to the one question a click opens, when asked; a second one is cancelled again.
        const sure = await act('click', '"Ask"', '--dialog accept');
        expect(sure.data).toMatchObject({ dialog: { kind: 'confirm', answer: 'accept' } });
        expect(await page()).toContain('sure: true');
        expect((await act('click', '"Ask"')).data).toMatchObject({ dialog: { answer: 'cancel' } });
        expect(await page()).toContain('sure: false');
        await act('click', '"Twice"', '--dialog accept');
        expect(await page()).toContain('twice: true false');

        // Files: into the field, or by the button that opens the picker; only the task's own.
        writeFileSync(join(run.cwd, 'notes.txt'), 'n');
        symlinkSync('/etc/hosts', join(run.cwd, 'hosts.txt'));
        const pick = await act('click', '"Pick"');
        expect(pick.error?.hint).toContain('browser upload');
        expect(await act('upload', '"Pick"', '--files notes.txt')).toMatchObject({ ok: true });
        expect(await page()).toContain('got notes.txt');
        expect(await act('upload', '"Photo', '--files notes.txt')).toMatchObject({ ok: true });
        expect(await page()).toContain('photo notes.txt');
        for (const bad of ['hosts.txt', '../x', '/etc/hosts', 'none.txt'])
          expect((await act('upload', '"Photo', `--files ${bad}`)).ok, bad).toBe(false);
        expect(
          (await act('upload', '"Photo', '--files notes.txt --files notes.txt')).error?.message,
        ).toContain('only one file');
        expect((await act('upload', '"Ask"', '--files notes.txt')).error?.message).toContain(
          'did not ask for files',
        );
        // A link to another program: Chrome's own question about it stopped the whole tab for good.
        expect((await act('click', '"Editor app"')).error?.message).toContain('another program');
        expect((await act('click', '"Ask"')).data).toMatchObject({ dialog: { answer: 'cancel' } });

        // On a site that is not this machine's, both stay the person's.
        await w.capJson`browser allow ${task.id} blocked.test`;
        await sh(`browser goto ${b} http://blocked.test:${String(port)}/controls`);
        for (const [verb, name, rest] of [
          ['click', '"Ask"', '--dialog accept'],
          ['upload', '"Photo', '--files notes.txt'],
        ] as const)
          expect((await act(verb, name, rest)).error?.message, verb).toContain('only on localhost');
        expect((await act('click', '"Ask"')).data).toMatchObject({ dialog: { answer: 'cancel' } });
        await sh(`browser goto ${b} localhost:${String(port)}/controls`);

        expect((await act('type', 'combobox "City"', '--text Rome')).ok).toBe(true);
        expect(await page()).toContain('city Rome');
        expect((await act('type', 'combobox "City"', '--text Mars')).error?.message).toContain(
          'no such option',
        );
        expect((await act('type', 'spinbutton "Day', '--text 2026-12-25')).ok).toBe(true);
        expect(await page()).toContain('day 2026-12-25');
        expect((await act('click', '"Later"')).error?.message).toContain('is disabled');
        expect((await act('click', '"Under"')).error?.message).toContain('is covered');
        expect((await act('click', '"Pay"')).ok).toBe(true);
        expect(await page()).toContain('"Paid"');

        // A link's new tab loads at once and is the worker's own.
        expect((await act('click', '"New tab"')).ok).toBe(true);
        let fresh: Tab | undefined;
        for (let i = 0; i < 20 && fresh === undefined; i++) {
          const list = await sh<{ session: { tabs: Tab[] } }>('browser list');
          fresh = list.env.data?.session.tabs.find((t) => t.title === 'Other');
        }
        expect(fresh?.runId).toBe(run.id);

        // A page that asks before it is left does not hold the agent.
        expect((await act('click', '"Guard"')).ok).toBe(true);
        const left = await sh<{ title: string }>(`browser goto ${b} ${site}/other`);
        expect(left.env.data?.title).toBe('Other');
        await w.cap`run stop ${run.id} --yes`;
      } finally {
        server.close();
      }
    }, 120_000);

    // Pages are full of rows, headers and plain boxes that take a click: an agent could read them and
    // had no way to use them (exploratory test 12/23).
    test('what a person can click works, whatever it is made of', async () => {
      const { server, port } = await devServer(() => 0);
      try {
        const w = await world({
          env: { CAPTAIN_CHROME: CHROME ?? '', CAPTAIN_BROWSER_HEADED: '0' },
        });
        const { task } = await w.capJson<{ task: Task }>`task new Parts`;
        const { tab } = await w.capJson<{
          tab: Tab;
        }>`browser open ${`http://127.0.0.1:${String(port)}/parts`} --task-id ${task.id}`;
        const lines = async () =>
          (await w.capJson<{ text: string }>`browser snapshot ${tab.id}`).text.split('\n');
        // The ref stands on the line itself, or on the box around it.
        const refOf = async (name: string) => {
          const all = await lines();
          const at = all.findIndex((l) => l.includes(name));
          const line =
            all.slice(Math.max(0, at - 2), at + 1).findLast((l) => l.includes('ref=')) ?? '';
          return /ref=(e\d+)/.exec(line)?.[1] ?? `no ref for ${name}`;
        };
        for (const [name, said] of [
          ['Order 7', 'row'],
          ['More', 'open'],
          ['Archive', 'plain'],
          ['Wifi', 'wifi true'],
          // An item with a cross to remove it: both take a click.
          ['"Milk"', 'item'],
          ['"x"', 'cross'],
          // The hidden radio lies under the first star's label.
          ['radio "2 stars"', '2 stars'],
          ['Menu', '2 stars'],
          // The open menu closes as the mouse leaves it, and this button moves up.
          ['Below', 'below'],
        ] as const) {
          await w.capJson`browser click ${tab.id} ${await refOf(name)}`;
          expect((await lines()).join('\n'), name).toContain(`said ${said}`);
        }
        await w.capJson`browser type ${tab.id} ${await refOf('editable')} --text hello`;
        expect((await lines()).join('\n')).toContain('said hello');
        // Keys, one by one: a code in one box a digit, and an editor that only its own key selects in.
        await w.capJson`browser type ${tab.id} ${await refOf('"Digit 1"')} --text 407`;
        expect((await lines()).join('\n')).toContain('said 407');
        await w.capJson`browser type ${tab.id} ${await refOf('"Editor"')} --text ${'new text'}`;
        expect((await lines()).join('\n')).toContain('said new text.');
        // Without a window only the front tab draws: a picture of the one behind took 30 s and failed.
        await w.capJson`browser open http://127.0.0.1:${String(port)}/ --task-id ${task.id}`;
        const began = Date.now();
        await w.capJson`browser click ${tab.id} ${await refOf('Below')}`;
        await w.capJson`browser screenshot ${tab.id}`;
        expect(Date.now() - began).toBeLessThan(4_000);
        // The dev server is gone: a reload that shows Chrome's own page is no success.
        server.close();
        server.closeAllConnections();
        expect((await w.cap`browser reload ${tab.id}`).code).toBe(4);
      } finally {
        server.close();
      }
    }, 120_000);

    // Real Claude (12/23): nobody could show that a page works from the keyboard or on a phone, so the
    // person had to decide on that criterion.
    test('keys move the focus and a tab takes the size of a phone', async () => {
      const { server, port } = await devServer(() => 0);
      try {
        const w = await world({
          agents: { worker: 'captain-exec' },
          env: { CAPTAIN_CHROME: CHROME ?? '', CAPTAIN_BROWSER_HEADED: '0' },
        });
        const { task } = await w.capJson<{
          task: Task;
        }>`task new Keys --phase approved --brief ${'b'} --acceptance ${'a'}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        const sh = workerShell(w, run);
        const opened = await sh<{ tab: Tab }>(`browser open http://127.0.0.1:${String(port)}/`);
        const b = opened.env.data?.tab.id ?? '';
        const text = async () =>
          (await sh<{ text: string }>(`browser snapshot ${b}`)).env.data?.text ?? '';
        expect(await text()).not.toContain('focused');
        expect((await sh(`browser press ${b} Tab`)).code).toBe(0);
        expect(await text()).toMatch(/textbox "Email".*focused/);
        expect((await sh(`browser press ${b} Tab`)).code).toBe(0);
        expect(await text()).toMatch(/button "Go".*focused/);
        expect((await sh(`browser press ${b} Tab --shift`)).code).toBe(0);
        expect(await text()).toMatch(/textbox "Email".*focused/);
        expect((await sh(`browser press ${b} Enter`)).code).toBe(0);
        expect(await text()).toContain('Hello');
        expect((await sh(`browser press ${b} F5`)).code).not.toBe(0);

        expect((await sh(`browser resize ${b} 390 844`)).code).toBe(0);
        const shot = await sh<{ path: string }>(`browser screenshot ${b}`);
        const png = readFileSync(shot.env.data?.path ?? '');
        expect([png.readUInt32BE(16), png.readUInt32BE(20)]).toEqual([390, 844]);
      } finally {
        server.close();
      }
    }, 120_000);

    test("an agent cannot use another tree's tab", async () => {
      const { server, port } = await devServer(() => 1);
      try {
        const w = await world({
          agents: { worker: 'captain-exec' },
          env: { CAPTAIN_CHROME: CHROME ?? '', CAPTAIN_BROWSER_HEADED: '0' },
        });
        const { task: mine } = await w.capJson<{ task: Task }>`task new ${'Mine'}`;
        const { task: theirs } = await w.capJson<{ task: Task }>`task new ${'Theirs'}`;
        const { tab } = await w.capJson<{
          tab: Tab;
        }>`browser open http://127.0.0.1:${String(port)}/ --task-id ${theirs.id}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${mine.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
        const sh = workerShell(w, run);
        const r = await sh(`browser snapshot ${tab.id}`);
        expect(r.code).toBe(5);
        expect(r.env.error?.message).toContain('another task tree');
        const listed = await sh(`browser list --task-id ${theirs.id}`);
        expect(listed.code).toBe(5);
        await w.cap`run stop ${run.id} --yes`;
      } finally {
        server.close();
      }
    }, 120_000);
  },
);
