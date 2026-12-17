import { RoleSchema, type Role } from '@captain/protocol';
import { z } from 'zod';

/**
 * Reply style check (§12): a Stop-time policy on `turn_ended.lastMessage`. It only reminds, never
 * blocks. Pure: the text and the rules in, the broken rules out.
 */

function compiles(pattern: string): boolean {
  try {
    new RegExp(pattern, 'u');
    return true;
  } catch {
    return false;
  }
}

/** `replyStyle` in config.json (§15). A bad regex fails the parse, like any other bad field. */
export const ReplyStyleConfigSchema = z.object({
  /** Default on, except in test mode (CAPTAIN_TEST=1), so other black-box cases see no reminders. */
  enabled: z.boolean().optional(),
  /** Whose replies are checked. Default Captain only: the person reads those. */
  roles: z.array(RoleSchema).optional(),
  /** Language replies must be in; null turns the check off. Default `zh`. */
  language: z.enum(['zh', 'en']).nullable().optional(),
  /** Characters outside code blocks; null turns the check off. Default 2000. */
  maxChars: z.int().positive().nullable().optional(),
  /** Patterns a reply must not contain, outside code blocks (JavaScript regex, `u` flag). */
  forbid: z
    .array(
      z.object({
        pattern: z.string().min(1).refine(compiles, 'not a valid regular expression'),
        message: z.string().min(1),
      }),
    )
    .optional(),
  /** At most one reminder per run this often. Default 10. */
  cooldownMin: z.number().nonnegative().optional(),
});
export type ReplyStyleConfig = z.infer<typeof ReplyStyleConfigSchema>;

export interface ForbidRule {
  pattern: string;
  message: string;
  re: RegExp;
}

export interface ReplyStyleRules {
  language: 'zh' | 'en' | null;
  maxChars: number | null;
  forbid: readonly ForbidRule[];
}

export interface ReplyStyleSettings extends ReplyStyleRules {
  enabled: boolean;
  roles: readonly Role[];
  cooldownMs: number;
}

export const REPLY_STYLE_DEFAULTS = {
  roles: ['captain'] as readonly Role[],
  language: 'zh',
  maxChars: 2000,
  cooldownMin: 10,
} as const;

/** The config with defaults filled in; `test` is the daemon's test mode. */
export function resolveReplyStyle(
  cfg: ReplyStyleConfig | undefined,
  opts: { test: boolean },
): ReplyStyleSettings {
  const c = cfg ?? {};
  return {
    enabled: c.enabled ?? !opts.test,
    roles: c.roles ?? REPLY_STYLE_DEFAULTS.roles,
    language: c.language === undefined ? REPLY_STYLE_DEFAULTS.language : c.language,
    maxChars: c.maxChars === undefined ? REPLY_STYLE_DEFAULTS.maxChars : c.maxChars,
    forbid: (c.forbid ?? []).map((f) => ({ ...f, re: new RegExp(f.pattern, 'u') })),
    cooldownMs: (c.cooldownMin ?? REPLY_STYLE_DEFAULTS.cooldownMin) * 60_000,
  };
}

export type ReplyStyleRule = 'language' | 'maxChars' | 'forbid';

export interface ReplyStyleViolation {
  rule: ReplyStyleRule;
  /** One line for the agent: what to do, and what the last reply did. */
  detail: string;
}

/** Fewer Chinese characters plus other-script words than this: too short to judge the language. */
export const MIN_LANGUAGE_UNITS = 12;

const FENCED = /(`{3,}|~{3,})[\s\S]*?(?:\1|(?![\s\S]))/g;
const INLINE_CODE = /`[^`\n]*`/g;
const URL = /\b[a-z][a-z0-9+.-]*:\/\/\S+/gi;
// ASCII tokens with a slash, digit or underscore (paths, ids, versions) or a dotted name (file.ts).
const TECH_TOKEN = /[\w.~\-/@#:]*[\d_/][\w.~\-/@#:]*|\b\w+(?:\.\w+)+\b/g;
const HAN = /\p{Script=Han}/gu;
// Runs of letters that are not Chinese, Japanese or Korean: one per word.
const OTHER_WORD =
  /[^\P{L}\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]+/gu;

/** The reply without fenced code blocks: what length and forbidden patterns are measured on. */
export function withoutCodeBlocks(text: string): string {
  return text.replace(FENCED, '');
}

/** Chinese characters and other-script words in the prose, ignoring code, URLs and paths. */
export function scriptCounts(text: string): { han: number; words: number } {
  const prose = withoutCodeBlocks(text)
    .replace(INLINE_CODE, ' ')
    .replace(URL, ' ')
    .replace(TECH_TOKEN, ' ');
  return {
    han: prose.match(HAN)?.length ?? 0,
    words: prose.match(OTHER_WORD)?.length ?? 0,
  };
}

/**
 * A Chinese character counts about as much as an English word, so a Chinese reply with English
 * names in it (PR, Captain, sendToRun) still reads as Chinese.
 */
function languageViolation(text: string, language: 'zh' | 'en'): ReplyStyleViolation | null {
  const { han, words } = scriptCounts(text);
  if (han + words < MIN_LANGUAGE_UNITS) return null;
  if (language === 'zh' && han < words) {
    return {
      rule: 'language',
      detail: `Write to the person in Chinese (中文). Your last reply was mostly in another language (${String(words)} words vs ${String(han)} Chinese characters; code, paths and URLs don't count).`,
    };
  }
  if (language === 'en' && words < han) {
    return {
      rule: 'language',
      detail: `Write to the person in English. Your last reply was mostly in Chinese (${String(han)} Chinese characters vs ${String(words)} words; code, paths and URLs don't count).`,
    };
  }
  return null;
}

export function checkReplyStyle(text: string, rules: ReplyStyleRules): ReplyStyleViolation[] {
  const out: ReplyStyleViolation[] = [];
  if (rules.language !== null) {
    const v = languageViolation(text, rules.language);
    if (v !== null) out.push(v);
  }
  const prose = withoutCodeBlocks(text).trim();
  if (rules.maxChars !== null) {
    const length = Array.from(prose).length;
    if (length > rules.maxChars) {
      out.push({
        rule: 'maxChars',
        detail: `Keep replies under ${String(rules.maxChars)} characters outside code blocks (the last one had ${String(length)}): give the gist and offer details on request.`,
      });
    }
  }
  for (const f of rules.forbid) {
    if (f.re.test(prose))
      out.push({ rule: 'forbid', detail: `${f.message} (matched /${f.pattern}/)` });
  }
  return out;
}

/** How the reminder starts; the answer to it is recognised by this (no reminder for that turn). */
export const REMINDER_MARK = 'Reply style check on your last reply';

export function reminderText(violations: readonly ReplyStyleViolation[]): string {
  return [
    `${REMINDER_MARK} to the person:`,
    ...violations.map((v) => `- ${v.detail}`),
    'Follow these from now on. Do not resend or rewrite that reply; acknowledge in one short line.',
  ].join('\n');
}
