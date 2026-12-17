import { RunIdSchema, newId, type AgentEvent, type Role } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { loadAgentConfig, type ReadText } from '../src/agentConfig.ts';
import { Bus } from '../src/bus.ts';
import {
  checkReplyStyle,
  REMINDER_MARK,
  reminderText,
  ReplyStylePolicy,
  resolveReplyStyle,
  type CheckedRun,
  type ReplyStyleConfig,
} from '../src/domains/policies/index.ts';
import { quietLog } from './helpers.ts';

const ZH = '我看过任务树了，现在有两个任务在跑，登录那个已经提交了合并请求，等你看一下再合并。';
const EN =
  'I looked at the task tree. Two tasks are running and the login one has a pull request open; please review it before I merge.';

const rules = (cfg: ReplyStyleConfig = {}) => resolveReplyStyle(cfg, { test: false });
const failed = (text: string, cfg?: ReplyStyleConfig) =>
  checkReplyStyle(text, rules(cfg)).map((v) => v.rule);

describe('reply style checker', () => {
  test('defaults: Captain only, Chinese, 2000 characters, no forbidden patterns, 10 min cooldown', () => {
    const r = rules();
    expect(r).toMatchObject({
      enabled: true,
      roles: ['captain'],
      language: 'zh',
      maxChars: 2000,
      forbid: [],
      cooldownMs: 600_000,
    });
    // Test mode stays quiet unless config.json turns it on.
    expect(resolveReplyStyle(undefined, { test: true }).enabled).toBe(false);
    expect(resolveReplyStyle({ enabled: true }, { test: true }).enabled).toBe(true);
  });

  test('Chinese passes, English is flagged for zh; the reverse for en', () => {
    expect(failed(ZH)).toEqual([]);
    expect(failed(EN)).toEqual(['language']);
    expect(failed(EN, { language: 'en' })).toEqual([]);
    expect(failed(ZH, { language: 'en' })).toEqual(['language']);
    expect(failed(EN, { language: null })).toEqual([]);
  });

  test('English names inside a Chinese reply are fine', () => {
    expect(
      failed('已经把 Captain 的 dock 改好了，PR 也开了，CI 通过以后我会让 reviewer 看一下再合并。'),
    ).toEqual([]);
  });

  test('code blocks, inline code, URLs and paths do not count towards the language', () => {
    const reply = [
      '改好了，下面是关键的改动，请看一下：',
      '```ts',
      'export function checkReplyStyle(text: string, rules: ReplyStyleRules): ReplyStyleViolation[] {',
      '  return everything.that.is.written.in.english.here();',
      '}',
      '```',
      '文件在 packages/daemon/src/domains/policies/replyStyle.ts，函数是 `checkReplyStyle(text, rules)`，',
      '详情见 https://github.com/example/repo/pull/123 和 r_1a2b3c4d。',
    ].join('\n');
    expect(failed(reply)).toEqual([]);
  });

  test('very short replies are not judged', () => {
    expect(failed('Done.')).toEqual([]);
    expect(failed('OK, merged it.')).toEqual([]);
  });

  test('maxChars counts outside code blocks only', () => {
    const long = '很'.repeat(30);
    expect(failed(long, { maxChars: 20 })).toEqual(['maxChars']);
    expect(failed(`好的。\n\`\`\`\n${'x'.repeat(500)}\n\`\`\``, { maxChars: 20 })).toEqual([]);
    expect(failed(long, { maxChars: null })).toEqual([]);
    const [v] = checkReplyStyle(long, rules({ maxChars: 20 }));
    expect(v?.detail).toContain('the last one had 30');
  });

  test('forbid patterns match the prose, with their message', () => {
    const cfg = { forbid: [{ pattern: '[\\u{1F300}-\\u{1FAFF}]', message: 'No emoji.' }] };
    const v = checkReplyStyle(`${ZH} 🎉`, rules(cfg));
    expect(v).toEqual([
      { rule: 'forbid', detail: 'No emoji. (matched /[\\u{1F300}-\\u{1FAFF}]/)' },
    ]);
    expect(failed(`${ZH}\n\`\`\`\n🎉\n\`\`\``, cfg)).toEqual([]);
  });

  test('an invalid regex in config.json is rejected at parse, with the field', () => {
    const read: ReadText = () =>
      JSON.stringify({ replyStyle: { forbid: [{ pattern: '(unclosed', message: 'x' }] } });
    const { config, error } = loadAgentConfig('/h', read);
    expect(config).toEqual({});
    expect(error).toContain('ignoring "replyStyle"');
    expect(error).toContain('forbid[0].pattern');
    expect(error).toContain('not a valid regular expression');
  });

  test('a valid replyStyle section parses', () => {
    const read: ReadText = () =>
      JSON.stringify({
        replyStyle: { roles: ['captain', 'leader'], language: 'en', maxChars: 800, cooldownMin: 5 },
      });
    const { config, error } = loadAgentConfig('/h', read);
    expect(error).toBeUndefined();
    expect(rules(config.replyStyle)).toMatchObject({
      roles: ['captain', 'leader'],
      language: 'en',
      maxChars: 800,
      cooldownMs: 300_000,
    });
  });

  test('the reminder names each rule and asks to follow it, not to resend', () => {
    const text = reminderText(checkReplyStyle(EN, rules()));
    expect(text.startsWith(REMINDER_MARK)).toBe(true);
    expect(text).toContain('Write to the person in Chinese');
    expect(text).toContain('Do not resend or rewrite that reply');
  });
});

