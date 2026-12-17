import type { AgentEvent } from '@captain/protocol';
import type { RawSignal, RunContext } from '../types.ts';
import {
  NotificationSchema,
  PermissionRequestSchema,
  PostToolUseFailureSchema,
  PostToolUseSchema,
  SessionEndSchema,
  SessionStartSchema,
  StatusLineSchema,
  StopFailureSchema,
  StopSchema,
  UserPromptSubmitSchema,
} from './hook-schemas.ts';
import { approvalBody } from './approval.ts';
import { isTrustDialog } from './screen.ts';
import { StreamAssistantSchema, StreamResultSchema } from './stream-schemas.ts';
import { summarizeTool, summarizeToolFailure } from './tool-summary.ts';

/** `<sandbox_violations> deny network-outbound example.com:443 …` in a refused Bash call's error. */
const NETWORK_VIOLATION = /deny network-outbound ([^\s]+)/;
/** The last host the sandbox refused per run, until Claude's network prompt names none. */
const refusedHost = new Map<string, string>();

/**
 * Hooks fire for both interactive and headless runs (the settings file applies to both), so hooks are
 * the lifecycle source everywhere. The headless stream adds only what hooks lack: intermediate
 * assistant text and the exact cost. Translating lifecycle from both would double every turn_ended.
 */
export function translate(raw: RawSignal, ctx: RunContext): readonly AgentEvent[] {
  switch (raw.source) {
    case 'hook':
      return translateHook(raw.name, raw.data, ctx);
    case 'stream':
      return translateStream(raw.data, ctx.run.id);
    case 'screen':
      return isTrustDialog(raw.data)
        ? [{ t: 'blocked', kind: 'workspace_trust', detail: ctx.plan.cwd }]
        : [];
  }
}

function translateHook(name: string, data: unknown, ctx: RunContext): AgentEvent[] {
  switch (name) {
    case 'SessionStart': {
      const p = SessionStartSchema.safeParse(data);
      if (!p.success) return [];
      return [
        {
          t: 'session_started',
          sessionRef: p.data.session_id ?? ctx.plan.sessionRef,
          source: p.data.source,
        },
      ];
    }
    case 'UserPromptSubmit': {
      const p = UserPromptSubmitSchema.safeParse(data);
      if (!p.success) return [];
      // A message delivered while the agent works joins the current turn (spike §2).
      const midTurn = ctx.run.state === 'working' || ctx.run.state === 'waiting_permission';
      const input: AgentEvent = { t: 'user_input', text: p.data.prompt, midTurn };
      return midTurn ? [input] : [{ t: 'turn_started' }, input];
    }
    case 'PostToolUse': {
      const p = PostToolUseSchema.safeParse(data);
      if (!p.success) return [];
      return [
        {
          t: 'tool_call',
          name: p.data.tool_name,
          answers: answersOf(ctx.run.id, p.data),
          ...summarizeTool(p.data.tool_name, p.data.tool_input, p.data.tool_response),
        },
      ];
    }
    case 'PostToolUseFailure': {
      const p = PostToolUseFailureSchema.safeParse(data);
      if (!p.success) return [];
      const host = NETWORK_VIOLATION.exec(p.data.error)?.[1];
      if (host !== undefined) refusedHost.set(ctx.run.id, host);
      return [
        {
          t: 'tool_call',
          name: p.data.tool_name,
          answers: answersOf(ctx.run.id, p.data),
          ...summarizeToolFailure(p.data.tool_name, p.data.tool_input, p.data.error),
        },
      ];
    }
    case 'PermissionRequest': {
      const p = PermissionRequestSchema.safeParse(data);
      if (!p.success) return [];
      const { summary } = summarizeTool(p.data.tool_name, p.data.tool_input, undefined);
      return [
        {
          t: 'needs_approval',
          // Recorded PermissionRequest payloads have no tool_use_id: tool + input tells requests
          // apart well enough to send each decision to the hook waiting on it.
          requestId: p.data.tool_use_id ?? callKey(ctx.run.id, p.data.tool_name, p.data.tool_input),
          tool: p.data.tool_name,
          detail: approvalBody(p.data.tool_name, p.data.tool_input, summary),
        },
      ];
    }
    case 'Stop': {
      const p = StopSchema.safeParse(data);
      if (!p.success) return [];
      return [
        {
          t: 'turn_ended',
          ...(p.data.last_assistant_message === undefined
            ? {}
            : { lastMessage: p.data.last_assistant_message }),
          // Idle, not finished: background tasks keep working after the turn (§6.1).
          backgroundWork: (p.data.background_tasks ?? []).length > 0,
        },
      ];
    }
    case 'StopFailure': {
      const p = StopFailureSchema.safeParse(data);
      if (!p.success) return [];
      const message =
        p.data.message ??
        (typeof p.data.error === 'string' ? p.data.error : JSON.stringify(p.data.error ?? null));
      const text = `${p.data.error_type ?? ''} ${message}`;
      const kind = /rate.?limit|429|overloaded/i.test(text)
        ? 'rate_limit'
        : /auth|401|403|login/i.test(text)
          ? 'auth'
          : /api|5\d\d/i.test(text)
            ? 'api'
            : 'other';
      return [{ t: 'error', kind, message, retryable: kind === 'rate_limit' || kind === 'api' }];
    }
    case 'Interrupt':
      return [{ t: 'interrupted' }];
    case 'SessionEnd': {
      const p = SessionEndSchema.safeParse(data);
      if (!p.success) return [{ t: 'session_ended' }];
      return [
        { t: 'session_ended', ...(p.data.reason === undefined ? {} : { reason: p.data.reason }) },
      ];
    }
    case 'statusline': {
      const p = StatusLineSchema.safeParse(data);
      if (!p.success) return [];
      const cw = p.data.context_window;
      return [
        {
          t: 'usage',
          source: 'statusline',
          estimate: true,
          ...(p.data.cost?.total_cost_usd === undefined
            ? {}
            : { costUsd: p.data.cost.total_cost_usd }),
          ...(cw?.total_input_tokens === undefined ? {} : { ctxTokens: cw.total_input_tokens }),
          ...(cw?.context_window_size === undefined ? {} : { ctxWindow: cw.context_window_size }),
          ...(cw?.used_percentage === undefined ? {} : { ctxPct: cw.used_percentage }),
        },
      ];
    }
    case 'Notification': {
      // A host the sandbox refused is not a PermissionRequest: Claude only notifies, ~6 s after
      // the turn ends, and draws its own prompt (Mac mini 12/17). Without this the person never
      // heard of it. The host comes from the refused call's error.
      const p = NotificationSchema.safeParse(data);
      if (!p.success || p.data.notification_type !== 'permission_prompt') return [];
      if (!/network access/i.test(p.data.message)) return [];
      const host = refusedHost.get(ctx.run.id);
      refusedHost.delete(ctx.run.id);
      return [{ t: 'blocked', kind: 'network', ...(host === undefined ? {} : { detail: host }) }];
    }
    default:
      // Anything newer: kept in the run log, no neutral meaning yet.
      return [];
  }
}

