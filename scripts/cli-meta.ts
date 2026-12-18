// Write the help text of every method (summary, examples, hidden) for the Rust `capi`
// (rust/crates/captain-cli/cli-meta.json). The protocol snapshot carries the wire contract only, so
// the words a person reads in `capi help` come from here. Run after the TS method table changes:
//
//   node scripts/cli-meta.ts
//
// captain-cli's tests fail when this file and the snapshot disagree on the set of methods.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { METHODS, PROTOCOL_VERSION } from '../packages/protocol/src/index.ts';

const names = Object.keys(METHODS).sort();
const methods: Record<string, { summary: string; examples: readonly string[]; hidden: boolean }> =
  {};
for (const name of names) {
  const m = METHODS[name as keyof typeof METHODS];
  methods[name] = { summary: m.summary, examples: m.cli.examples, hidden: m.cli.hidden ?? false };
}

const file = join(import.meta.dirname, '..', 'rust', 'crates', 'captain-cli', 'cli-meta.json');
writeFileSync(file, `${JSON.stringify({ protocol: PROTOCOL_VERSION, methods }, null, 2)}\n`);
process.stdout.write(`wrote ${file}\n`);
