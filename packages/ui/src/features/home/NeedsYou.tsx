import { decidableInCaptain, type Ask } from '@captain/protocol';
import { useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { age, shortId } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { navigate } from '../../routes.ts';
import { Emoji } from '../../shared/ui/Emoji.tsx';

const KIND_LABEL: Record<Ask['kind'], string> = {
  question: 'Question',
  verify_fail: 'Verifier FAIL',
  stuck: 'Stuck',
  plan_review: 'Plan review',
  permission: 'Permission',
  interrupted: 'Interrupted',
  event: 'Event',
};

/** Asks routed to the person: the queue of things blocked on you (design DECISIONS §1). */
export function NeedsYou() {
  const asks = useQuery('ask.list', { state: 'open', routeTo: 'user' }, ['ask']);
  const items = asks.data?.items ?? [];
  return (
    <section className="needs-you" aria-label="Needs you">
      <h2 className="section-title">
        Needs you <span className="count">{items.length}</span>
      </h2>
      <ErrorLine error={asks.error} />
      {items.map((a) => (
        <AskCard key={a.id} ask={a} />
      ))}
      {asks.data !== undefined && items.length === 0 ? (
        <p className="empty">Nothing is waiting on you.</p>
      ) : null}
    </section>
  );
}

/** Where an ask came from, so a question from an agent never passes for one from a person. */
function source(ask: Ask): string {
  if (ask.runId !== null) return `run ${shortId(ask.runId)}`;
  const fromSource = /^source:(.+)$/.exec(ask.author)?.[1];
  return fromSource === undefined ? ask.author : `source ${shortId(fromSource)}`;
}

function AskCard(props: { ask: Ask }) {
  const { ask } = props;
  if (ask.kind === 'permission' && !decidableInCaptain(ask))
    return <TerminalPermissionCard ask={ask} />;
  if (ask.kind === 'permission') return <PermissionCard ask={ask} />;
  if (ask.kind === 'event') return <EventCard ask={ask} />;
  return <QuestionCard ask={ask} />;
}

/** A watched source reported something (a PR comment, CI failure): read it, then clear it. */
function EventCard(props: { ask: Ask }) {
  const { ask } = props;
  const dismiss = useMutation('ask.dismiss');
  return (
    <article className="ask-card warn" data-ask-id={ask.id} data-kind="event">
      <CardHeader ask={ask} tone="warn" />
      {/* External text (a PR comment) is in here, fenced: rendered as text, never as markup. */}
      <pre className="body ny-tool">{ask.body}</pre>
      <div className="ny-actions">
        <button
          className="btn small"
          disabled={dismiss.pending}
          onClick={() => {
            void dismiss.mutate({ id: ask.id, reason: 'seen' });
          }}
        >
          <Emoji e="🙅" />
          Dismiss
        </button>
      </div>
      <ErrorLine error={dismiss.error} />
    </article>
  );
}

function CardHeader(props: { ask: Ask; tone: string }) {
  const { ask, tone } = props;
  return (
    <header>
      <span className={`kind tone-${tone}`}>{KIND_LABEL[ask.kind]}</span>
      {ask.taskId === null ? null : (
        <a className="mono" href={`#/task/${ask.taskId}`}>
          {ask.taskId.slice(-8)}
        </a>
      )}
      <span className="mono muted">from {source(ask)}</span>
      <span className="mono muted push">{age(ask.createdAt)}</span>
    </header>
  );
}

/** Enough for a command or a short diff; longer requests fold until asked for. */
const PERMISSION_PREVIEW_LINES = 12;

/** A tool call waiting for approval: the agent is blocked until this is decided (§8.2). */
function PermissionCard(props: { ask: Ask }) {
  const { ask } = props;
  const [denying, setDenying] = useState(false);
  const [reason, setReason] = useState('');
  const [expanded, setExpanded] = useState(false);
  const decide = useMutation('ask.decide');
  const lines = ask.body.split('\n');
  const long = lines.length > PERMISSION_PREVIEW_LINES;
  const shown =
    long && !expanded ? `${lines.slice(0, PERMISSION_PREVIEW_LINES).join('\n')}\n…` : ask.body;
  // The adapter marks the summary line of a call that would run without the sandbox (#131).
  const outside = (lines[0] ?? '').startsWith('⚠');
  return (
    <article
      className="ask-card warn"
      data-ask-id={ask.id}
      data-kind="permission"
      data-outside-sandbox={outside ? 'true' : undefined}
    >
      <CardHeader ask={ask} tone="warn" />
      {/* Agent-written text: rendered as text, never as markup (§20.6). */}
      <pre className={`body mono ny-tool${outside ? ' ny-outside' : ''}`}>{shown}</pre>
      {long ? (
        <button
          className="btn small"
          onClick={() => {
            setExpanded(!expanded);
          }}
        >
          {expanded ? 'Show less' : `Show all ${lines.length} lines`}
        </button>
      ) : null}
      {denying ? (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void decide.mutate({
              id: ask.id,
              decision: 'deny',
              ...(reason.trim() === '' ? {} : { message: reason.trim() }),
            });
          }}
        >
          <textarea
            aria-label="Why deny (told to the agent)"
            rows={2}
            placeholder="Why not? (optional, told to the agent)"
            value={reason}
            autoFocus
            onChange={(e) => {
              setReason(e.target.value);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.metaKey || e.ctrlKey))
                e.currentTarget.form?.requestSubmit();
              if (e.key === 'Escape') setDenying(false);
            }}
          />
          <button className="btn small danger" disabled={decide.pending}>
            <Emoji e="🚫" />
            Deny
          </button>
        </form>
      ) : (
        <div className="ny-actions">
          <button
            className="btn small primary"
            disabled={decide.pending}
            onClick={() => {
              void decide.mutate({ id: ask.id, decision: 'allow' });
            }}
          >
            <Emoji e="✅" />
            Allow
          </button>
          <button
            className="btn small"
            disabled={decide.pending}
            onClick={() => {
              setDenying(true);
            }}
          >
            <Emoji e="🚫" />
            Deny…
          </button>
        </div>
      )}
      <ErrorLine error={decide.error} />
    </article>
  );
}

