import { z } from 'zod';
import { AskSchema } from '../entities/ask.ts';
import { CommentFieldSchema } from '../entities/comment.ts';
import { PlanMockupSchema, PlanPartsSchema, PlanSchema } from '../entities/plan.ts';
import { TaskSchema } from '../entities/task.ts';
import { IdRefSchema, RunIdSchema, TaskIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** One reason a plan cannot be approved, attached to `validation` errors as `data.problems`. */
export const PlanProblemSchema = z.object({
  taskId: TaskIdSchema,
  problem: z.enum(['no_brief', 'no_acceptance', 'deadlock', 'parent_is_draft', 'unpicked_options']),
  message: z.string(),
});
export type PlanProblem = z.infer<typeof PlanProblemSchema>;

/**
 * Where a task field's text sits in a generated PLAN.md: it starts at (line, col), both 0-based,
 * and is copied verbatim from there, so a selection in the document maps back to (task, field,
 * offset) for comments.
 */
export const PlanSectionSchema = z.object({
  taskId: TaskIdSchema,
  field: CommentFieldSchema.exclude(['node', 'mockup']),
  line: z.int().nonnegative(),
  col: z.int().nonnegative(),
});
export type PlanSection = z.infer<typeof PlanSectionSchema>;

/**
 * What a person had in front of them when they approved (1.51.0). `expectVersion` covers the one
 * task: its subtasks, their order and the plan's text changed without it.
 */
export const PlanSeenSchema = z.object({
  /** The plan text's own version; 0 when the task has none. Left out when it was not shown. */
  planVersion: z.int().nonnegative().optional(),
  /** Every task of the subtree that is not archived, the approved one included. */
  tasks: z.array(z.object({ id: TaskIdSchema, version: z.int().nonnegative() })).max(5000),
  /** Every dependency between two of them. */
  deps: z.array(z.object({ blockerId: TaskIdSchema, blockedId: TaskIdSchema })).max(20_000),
});
export type PlanSeen = z.infer<typeof PlanSeenSchema>;

/**
 * What a plan checker found (#109): the categories its brief asks about. Stored as the label of the
 * comment thread the finding becomes, so a UI can group or filter them.
 */
export const PlanFindingKindSchema = z.enum([
  /** Work the parent needs that no node covers. */
  'missing_work',
  /** A dependency that is wrong, or one that is missing (B needs A's output but can start first). */
  'dependency',
  /** Uneven size: a node far bigger than its siblings, or one too small to be a task of its own. */
  'granularity',
  /** Acceptance criteria that nobody could check, or none at all. */
  'unverifiable',
  /** Nodes chained one after another that could run at the same time. */
  'parallel',
  /** A brief another agent could not act on without asking. */
  'unclear',
  /**
   * The plan's prose or a brief puts parts in an order ("first the API, then the page") that no
   * dependency enforces, so they would all start at once (1.16.0).
   */
  'order',
]);
export type PlanFindingKind = z.infer<typeof PlanFindingKindSchema>;

/** Where on a node a finding points: the whole node, or a quote from one of its fields. */
export const PlanFindingFieldSchema = z.enum(['node', 'title', 'brief', 'acceptance']);
export type PlanFindingField = z.infer<typeof PlanFindingFieldSchema>;

export const planMethods = defineMethods('plan', {
  get: method({
    summary:
      "A task's plan: its prose and PLAN.md generated from the prose and the tree below it (never hand-edited).",
    params: z.object({ id: IdRefSchema }),
    result: z.object({
      /** Null until someone writes prose for this task. */
      plan: PlanSchema.nullable(),
      /** Prose, then the task tree: titles, briefs, acceptance, size, model, effort, batch, deps. */
      markdown: z.string(),
      sections: z.array(PlanSectionSchema),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      path: ['plan', 'show'],
      positional: ['id'],
      examples: ['capi plan show t_7f3a', 'capi plan show t_7f3a --json'],
    },
  }),
  setProse: method({
    summary:
      'Write the prose half of a plan (goal, approach, trade-offs, risks). The task half is the tree: change tasks, not this.',
    params: z.object({
      id: IdRefSchema,
      prose: z.string().max(100_000),
      /** The plan's version (CAS); 0 when the task has no prose yet. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({ plan: PlanSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      path: ['plan', 'prose'],
      positional: ['id'],
      fileArgs: ['prose'],
      examples: ['capi plan prose t_7f3a --prose-file plan.md --expect-version 0'],
    },
  }),
  setParts: method({
    summary:
      'Write the plan in parts: goal, decisions (each with its reason and the options it was chosen from), risks. Replaces the prose, which is made from them. Tasks stay in the tree and questions are asks.',
    params: z.object({
      id: IdRefSchema,
      /** JSON. */
      parts: PlanPartsSchema,
      /** The plan's version (CAS); 0 when the task has no plan yet. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({ plan: PlanSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      path: ['plan', 'write'],
      positional: ['id'],
      fileArgs: ['parts'],
      examples: ['capi plan write t_7f3a --parts-file plan.json --expect-version 0'],
    },
  }),
  setMockup: method({
    summary:
      'Show what the pages of a plan will look like: one self-contained HTML file with a page per address hash, or the reason why there is none.',
    params: z.object({
      id: IdRefSchema,
      /** The whole file: styles, scripts and pictures inside, nothing loaded from elsewhere. */
      html: z.string().min(1).max(2_000_000).optional(),
      /** JSON. Needed with `html`. */
      pages: PlanMockupSchema.shape.pages,
      /** Instead of `html`: why the person needs no picture of these pages. */
      without: PlanMockupSchema.shape.without,
      /** The plan's version (CAS); 0 when the task has no plan yet. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({ plan: PlanSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      path: ['plan', 'mockup'],
      positional: ['id'],
      fileArgs: ['html'],
      examples: [
        `capi plan mockup t_7f3a --html-file mockup.html --pages '[{"title":"Home","at":"#home"}]' --expect-version 1`,
        'capi plan mockup t_7f3a --without "only a label on the settings page changes" --expect-version 1',
      ],
    },
  }),
  mockupFile: method({
    summary: "Where a plan's mockup is on this computer, to open or read it.",
    params: z.object({
      id: IdRefSchema,
      /** A version of it, as a brief names it; the plan's present one when left out. */
      hash: PlanMockupSchema.shape.hash,
    }),
    result: z.object({ path: z.string(), pages: PlanMockupSchema.shape.pages }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      path: ['plan', 'mockup-file'],
      positional: ['id'],
      examples: ['capi plan mockup-file t_7f3a'],
    },
  }),
  approve: method({
    summary:
      'Approve a plan: check the draft subtree (briefs, acceptance, no deadlock) and turn it into runnable tasks in one step.',
    params: z.object({
      /** The task whose draft subtree (itself included) is approved. */
      id: IdRefSchema,
      /** The root task's version (CAS): approving what you have not read is refused. */
      expectVersion: z.int().nonnegative(),
      /**
       * What was read (1.51.0). When any of it changed since, nothing is approved: `conflict` with
       * `data.changed` = { plan, tasks, deps }. Without it only `expectVersion` counts.
       */
      seen: PlanSeenSchema.optional(),
    }),
    result: z.object({ approved: z.array(TaskIdSchema), task: TaskSchema }),
    mutates: true,
    // A leader approves drafts below its task; its own top-level plan is the user's (handler).
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      examples: ['capi plan approve t_7f3a --expect-version 4'],
    },
  }),
  submit: method({
    summary:
      "Say a draft plan is ready: file its review in the user's Needs you. Call it after building or revising the tree, not before.",
    params: z.object({
      /** The top-level task whose draft tree is ready. */
      id: IdRefSchema,
      /** What the reviewer should know: what changed since they sent it back, open questions. */
      note: z.string().max(2000).optional(),
    }),
    /** The open review: a new one, or the one already open (submitting twice files one). */
    result: z.object({ ask: AskSchema }),
    mutates: true,
    // Plans for the user to review come from Captain (or the user marking their own), or from the leader writing its
    // draft tree's plan (1.31.0, Luke 12/21); a leader's drafts under an approved tree are its own to approve.
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      fileArgs: ['note'],
      examples: ['capi plan submit t_7f3a --note "split the API into two steps as you asked"'],
    },
  }),
  pick: method({
    summary:
      'Pick one plan option: its subtasks move up under the planned task, the other options are archived (still readable).',
    params: z.object({
      /** The option to keep (a task created with `option`). */
      id: IdRefSchema,
      /** The option's version (CAS): picking what you have not read is refused. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({
      /** The planned task, the options' parent. */
      parentId: TaskIdSchema,
      /** The picked option's subtasks, now children of the planned task. */
      kept: z.array(TaskIdSchema),
      /** The options not picked; archived with their subtrees, as is the emptied picked option. */
      dropped: z.array(TaskIdSchema),
    }),
    mutates: true,
    // Picking is the person's call (or Captain's on their behalf); a leader picks only below its task.
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      examples: ['capi plan pick t_8b2e --expect-version 0'],
    },
  }),
  check: method({
    summary:
      'Have a read-only reviewer agent check a split: missing work, wrong or missing dependencies, uneven sizes, acceptance nobody can check, chains that could run in parallel. Findings become comments on the nodes; the tree is never changed.',
    params: z.object({
      /** The task whose subtree is checked (usually a top-level task Luke split by hand). */
      id: IdRefSchema,
      /** The reviewer's model; default: the verifier model (config.json `verify.model`). */
      model: z.string().min(1).optional(),
    }),
    result: z.object({ taskId: TaskIdSchema, runId: RunIdSchema }),
    mutates: true,
    // It costs a run, not a change to the tree: whoever may plan the tree may ask for a check.
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      examples: ['capi plan check t_7f3a', 'capi plan check t_7f3a --model sonnet'],
    },
  }),
  finding: method({
    summary:
      "A plan checker's finding on one node of the split it is checking; it becomes a comment there. For checker runs only.",
    params: z.object({
      /** The node the finding is about: the checked task or one below it. */
      taskId: IdRefSchema,
      kind: PlanFindingKindSchema,
      /** `node` for the node as a whole; otherwise `quote` must be text from that field. */
      field: PlanFindingFieldSchema.default('node'),
      /** The exact words the finding is about, copied from `field`. */
      quote: z.string().min(1).max(500).optional(),
      /** What is wrong and what to do about it. */
      body: z.string().min(1).max(4000),
    }),
    result: z.object({ taskId: TaskIdSchema, findings: z.int().nonnegative() }),
    mutates: true,
    // Only the checker records findings, and only on the split it was started on (handler).
    perm: { verifier: 'own_run' },
    cli: {
      positional: ['taskId'],
      fileArgs: ['body'],
      examples: [
        'capi plan finding t_8b2e --kind dependency --body "needs the schema from t_4c1a: add a dependency"',
        'capi plan finding t_8b2e --kind unverifiable --field acceptance --quote "works well" --body "say what to run and what it must print"',
      ],
    },
  }),
  checked: method({
    summary: 'End a plan check: a one-paragraph verdict on the split. For checker runs only.',
    params: z.object({
      /** The overall judgement; the findings themselves are already on the nodes. */
      summary: z.string().min(1).max(2000),
    }),
    result: z.object({ taskId: TaskIdSchema, findings: z.int().nonnegative() }),
    mutates: true,
    perm: { verifier: 'own_run' },
    cli: {
      fileArgs: ['summary'],
      examples: ['capi plan checked --summary "sound split; two dependencies missing"'],
    },
  }),
});
