import { z } from 'zod';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** The programs Quoll can start agents with. More may come: clients keep what they do not know. */
export const AgentProgramSchema = z.enum(['claude', 'codex', 'gemini']);
export type AgentProgram = z.infer<typeof AgentProgramSchema>;

/** The leader also writes the plan, so there is no planner. The chat agent is always Claude. */
export const ChoosableRoleSchema = z.enum(['leader', 'worker', 'verifier']);
export type ChoosableRole = z.infer<typeof ChoosableRoleSchema>;

export const AgentProgramStateSchema = z.object({
  program: AgentProgramSchema,
  /** `unknown`: the program did not say, for example because it is an old version. */
  state: z.enum(['signed_in', 'signed_out', 'missing', 'unknown']),
});

export const RoleAgentSchema = z.object({
  role: ChoosableRoleSchema,
  /** The model the person chose; null: left to Quoll. */
  chosen: z.string().nullable(),
  /** What a new task's agent in this role gets when its task names no model. */
  model: z.string(),
  program: AgentProgramSchema,
  /** The programs that can do this role now. */
  able: z.array(AgentProgramSchema),
});
export type RoleAgent = z.infer<typeof RoleAgentSchema>;

export const AgentsSchema = z.object({
  programs: z.array(AgentProgramStateSchema),
  roles: z.array(RoleAgentSchema),
});
export type Agents = z.infer<typeof AgentsSchema>;

/**
 * Claude, Codex or, since 1.87, Gemini, and which model, for each role, since 1.82 (`agents.models`
 * in config.json).
 */
export const agentsMethods = defineMethods('agents', {
  list: method({
    summary:
      'Which of Claude, Codex and Gemini is installed and signed in on this computer, and which model each role runs on.',
    params: z.object({}),
    result: AgentsSchema,
    mutates: false,
    perm: USER_ONLY,
    cli: { examples: ['capi agents list'] },
  }),

  choose: method({
    summary:
      "Choose the model of a role, and with it Claude, Codex or Gemini: a model's name, claude, codex or gemini for that program's default, or auto to leave it to Quoll. A model on a task wins, and a task that has begun keeps its program.",
    params: z.object({ role: ChoosableRoleSchema, model: z.string().min(1) }),
    result: AgentsSchema,
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['role', 'model'],
      examples: ['capi agents choose worker codex', 'capi agents choose worker auto'],
    },
  }),
});
