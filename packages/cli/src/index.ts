export { main, type Io } from './main.ts';
export { buildCommands, commandPath, type Command, type CommandTable } from './commands.ts';
export { commandSpec, extractGlobals, parseDuration, parseParams, validateParams } from './args.ts';
export { connect, type ClientOptions, type Connection } from './client.ts';
export type { LocalCommand } from './local/index.ts';
