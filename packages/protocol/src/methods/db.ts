import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/**
 * A copy of the daemon's SQLite database (§5.7): `daily` is the online backup taken once a day or
 * on `db.backup`; `premigrate` is taken before migrations change an existing database (§7.2).
 */
export const DbBackupSchema = z.object({
  path: z.string(),
  kind: z.enum(['daily', 'premigrate']),
  at: TimestampSchema,
  bytes: z.int().nonnegative(),
  /** Schema version the copy holds; recorded for premigrate copies only. */
  schemaVersion: z.int().nonnegative().nullable(),
});
export type DbBackup = z.infer<typeof DbBackupSchema>;

export const dbMethods = defineMethods('db', {
  backup: method({
    summary:
      'Back up the database now (online, the daemon keeps serving), then keep only the newest daily backups.',
    params: z.object({}),
    result: z.object({
      backup: DbBackupSchema,
      /** Older daily backups deleted to stay within the kept count. */
      pruned: z.array(z.string()),
    }),
    mutates: true,
    // Agents must not churn the user's backups: a burst of them would prune every older copy.
    perm: USER_ONLY,
    cli: { examples: ['capi db backup', 'capi db backup --json'] },
  }),

  backups: method({
    summary: 'Database backups, newest first, and the daily backup schedule.',
    params: z.object({}),
    result: z.object({
      dir: z.string(),
      items: z.array(DbBackupSchema),
      auto: z.object({
        enabled: z.boolean(),
        /** Daily backups kept; older ones are deleted after each new one. */
        keep: z.int().positive(),
        intervalMinutes: z.number().positive(),
      }),
    }),
    mutates: false,
    perm: { user: 'any', captain: 'any' },
    cli: { examples: ['capi db backups', 'capi db backups --json'] },
  }),
});