/**
 * A headless run has no statusLine, so its context use comes from the stream (#182): the tokens of
 * its latest API call, and the window from the `result` line's per-model usage. Per run, because
 * the window arrives only at the end of a turn.
 */
interface StreamContext {
  model?: string;
  tokens?: number;
  window?: number;
}
const streamContext = new Map<string, StreamContext>();

function contextUsage(c: StreamContext): AgentEvent[] {
  if (c.tokens === undefined) return [];
  const pct =
    c.window === undefined
      ? undefined
      : Math.min(100, Math.round((c.tokens / c.window) * 1000) / 10);
  return [
    {
      t: 'usage',
      source: 'stream',
      estimate: false,
      ctxTokens: c.tokens,
      ...(c.window === undefined ? {} : { ctxWindow: c.window }),
      ...(pct === undefined ? {} : { ctxPct: pct }),
    },
  ];
}

function translateStream(data: unknown, runId: string): AgentEvent[] {
  const assistant = StreamAssistantSchema.safeParse(data);
  if (assistant.success) {
    const out: AgentEvent[] = [];
    for (const block of assistant.data.message.content) {
      if (block.type === 'text' && typeof block.text === 'string' && block.text !== '') {
        out.push({ t: 'assistant_text', text: block.text });
      }
    }
    const u = assistant.data.message.usage;
    const own = (assistant.data.parent_tool_use_id ?? null) === null;
    if (own && u?.input_tokens !== undefined) {
      const c = streamContext.get(runId) ?? {};
      c.tokens = Math.round(
        u.input_tokens + (u.cache_creation_input_tokens ?? 0) + (u.cache_read_input_tokens ?? 0),
      );
      if (assistant.data.message.model !== undefined) c.model = assistant.data.message.model;
      streamContext.set(runId, c);
      out.push(...contextUsage(c));
    }
    return out;
  }
  const result = StreamResultSchema.safeParse(data);
  if (!result.success) return [];
  const out: AgentEvent[] = [];
  if (result.data.total_cost_usd !== undefined) {
    out.push({
      t: 'usage',
      source: 'stream',
      estimate: false,
      costUsd: result.data.total_cost_usd,
    });
  }
  const c = streamContext.get(runId);
  const models = result.data.modelUsage ?? {};
  // The run's own model; when the stream did not name it, the largest window listed.
  const window =
    (c?.model === undefined ? undefined : models[c.model]?.contextWindow) ??
    Math.max(0, ...Object.values(models).map((m) => m.contextWindow ?? 0));
  if (c !== undefined && window > 0 && window !== c.window) {
    c.window = window;
    out.push(...contextUsage(c));
  }
  return out;
}

/** 32-bit FNV-1a, hex: a short stable fingerprint, not a security boundary. */
function callKey(runId: string, tool: string, input: unknown): string {
  return `${runId}:${tool}:${fnv1a(JSON.stringify(input ?? null))}`;
}

function answersOf(
  runId: string,
  p: { tool_name: string; tool_input?: unknown; tool_use_id?: string | undefined },
): string[] {
  const key = callKey(runId, p.tool_name, p.tool_input);
  return p.tool_use_id === undefined ? [key] : [key, p.tool_use_id];
}

function fnv1a(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0');
}