/**
 * A permission only the agent's own dialog can answer (ANSWER_IN_TERMINAL): Allow here would fail
 * with "no longer waiting", so the card takes the person to that dialog in one click instead.
 */
function TerminalPermissionCard(props: { ask: Ask }) {
  const { ask } = props;
  const takeover = useMutation('run.takeover');
  const { runId, taskId } = ask;
  return (
    <article className="ask-card warn" data-ask-id={ask.id} data-kind="permission-terminal">
      <CardHeader ask={ask} tone="warn" />
      {/* Agent-written text: rendered as text, never as markup (§20.6). */}
      <pre className="body mono ny-tool">{ask.body}</pre>
      {runId === null || taskId === null ? null : (
        <div className="ny-actions">
          <button
            className="btn small primary"
            disabled={takeover.pending}
            onClick={() => {
              void takeover.mutate({ id: runId, on: true }).then((r) => {
                if (r !== undefined) navigate({ page: 'task', taskId });
              });
            }}
          >
            <Emoji e="💻" />
            Take over terminal
          </button>
        </div>
      )}
      <ErrorLine error={takeover.error} />
    </article>
  );
}

function QuestionCard(props: { ask: Ask }) {
  const { ask } = props;
  const [text, setText] = useState('');
  const answer = useMutation('ask.answer');
  const tone = ask.kind === 'verify_fail' || ask.kind === 'stuck' ? 'bad' : 'warn';
  return (
    <article className={`ask-card ${tone}`} data-ask-id={ask.id}>
      <CardHeader ask={ask} tone={tone} />
      {/* Agent-written text: rendered as text, never as markup (§20.6). */}
      <p className="body">{ask.body}</p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (text.trim() === '') return;
          void answer.mutate({ id: ask.id, text: text.trim() });
        }}
      >
        <textarea
          aria-label="Answer"
          rows={2}
          placeholder="Answer…"
          value={text}
          onChange={(e) => {
            setText(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey))
              e.currentTarget.form?.requestSubmit();
          }}
        />
        <button className="btn small" disabled={answer.pending || text.trim() === ''}>
          <Emoji e="💬" />
          Answer
        </button>
      </form>
      <ErrorLine error={answer.error} />
    </article>
  );
}
