// Protocol 1.84: `browser check` looks at a page at several sizes in one call, so that no
// agent needs a sleep or a helper of its own for it.
import { readFileSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CHROME, workerShell } from '../../browser.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const PIXEL =
  '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40"/></svg>';

/** `/` loads its text late, is long, too wide for a phone, and has a broken picture at its end. */
async function shop(asked: string[]): Promise<{ server: Server; url: string }> {
  const server = createServer((req, res) => {
    asked.push(req.url ?? '');
    if (req.url === '/late') {
      setTimeout(() => res.end('Twelve guitars'), 900);
    } else if (req.url === '/lazy.svg') {
      res.setHeader('content-type', 'image/svg+xml');
      res.end(PIXEL);
    } else if (req.url === '/') {
      res.setHeader('content-type', 'text/html');
      res.end(`<title>Shop</title><body style="margin:0"><h1 id="h">Loading</h1>
        <div style="width:600px;height:2400px">wide</div>
        <div class="prices" style="width:300px;overflow-x:auto"><table style="width:420px"><tr><td>Lesson<td>Price</table></div>
        <img loading="lazy" src="/lazy.svg" width="40" height="40"><img src="/gone.png">
        <script>fetch('/late').then((r) => r.text()).then((t) => { h.textContent = t; });
          console.error('price is missing');</script>`);
    } else if (req.url === '/form') {
      res.setHeader('content-type', 'text/html');
      res.end(`<title>Form</title><label>Email <input id="e"></label>
        <button id="go" disabled>Sign in</button><p id="out"></p>
        <button onclick="if (confirm('Sure?')) out.textContent = 'All gone'">Delete</button>
        <a href="/" target="_blank">Shop</a><button>Edit</button><button onclick="out.textContent = 'second'">Edit</button>
        <div><h3>Fingerstyle</h3><p>Mon 18:00 <button>Book</button></p></div><div><h3>Blues</h3><button>Book</button></div>
        <script>e.oninput = () => setTimeout(() => { go.disabled = false; }, 700);
          go.onclick = () => { out.textContent = 'Wait'; setTimeout(() => { out.textContent = 'Welcome ' + e.value; }, 700); };
        </script>`);
    } else {
      res.statusCode = 404;
      res.end();
    }
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return { server, url: `http://127.0.0.1:${String((server.address() as AddressInfo).port)}` };
}

interface Check {
  title: string;
  errors?: string;
  views: {
    width: number;
    pictures: string[];
    pageHeight: number;
    sideways: number;
    sidewaysInside?: { element: string; px: number }[];
    brokenImages: number;
    settled: boolean;
  }[];
}

const pngSize = (path: string): number[] => {
  const png = readFileSync(path);
  return [png.readUInt32BE(16), png.readUInt32BE(20)];
};

async function worker() {
  const w = await world({
    agents: { worker: 'captain-exec' },
    env: { CAPTAIN_CHROME: CHROME ?? '', CAPTAIN_BROWSER_HEADED: '0' },
  });
  const { task } = await w.capJson<{ task: Task }>`task new ${'Shop'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
  return { w, task, sh: workerShell(w, run) };
}

describe.skipIf(!realDaemonAvailable() || CHROME === null)('browser: ready tools', () => {
  test('check pictures a whole page at two sizes and says what is wrong with it', async () => {
    const asked: string[] = [];
    const { server, url } = await shop(asked);
    try {
      const { w, task, sh } = await worker();
      const r = await sh<Check>(`browser check ${url}/`);
      expect(r.env.error).toBeUndefined();
      const [phone, desktop] = r.env.data?.views ?? [];
      expect(phone).toMatchObject({ width: 390, sideways: 210, brokenImages: 1, settled: true });
      expect(desktop).toMatchObject({ width: 1280, sideways: 0, brokenImages: 1, settled: true });
      expect(desktop?.sidewaysInside).toEqual([{ element: "div.prices 'Lesson Price'", px: 120 }]);
      // A verdict is held to it, so it stays with the event.
      const { events } = await w.capJson<{
        events: { type: string; payload: unknown }[];
      }>`events tail --since 0`;
      const look = events.find((e) => e.type === 'browser.acted');
      expect(look?.payload).toMatchObject({
        widths: [390, 1280],
        cutOff: expect.arrayContaining([
          {
            element: "div.prices 'Lesson Price'",
            px: 120,
            columns: 1,
            width: 1280,
            picture: desktop?.pictures[0],
          },
        ]) as unknown,
      });
      expect(phone?.pictures.slice(0, 2).map(pngSize)).toEqual([
        [390, 844],
        [390, 1600],
      ]);
      expect(desktop?.pictures).toHaveLength(3);
      expect(r.env.data?.errors).toContain('price is missing');
      expect(r.env.data?.errors?.split('price is missing')).toHaveLength(2);
      expect(asked).toContain('/lazy.svg');
      const { session } = await w.capJson<{
        session: { tabs: unknown[] };
      }>`browser list --task-id ${task.id}`;
      expect(session.tabs).toEqual([]);

      // What the page before this one said is over.
      const { tab } = await w.capJson<{
        tab: { id: string };
      }>`browser open ${url}/ --task-id ${task.id}`;
      const now = async (more = '') =>
        (await sh<{ entries: unknown[] }>(`browser console ${tab.id}${more}`)).env.data?.entries;
      expect(JSON.stringify(await now())).toContain('price is missing');
      await w.capJson`browser goto ${tab.id} ${url}/lazy.svg`;
      expect(await now()).toEqual([]);
      expect(await now(' --since 0')).not.toEqual([]);

      expect((await sh(`browser check https://example.com/`)).env.error?.code).toBe('forbidden');
    } finally {
      server.close();
    }
  }, 120_000);

  test('do acts by name, waits by itself and stops at the step that fails', async () => {
    const { server, url } = await shop([]);
    try {
      const { sh } = await worker();
      const b =
        (await sh<{ tab: { id: string } }>(`browser open ${url}/form`)).env.data?.tab.id ?? '';
      const r = await sh<{ pictures: string[] }>(
        `browser do ${b} "type Email = ann" "click Sign in" "see Welcome ann" picture`,
      );
      expect(r.env.error).toBeUndefined();
      expect(pngSize(r.env.data?.pictures[0] ?? '')).not.toContain(0);

      const no = await sh(`browser do ${b} "click Delete" "see All gone"`);
      expect(no.env.error?.message).toContain('step 1 of 2, "click Delete"');
      expect((await sh(`browser do ${b} "accept Delete" "see all gone"`)).code).toBe(0);

      const two = await sh(`browser do ${b} "click Edit"`);
      expect(two.env.error?.message).toContain('2 elements have that name');
      const three = await sh(`browser do ${b} "click Book"`);
      expect(three.env.error?.message).toContain(
        '#1 button Fingerstyle Mon 18:00\n#2 button Blues',
      );
      expect((await sh(`browser do ${b} "click Edit #2" "see second" "gone All gone"`)).code).toBe(
        0,
      );
      expect((await sh(`browser do ${b} "click Edit #2" "sleep 5"`)).env.error?.message).toContain(
        'sleep 5',
      );

      // A link into a new tab: said with it, and also when the next step looks in the old one.
      const link = await sh<{ opened?: string[] }>(`browser do ${b} "click Shop"`);
      expect(link.env.data?.opened).toHaveLength(1);
      expect(link.env.data?.opened).not.toContain(b);
      const lost = await sh(`browser do ${b} "click Shop" "see Twelve guitars"`);
      expect(lost.env.error?.hint).toContain('the page opened a new tab, b_');

      // The tab as it is, at one size, and back at its own.
      const now = await sh<Check>(`browser check ${b} --sizes 500x600`);
      expect(now.env.data?.views).toHaveLength(1);
      const shot = await sh<{ path: string }>(`browser screenshot ${b}`);
      expect(pngSize(shot.env.data?.path ?? '')[0]).not.toBe(500);
    } finally {
      server.close();
    }
  }, 120_000);

  test('check shows a page of a mockup without a server', async () => {
    const { w, task, sh } = await worker();
    const file = join(w.home, '..', 'mockup.html');
    const page = (color: string) => `<html><title>Mockup</title><body style="margin:0"><script>
      const show = () => { document.body.style.background = location.hash === '#prices' ? '${color}' : 'black';
        document.body.style.height = location.hash === '#prices' ? '1000px' : '10px'; };
      addEventListener('hashchange', show); show();</script></body></html>`;
    writeFileSync(file, page('red'));
    const { task: site } = await w.capJson<{ task: Task }>`task new ${'Site'} --phase draft`;
    await w.capJson`plan mockup ${site.id} --html-file ${file} --pages ${'[{"title":"Prices","at":"#prices"}]'} --expect-version 0`;
    // Another tree's task: not for this agent.
    const other = await sh(`browser check prices --mockup ${site.id}`);
    expect(other.env.error?.code).toBe('forbidden');
    const r = await w.capJson<Check>`browser check prices --mockup ${site.id}`;
    expect(r.title).toBe('Mockup');
    expect(r.errors).toBeUndefined();
    expect(r.views.map((v) => v.pageHeight)).toEqual([1000, 1000]);
    expect(task.id).not.toBe(site.id);
  }, 120_000);
});
