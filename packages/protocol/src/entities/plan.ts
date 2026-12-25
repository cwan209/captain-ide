import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { IdRefSchema, TaskIdSchema } from '../ids.ts';

/** One line of plain text; line breaks in it become spaces. */
const line = (max: number) => z.string().trim().min(1).max(max);

/** A host as it stands in an address, without scheme, port or path. An IP address is none. */
const HostSchema = z
  .string()
  .max(253)
  .regex(
    /^([a-z0-9]([a-z0-9-]*[a-z0-9])?\.)+[a-z]([a-z0-9-]*[a-z0-9])$/,
    'a host, such as www.example.com',
  );

/** A page of a mockup, as the hash of its address: `#home`. */
export const MockupPageRefSchema = z.string().regex(/^#[A-Za-z][A-Za-z0-9_-]{0,59}$/);

/**
 * What the pages this plan makes will look like (1.73.0): one HTML file that the person clicks
 * through before they approve, or why there is none.
 */
export const PlanMockupSchema = z.object({
  /** SHA-256 of the file, which never changes: another version is another file. */
  hash: z
    .string()
    .regex(/^[0-9a-f]{64}$/)
    .optional(),
  /** The pages worth a look, in the order to show them. */
  pages: z
    .array(z.object({ title: line(40), at: MockupPageRefSchema }))
    .max(8)
    .optional(),
  /** Why a plan that touches pages has no mockup. */
  without: line(200).optional(),
});
export type PlanMockup = z.infer<typeof PlanMockupSchema>;

/**
 * A few lines of code that help the reader decide: a signature, a config change, a before and after.
 * It is a sketch or existing code, never the finished change.
 */
export const PlanSnippetSchema = z.object({
  /** For the highlighter, e.g. `rust`; `diff` for lines that start with `+`, `-` or a space. */
  lang: z.string().max(20).optional(),
  /** The file it is from or meant for, relative to the repository. */
  path: line(200).optional(),
  code: z.string().min(1).max(3000),
});
export type PlanSnippet = z.infer<typeof PlanSnippetSchema>;

/**
 * What a person compares when they choose (1.54.0): the same questions for every option, so a UI can
 * put the answers side by side. All optional; leave out what does not tell the options apart.
 */
const compared = {
  /** What taking this option does. */
  does: line(300).optional(),
  pros: line(300).optional(),
  cons: line(300).optional(),
  /** Work or cost, e.g. "half a day", "one more subtask". */
  effort: line(120).optional(),
  /** The subtasks that this option adds, drops or changes. */
  changes: line(200).optional(),
};

export const PlanDetailsSchema = z.object(compared);
export type PlanDetails = z.infer<typeof PlanDetailsSchema>;

/** Another option of a decision (1.54.0). */
export const PlanAlternativeSchema = z.object({
  choice: line(120),
  ...compared,
  snippet: PlanSnippetSchema.optional(),
  /** How this option looks, as a page of the plan's mockup (1.73.0). */
  page: MockupPageRefSchema.optional(),
});
export type PlanAlternative = z.infer<typeof PlanAlternativeSchema>;

/** A choice the planner made that the person may want to change. */
export const PlanDecisionSchema = z.object({
  /** What is being decided, e.g. "Where do retries go?" (1.54.0). */
  question: line(120).optional(),
  /** The part or subtask that it is about, so that a UI can show it there (1.61.0). */
  task: IdRefSchema.optional(),
  /** What the person must know to choose, for someone who has read nothing else (1.54.0). */
  background: line(400).optional(),
  choice: line(120),
  why: line(500),
  /** What it would be instead, short enough for a button. */
  alternative: line(120).optional(),
  snippet: PlanSnippetSchema.optional(),
  /** The same place in the code if the alternative is taken. */
  alternativeSnippet: PlanSnippetSchema.optional(),
  /** How `choice` compares with `alternatives` (1.54.0). */
  details: PlanDetailsSchema.optional(),
  /** How `choice` looks, as a page of the plan's mockup (1.73.0). */
  page: MockupPageRefSchema.optional(),
  /** The other options, instead of `alternative` and `alternativeSnippet` (1.54.0). */
  alternatives: z.array(PlanAlternativeSchema).max(3).optional(),
});
export type PlanDecision = z.infer<typeof PlanDecisionSchema>;

export const PlanRiskSchema = z.object({
  what: line(120),
  consequence: line(400),
  /** What the plan does about it. */
  guard: line(400).optional(),
});
export type PlanRisk = z.infer<typeof PlanRiskSchema>;

/** How something works, in words and, where it helps, as a drawing (1.61.0). */
export const PlanPictureSchema = z.object({
  text: line(600),
  /** Mermaid, `flowchart` or `sequenceDiagram`, without the code fence. */
  drawing: z.string().trim().min(1).max(3000).optional(),
});
export type PlanPicture = z.infer<typeof PlanPictureSchema>;

/**
 * What a person reads before the tasks, when they know nothing of the work yet (1.61.0). It takes
 * the place of `background` in a plan with several tasks.
 */
export const PlanOpeningSchema = z.object({
  /** What is wrong and why it matters, with numbers where there are any. */
  problem: line(800),
  /** How it works today. */
  today: PlanPictureSchema.optional(),
  /** How it works once the plan is done. */
  after: PlanPictureSchema.optional(),
  /** The parts of the work, in which order, and why so. */
  approach: line(800).optional(),
  /** What the plan leaves out on purpose. */
  leftOut: z.array(line(200)).max(6).optional(),
});
export type PlanOpening = z.infer<typeof PlanOpeningSchema>;

/**
 * A plan written in parts instead of one text (1.44.0), so a UI can show what matters first.
 * Questions for the person are asks, and the tasks are the tree: neither belongs here.
 */
export const PlanPartsSchema = z.object({
  /** One or two sentences: what will be true when it is done, and how. */
  goal: line(300),
  /** How things are today and why that needs changing (1.54.0). */
  background: line(600).optional(),
  /** The introduction (1.61.0). */
  opening: PlanOpeningSchema.optional(),
  /** Short facts on scope, e.g. "docs only", "no PR". */
  facts: z.array(line(60)).max(5).optional(),
  /**
   * Sites outside this machine that agents click and type on in the shared browser (1.90.0). When
   * the person approves the plan, they are allowed for its tree.
   */
  browserHosts: z.array(HostSchema).max(5).optional(),
  decisions: z.array(PlanDecisionSchema).max(10).optional(),
  risks: z.array(PlanRiskSchema).max(8).optional(),
  /** Markdown for what fits nowhere above, such as a Mermaid diagram. */
  notes: z.string().max(20_000).optional(),
});
export type PlanParts = z.infer<typeof PlanPartsSchema>;

/** The prose half of a top-level task's plan (§5.2). The tree half is the tasks themselves. */
export const PlanSchema = z.object({
  rootTaskId: TaskIdSchema,
  prose: z.string(),
  /** What `prose` was made from; absent when it was written as one text. */
  parts: PlanPartsSchema.optional(),
  /** Counts in `version`, so an approval covers the mockup that was seen (1.73.0). */
  mockup: PlanMockupSchema.optional(),
  version: z.int().positive(),
  approvedAt: TimestampSchema.nullable(),
  approvedBy: ActorSchema.nullable(),
});
export type Plan = z.infer<typeof PlanSchema>;
