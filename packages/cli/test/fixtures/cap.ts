#!/usr/bin/env node
// Test stand-in for the installed `capi`: only `capi hook <event>`, straight from source.
import { runHook } from '../../src/local/hook.ts';

const [cmd, ...rest] = process.argv.slice(2);
if (cmd !== 'hook') process.exit(2);
process.exitCode = await runHook(rest);
