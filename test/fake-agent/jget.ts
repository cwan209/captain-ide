// `capi … --json | node "$FAKE_AGENT_DIR/jget.ts" data.task.version`: one value out of JSON on stdin,
// so scripts don't depend on jq being installed.
import { readFileSync } from 'node:fs';

let value: unknown = JSON.parse(readFileSync(0, 'utf8'));
for (const key of (process.argv[2] ?? '').split('.').filter(Boolean)) {
  value =
    typeof value === 'object' && value !== null
      ? (value as Record<string, unknown>)[key]
      : undefined;
}
if (value === undefined) {
  process.stderr.write(`jget: ${process.argv[2] ?? ''} not found\n`);
  process.exit(1);
}
process.stdout.write(typeof value === 'string' ? value : JSON.stringify(value));
