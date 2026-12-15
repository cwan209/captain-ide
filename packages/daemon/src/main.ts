import { existsSync } from 'node:fs';
import { loadConfig } from './config.ts';
import { startDaemon } from './lifecycle/startup.ts';
import { createLogger, errorFields } from './log.ts';

/**
 * captaind entry: `node packages/daemon/src/main.ts` runs the daemon in the foreground, which is what
 * the LaunchAgent starts. Installing and controlling the agent is `capi daemon …` (cli/src/local/daemon.ts).
 */
async function main(argv: readonly string[]): Promise<number> {
  const config = loadConfig();
  const log = createLogger({
    level: process.env['CAPTAIN_LOG_LEVEL'] === 'debug' ? 'debug' : 'info',
  });
  const [cmd = 'run'] = argv;
  if (cmd !== 'run') {
    process.stderr.write(
      `usage: captaind [run]; use 'capi daemon ${cmd}' to manage the LaunchAgent\n`,
    );
    return 2;
  }

  if (!existsSync(config.capPath)) {
    // Every agent hook calls it: without it no turn ends and no tool call is recorded.
    log.error('the capi CLI for agents is missing; set CAPTAIN_CAP_PATH or reinstall', {
      capPath: config.capPath,
    });
  }
  const outcome = await startDaemon(config, { log, hostEnv: process.env });
  if (!outcome.started) {
    // Not an error: launchd must not restart us (KeepAlive.SuccessfulExit = false).
    log.info('another daemon is running; exiting', { socket: config.socketPath });
    return 0;
  }
  const { daemon } = outcome;
  for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP'] as const) {
    process.once(sig, () => {
      void daemon.shutdown(sig);
    });
  }
  return daemon.done;
}

main(process.argv.slice(2)).then(
  (code) => {
    process.exitCode = code;
    // Lingering handles (pty fds of killed children) must not keep a stopped daemon alive.
    setTimeout(() => process.exit(code), 500).unref();
  },
  (err: unknown) => {
    createLogger().error('captaind crashed', errorFields(err));
    process.exit(1);
  },
);
