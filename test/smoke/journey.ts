import { expect, type Page } from '@playwright/test';
import { z } from 'zod';
import { envelope } from './scenario.ts';
import type { Recorder } from './steps.ts';

/** What the web check needs from the installed Captain; run.ts provides it. */
export interface InstalledWeb {
  capi: (args: readonly string[]) => Promise<string>;
  page: Page;
}

const AskSchema = envelope(z.object({ ask: z.object({ id: z.string() }).loose() }));
const AskListSchema = envelope(
  z.object({ items: z.array(z.object({ id: z.string(), state: z.string() }).loose()) }),
);

/**
 * The light web check (TECH_DESIGN §9.5): the browser version is a mirror, so the full tier only
 * makes sure it opens, shows the task the TUI journey made, and can answer a Needs-you question.
 */
export async function runWebCheck(
  rec: Recorder,
  app: InstalledWeb,
  loginUrl: string,
  parent: { id: string; title: string },
): Promise<void> {
  const { page } = app;
  const question = `Smoke web check: which file name, CONTRIBUTING.md or HACKING.md?`;
  let askId = '';

  await rec.step(
    {
      id: 'web-open',
      journey: 'Web version (light check)',
      title: 'Open the browser version with the one-time link from `capi open --print`',
      expect: `The Captain home page in a browser, its task list showing the task "${parent.title}".`,
    },
    ['install', 'daemon-up', 'create-task'],
    async () => {
      if (loginUrl === '') throw new Error('`capi open --print` gave no link');
      await page.goto(loginUrl);
      await expect(page.locator(`tr[data-task-id="${parent.id}"]`)).toBeVisible({
        timeout: 30_000,
      });
    },
  );

  await rec.step(
    {
      id: 'web-answer',
      journey: 'Web version (light check)',
      title: 'A question waits on the person (`capi ask create`); answer it in the Needs you box',
      expect:
        "The home page's Needs you box no longer shows the question asking which file to use, CONTRIBUTING.md or HACKING.md (it was answered), and the evidence shows that ask as answered. Other cards (a plan review, or a question an agent asked about another subtask) may still be there; only the CONTRIBUTING.md-or-HACKING.md question must be gone.",
    },
    ['web-open'],
    async (ctx) => {
      askId = AskSchema.parse(
        JSON.parse(
          await app.capi([
            'ask',
            'create',
            question,
            '--task-id',
            parent.id,
            '--route-to',
            'user',
            '--json',
          ]),
        ),
      ).data.ask.id;
      const card = page.locator(`[data-ask-id="${askId}"]`);
      await expect(card).toBeVisible({ timeout: 15_000 });
      // The screenshot comes after the answer, when the card is gone: show the verifier the card
      // that was there, or it cannot tell this question from others in the box (run 4u2riq).
      ctx.note(`the card before answering (data-ask-id ${askId}):\n${await card.innerText()}`);
      await card.getByLabel('Answer').fill('CONTRIBUTING.md');
      await card.getByRole('button', { name: 'Answer' }).click();
      await expect(card).toHaveCount(0, { timeout: 15_000 });
      const all = AskListSchema.parse(
        JSON.parse(await app.capi(['ask', 'list', '--task-id', parent.id, '--json'])),
      ).data.items;
      const state = all.find((a) => a.id === askId)?.state ?? '(not listed)';
      ctx.note(`ask ${askId} state: ${state}; the card with that id is no longer on the page`);
      if (state === 'open') throw new Error('the ask is still open');
    },
  );
}
