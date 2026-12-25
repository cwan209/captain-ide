import type { z } from 'zod';
import { artifactMethods } from './artifact.ts';
import { askMethods } from './ask.ts';
import { browserMethods } from './browser.ts';
import { captainMethods } from './captain.ts';
import { codeMethods } from './code.ts';
import { commentMethods } from './comment.ts';
import { connectorMethods } from './connector.ts';
import { dbMethods } from './db.ts';
import { eventsMethods } from './events.ts';
import { lessonMethods } from './lesson.ts';
import { planMethods } from './plan.ts';
import { repoMethods } from './repo.ts';
import { runMethods } from './run.ts';
import { sourceMethods } from './source.ts';
import { systemMethods } from './system.ts';
import { taskMethods } from './task.ts';
import { agentsMethods } from './agents.ts';
import { tokenMethods } from './token.ts';
import { trialMethods } from './trial.ts';
import { verdictMethods } from './verdict.ts';
import { watchMethods } from './watch.ts';
import { webMethods } from './web.ts';
import { wikiMethods } from './wiki.ts';

export * from './define.ts';
export {
  DaemonPhaseSchema,
  DaemonStatusSchema,
  IdentitySchema,
  type DaemonPhase,
  type DaemonStatus,
  type Identity,
} from './system.ts';
export { WebSessionSchema, type WebSession } from './web.ts';
export {
  BrowserControlSchema,
  BrowserInputSchema,
  BrowserSessionSchema,
  BrowserTabIdSchema,
  BrowserTabSchema,
  type BrowserTab,
} from './browser.ts';
export { ConnectorNameSchema, ConnectorSchema, type Connector } from './connector.ts';
export { VerifyStartedSchema } from './verdict.ts';
export { DbBackupSchema, type DbBackup } from './db.ts';
export {
  PlanFindingFieldSchema,
  PlanFindingKindSchema,
  PlanProblemSchema,
  PlanSectionSchema,
  type PlanFindingField,
  type PlanFindingKind,
  type PlanProblem,
  type PlanSection,
} from './plan.ts';
export {
  CODE_DEFAULT_MAX_BYTES,
  CodeDiffSchema,
  DiffFileSchema,
  DiffViewSchema,
  type CodeDiff,
  type DiffFile,
  type DiffView,
} from './code.ts';
export { RepoNameSchema, RepoRemoteStateSchema } from './repo.ts';
export {
  AgentsSchema,
  RoleAgentSchema,
  type AgentProgram,
  type Agents,
  type ChoosableRole,
  type RoleAgent,
} from './agents.ts';
export { ExternalTokenSchema, type ExternalToken } from './token.ts';
export { MAX_WAIT_MS, WaitConditionSchema, type WaitCondition } from './events.ts';

/**
 * The one method table (§10.1). Daemon dispatch, permission checks, `capi` and the UI all derive
 * from it. A UI action that is not a method here does not exist.
 */
export const METHODS = {
  ...systemMethods,
  ...taskMethods,
  ...planMethods,
  ...commentMethods,
  ...verdictMethods,
  ...runMethods,
  ...askMethods,
  ...captainMethods,
  ...eventsMethods,
  ...sourceMethods,
  ...watchMethods,
  ...webMethods,
  ...connectorMethods,
  ...dbMethods,
  ...codeMethods,
  ...trialMethods,
  ...browserMethods,
  ...wikiMethods,
  ...artifactMethods,
  ...lessonMethods,
  ...repoMethods,
  ...tokenMethods,
  ...agentsMethods,
};

export type Methods = typeof METHODS;
export type MethodName = keyof Methods;
export type ParamsOf<M extends MethodName> = z.input<Methods[M]['params']>;
export type ParsedParamsOf<M extends MethodName> = z.output<Methods[M]['params']>;
export type ResultOf<M extends MethodName> = z.output<Methods[M]['result']>;

export const METHOD_NAMES = Object.keys(METHODS) as MethodName[];

export function isMethodName(name: string): name is MethodName {
  return Object.hasOwn(METHODS, name);
}
