import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { TaskIdSchema } from '../ids.ts';

/** One line of plain text; line breaks in it become spaces. */
const line = (max: number) => z.string().trim().min(1).max(max);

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
});
export type PlanAlternative = z.infer<typeof PlanAlternativeSchema>;

/** A choice the planner made that the person may want to change. */
export const PlanDecisionSchema = z.object({
  /** What is being decided, e.g. "Where do retries go?" (1.54.0). */
  question: line(120).optional(),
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

/**
 * A plan written in parts instead of one text (1.44.0), so a UI can show what matters first.
 * Questions for the person are asks, and the tasks are the tree: neither belongs here.
 */
export const PlanPartsSchema = z.object({
  /** One or two sentences: what will be true when it is done, and how. */
  goal: line(300),
  /** How things are today and why that needs changing (1.54.0). */
  background: line(600).optional(),
  /** Short facts on scope, e.g. "docs only", "no PR". */
  facts: z.array(line(60)).max(5).optional(),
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
  version: z.int().positive(),
  approvedAt: TimestampSchema.nullable(),
  approvedBy: ActorSchema.nullable(),
});
export type Plan = z.infer<typeof PlanSchema>;
