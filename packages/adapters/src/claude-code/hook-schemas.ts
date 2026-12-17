import { z } from 'zod';

/**
 * Hook payloads as Claude Code 2.1.346 sends them (spike §5). Only the fields Captain reads are
 * declared; everything else passes through untouched, and every field is optional so a renamed
 * field degrades one event instead of failing the whole hook.
 */
const base = z.looseObject({ session_id: z.string().optional() });

export const SessionStartSchema = base.extend({
  source: z.enum(['startup', 'resume', 'fork', 'clear', 'compact']).catch('startup'),
});
export const UserPromptSubmitSchema = base.extend({ prompt: z.string().catch('') });
export const PostToolUseSchema = base.extend({
  tool_name: z.string().catch('unknown'),
  tool_input: z.unknown().optional(),
  tool_response: z.unknown().optional(),
  tool_use_id: z.string().optional(),
});
export const PostToolUseFailureSchema = base.extend({
  tool_name: z.string().catch('unknown'),
  tool_input: z.unknown().optional(),
  tool_use_id: z.string().optional(),
  /** "Exit code 1\nls: …" for Bash; the tool's error text otherwise. */
  error: z.string().catch(''),
  is_interrupt: z.boolean().optional(),
});
export const PermissionRequestSchema = base.extend({
  tool_name: z.string().catch('unknown'),
  tool_input: z.unknown().optional(),
  tool_use_id: z.string().optional(),
});
export const NotificationSchema = base.extend({
  message: z.string().catch(''),
  notification_type: z.string().optional(),
});
export const StopSchema = base.extend({
  last_assistant_message: z.string().optional(),
  background_tasks: z.array(z.unknown()).optional(),
  stop_hook_active: z.boolean().optional(),
});
export const StopFailureSchema = base.extend({
  error: z.unknown().optional(),
  error_type: z.string().optional(),
  message: z.string().optional(),
});
export const SessionEndSchema = base.extend({ reason: z.string().optional() });

/** statusLine input (spike §6). Cost is cumulative for the session. */
export const StatusLineSchema = z.looseObject({
  cost: z.looseObject({ total_cost_usd: z.number().nonnegative().optional() }).optional(),
  context_window: z
    .looseObject({
      total_input_tokens: z.int().nonnegative().optional(),
      context_window_size: z.int().positive().optional(),
      used_percentage: z.number().min(0).max(100).optional(),
    })
    .optional(),
});
