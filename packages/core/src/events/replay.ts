import type { Event } from '@captain/protocol';
import type { Db } from '../db/types.ts';
import { ASK_COLUMNS } from '../domains/asks/rows.ts';
import { CAPTAIN_MESSAGE_COLUMNS, CHECKPOINT_COLUMNS } from '../domains/captain/rows.ts';
import { RUN_COLUMNS } from '../domains/runs/rows.ts';
import { COMMENT_COLUMNS, THREAD_COLUMNS } from '../domains/comments/rows.ts';
import { TASK_COLUMNS } from '../domains/tasks/rows.ts';
import { VERDICT_COLUMNS } from '../domains/verdicts/index.ts';
import { asRecord, insertRow, toColumns, updateRow } from '../sql.ts';

/**
 * Rebuild state tables from the event log (§5.1) into an empty, migrated database. M1 uses it to
 * prove the log is complete (property tests); `capi events replay` builds on it in M6.
 *
 * What is deliberately not rebuilt: run tokens (secrets never enter the log) and the liveness
 * columns written by `run.touch` (last_signal*, last_output_at), which are not history; neither
 * are crash counting in `meta` (crash_times, clean_exit_epoch) and the worktrees table.
 */
export function replay(db: Db, events: Iterable<Event>): void {
  // A surviving row's early events can name rows a later task.delete removed (a task created under
  // a deleted parent, then moved out). Only the end state has to be consistent, so foreign keys are
  // checked once at the end instead of after every event.
  db.pragma('foreign_keys = OFF');
  try {
    db.transaction(() => {
      for (const e of events) apply(db, e);
      const broken: unknown[] = db.pragma('foreign_key_check') as unknown[];
      if (broken.length > 0) throw new Error(`replay left ${broken.length} dangling reference(s)`);
    })();
  } finally {
    db.pragma('foreign_keys = ON');
  }
}

