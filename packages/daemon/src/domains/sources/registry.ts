import type { SourceKindName } from '@captain/protocol';
import { githubPr } from './kinds/githubPr.ts';
import type { AnySourceKind } from './types.ts';

/** kind name → implementation. A new source kind is one entry here (§14.2). */
export const SOURCE_KINDS: Readonly<Record<SourceKindName, AnySourceKind>> = {
  'github-pr': githubPr,
};