describe('reply style policy', () => {
  function setup(cfg: ReplyStyleConfig = {}, role: Role = 'captain') {
    const bus = new Bus();
    let now = 0;
    const run: CheckedRun = {
      id: RunIdSchema.parse(newId('run')),
      role,
      taskId: null,
    };
    const sent: string[] = [];
    const recorded: { rules: string[]; reminded: boolean }[] = [];
    const policy = new ReplyStylePolicy({
      bus,
      log: quietLog,
      settings: () => rules(cfg),
      runOf: (id) => (id === run.id ? run : null),
      remind: (_r, text) => {
        sent.push(text);
        return Promise.resolve();
      },
      record: (_r, v, reminded) => recorded.push({ rules: v.map((x) => x.rule), reminded }),
      nowMs: () => now,
    });
    policy.start();
    const emit = (event: AgentEvent) => {
      bus.emit('run.agent_event', {
        runId: run.id,
        ts: new Date(now).toISOString(),
        source: 'hook',
        confidence: 'certain',
        event,
      });
    };
    const turn = (input: string, reply: string) => {
      emit({ t: 'user_input', text: input, midTurn: false });
      emit({ t: 'turn_ended', lastMessage: reply, backgroundWork: false });
    };
    return {
      policy,
      sent,
      recorded,
      emit,
      turn,
      advance: (ms: number) => {
        now += ms;
      },
    };
  }

  test('a compliant reply gets nothing; a non-compliant one gets one reminder', () => {
    const t = setup();
    t.turn('hi', ZH);
    expect(t.sent).toEqual([]);
    t.turn('hi', EN);
    expect(t.sent).toHaveLength(1);
    expect(t.sent[0]).toContain(REMINDER_MARK);
    expect(t.recorded).toEqual([{ rules: ['language'], reminded: true }]);
  });

  test('the turn answering a reminder is not checked: no loop', () => {
    const t = setup({ cooldownMin: 0 });
    t.turn('hi', EN);
    expect(t.sent).toHaveLength(1);
    // Captain acknowledges in English: not checked, even with no cooldown.
    t.turn(
      `[system] ${t.sent[0] ?? ''}`,
      'Understood, I will write in Chinese from now on, sorry about that.',
    );
    expect(t.sent).toHaveLength(1);
    expect(t.recorded).toHaveLength(1);
    // The next ordinary turn is checked again.
    t.turn('hi', EN);
    expect(t.sent).toHaveLength(2);
  });

  test('cooldown: recorded but not reminded again until it passes', () => {
    const t = setup();
    t.turn('a', EN);
    t.advance(5 * 60_000);
    t.turn('b', EN);
    expect(t.sent).toHaveLength(1);
    expect(t.recorded.map((r) => r.reminded)).toEqual([true, false]);
    t.advance(5 * 60_000);
    t.turn('c', EN);
    expect(t.sent).toHaveLength(2);
  });

  test('other roles are not checked by default; configured roles are', () => {
    const worker = setup({}, 'worker');
    worker.turn('go', EN);
    expect(worker.sent).toEqual([]);
    const leader = setup({ roles: ['leader'] }, 'leader');
    leader.turn('go', EN);
    expect(leader.sent).toHaveLength(1);
  });

  test('disabled, empty replies, unknown runs and a stopped policy send nothing', () => {
    const off = setup({ enabled: false });
    off.turn('a', EN);
    expect(off.sent).toEqual([]);
    const t = setup();
    t.emit({ t: 'turn_ended', backgroundWork: false });
    expect(t.sent).toEqual([]);
    t.emit({ t: 'session_ended', reason: 'other' });
    t.policy.stop();
    t.turn('a', EN);
    expect(t.sent).toEqual([]);
  });
});