function apply(db: Db, e: Event): void {
  const p = e.payload;
  const after = () => asRecord(p['after']);
  switch (e.type) {
    case 'task.created':
      insertRow(db, 'tasks', toColumns(asRecord(p['task']), TASK_COLUMNS));
      return;
    case 'task.updated':
    case 'task.moved':
      updateRow(db, 'tasks', e.entityId, toColumns(after(), TASK_COLUMNS));
      return;
    case 'task.deps_changed': {
      const added = p['added'];
      const dep = asRecord(added ?? p['removed']);
      db.prepare(
        added === undefined
          ? 'DELETE FROM task_deps WHERE blocker_id = @blockerId AND blocked_id = @blockedId'
          : 'INSERT INTO task_deps (blocker_id, blocked_id) VALUES (@blockerId, @blockedId)',
      ).run({ blockerId: dep['blockerId'], blockedId: dep['blockedId'] });
      return;
    }
    case 'task.archived':
    case 'task.unarchived': {
      const archivedAt = e.type === 'task.archived' ? p['archivedAt'] : null;
      const ids = p['ids'];
      if (!Array.isArray(ids)) throw new Error(`${e.type}: ids is not a list`);
      for (const id of ids) {
        db.prepare(
          'UPDATE tasks SET archived_at = ?, version = version + 1, updated_at = ? WHERE id = ?',
        ).run(archivedAt, e.ts, id);
      }
      return;
    }
    // Trials (protocol 1.19) are Rust only: this daemon refuses the schema that holds them.
    case 'task.logged':
    case 'plan.picked':
    case 'trial.started':
    case 'trial.updated':
    case 'trial.variant_ended':
    case 'trial.done':
    case 'trial.stopped':
    case 'trial.picked':
      // A pick is recorded for history; the moves and archives it caused are their own events.
      return;
    case 'browser.opened':
    case 'browser.acted':
    case 'browser.closed':
    case 'browser.control_changed':
    case 'browser.hosts_changed':
      // The shared browser (Rust daemon only) keeps no state in the DB: these are history.
      return;
    // The wiki and artifacts (protocol 1.22) are Rust only: this daemon refuses the schema.
    case 'wiki.created':
    case 'wiki.edited':
    case 'wiki.superseded':
    case 'wiki.linked':
    case 'wiki.unlinked':
    case 'artifact.added':
    case 'artifact.updated':
      return;
    // A notice for clients (protocol 1.27, Rust daemon only); the commits are recorded elsewhere.
    case 'task.commits_changed':
      return;
    case 'plan.prose_set':
      db.prepare(
        `INSERT INTO plans (task_id, prose, version, updated_at) VALUES (@id, @prose, @version, @updatedAt)
         ON CONFLICT(task_id) DO UPDATE SET prose = excluded.prose, version = excluded.version,
           updated_at = excluded.updated_at`,
      ).run({
        id: e.entityId,
        prose: String(p['prose']),
        version: Number(p['version']),
        updatedAt: String(p['updatedAt']),
      });
      return;
    case 'comment.added':
      insertRow(db, 'comment_threads', toColumns(asRecord(p['thread']), THREAD_COLUMNS));
      insertRow(db, 'comments', toColumns(asRecord(p['comment']), COMMENT_COLUMNS));
      return;
    case 'comment.replied': {
      const c = asRecord(p['comment']);
      insertRow(db, 'comments', toColumns(c, COMMENT_COLUMNS));
      db.prepare('UPDATE comment_threads SET updated_at = ? WHERE id = ?').run(
        String(c['createdAt']),
        String(p['threadId']),
      );
      return;
    }
    case 'comment.resolved':
    case 'comment.reopened':
      db.prepare('UPDATE comment_threads SET state = ?, updated_at = ? WHERE id = ?').run(
        String(p['state']),
        String(p['updatedAt']),
        String(p['threadId']),
      );
      return;
    case 'run.created':
      insertRow(db, 'runs', {
        ...toColumns(asRecord(p['run']), RUN_COLUMNS),
        run_token: '',
      });
      return;
    case 'run.started':
    case 'run.state_changed':
    case 'run.updated':
    case 'run.usage':
    case 'run.ended':
      updateRow(db, 'runs', e.entityId, toColumns(after(), RUN_COLUMNS));
      return;
    case 'ask.created':
      insertRow(
        db,
        'asks',
        toColumns(
          {
            ...asRecord(p['ask']),
            ...(typeof p['requestId'] === 'string' ? { requestId: p['requestId'] } : {}),
          },
          ASK_COLUMNS,
        ),
      );
      return;
    case 'ask.answered':
    case 'ask.dismissed':
    case 'ask.routed':
      updateRow(db, 'asks', e.entityId, toColumns(after(), ASK_COLUMNS));
      return;
    case 'captain.message_added':
      insertRow(db, 'captain_messages', toColumns(asRecord(p['message']), CAPTAIN_MESSAGE_COLUMNS));
      return;
    case 'task.verdict_recorded':
      insertRow(db, 'verdicts', toColumns(asRecord(p['verdict']), VERDICT_COLUMNS));
      return;
    case 'captain.checkpointed':
      insertRow(db, 'checkpoints', toColumns(asRecord(p['checkpoint']), CHECKPOINT_COLUMNS));
      return;
    case 'daemon.started':
      db.prepare(
        "INSERT INTO meta (k, v) VALUES ('daemon_epoch', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
      ).run(String(p['epoch']));
      return;
    case 'task.deleted':
      // The tombstone: the subtree's own events were purged with it, so there is nothing to undo.
      return;
    case 'source.added': {
      const src = asRecord(p['source']);
      db.prepare(
        `INSERT INTO sources (id, name, kind, config, watch, interval_sec, enabled, state, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 1, 'ok', ?)`,
      ).run(
        String(src['id']),
        String(src['name']),
        String(src['kind']),
        JSON.stringify(src['config'] ?? {}),
        src['watch'] === null || src['watch'] === undefined ? null : JSON.stringify(src['watch']),
        Number(src['intervalSec']),
        String(src['createdAt']),
      );
      return;
    }
    case 'source.updated': {
      const a = after();
      const set: [string, unknown][] = [];
      if ('config' in a) set.push(['config', JSON.stringify(a['config'])]);
      if ('intervalSec' in a) set.push(['interval_sec', a['intervalSec']]);
      if ('enabled' in a) set.push(['enabled', a['enabled'] === true ? 1 : 0]);
      if ('state' in a) set.push(['state', a['state']]);
      if ('lastError' in a) set.push(['last_error', a['lastError']]);
      for (const [col, v] of set) {
        db.prepare(`UPDATE sources SET ${col} = ? WHERE id = ?`).run(v, e.entityId);
      }
      return;
    }
    case 'source.removed':
      db.prepare('DELETE FROM subscriptions WHERE source_id = ?').run(e.entityId);
      db.prepare('DELETE FROM watch_state WHERE source_id = ?').run(e.entityId);
      db.prepare('DELETE FROM sources WHERE id = ?').run(e.entityId);
      return;
    case 'source.observed':
    case 'subscription.fired':
      // Poll snapshots (watch_state) are a cache of the outside world, not history: the next poll
      // rebuilds them. Replaying them would only replay stale external state.
      return;
    case 'subscription.added': {
      const sub = asRecord(p['subscription']);
      db.prepare(
        `INSERT INTO subscriptions (id, task_id, source_id, match, actions, created_by, until, paused, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, 0, ?)`,
      ).run(
        String(sub['id']),
        sub['taskId'] ?? null,
        sub['sourceId'] ?? null,
        JSON.stringify(sub['match']),
        JSON.stringify(sub['actions']),
        String(sub['createdBy']),
        String(sub['until']),
        String(sub['createdAt']),
      );
      return;
    }
    case 'subscription.removed':
      db.prepare('DELETE FROM subscriptions WHERE id = ?').run(e.entityId);
      return;
  }
}
