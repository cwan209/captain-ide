import type { Ask } from '@captain/protocol';
import { useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { age } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

const KIND_LABEL: Record<Ask['kind'], string> = {
  question: 'Question',
  verify_fail: 'Verifier FAIL',
  stuck: 'Stuck',
  plan_review: 'Plan review',
  permission: 'Permission',
  interrupted: 'Interrupted',
};

/** Asks routed to the person: the queue of things blocked on you (design DECISIONS §1). */
export function NeedsYou() {
  const asks = useQuery('ask.list', { state: 'open', routeTo: 'user' }, ['ask']);
  const items = asks.data?.items ?? [];
  return (
    <aside className="needs-you" aria-label="Needs you">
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
    </aside>
  );
}

function AskCard(props: { ask: Ask }) {
  const { ask } = props;
  const [text, setText] = useState('');
  const answer = useMutation('ask.answer');
  const tone = ask.kind === 'verify_fail' || ask.kind === 'stuck' ? 'bad' : 'warn';
  return (
    <article className={`ask-card ${tone}`} data-ask-id={ask.id}>
      <header>
        <span className={`kind tone-${tone}`}>{KIND_LABEL[ask.kind]}</span>
        {ask.taskId === null ? null : (
          <a className="mono" href={`#/task/${ask.taskId}`}>
            {ask.taskId.slice(-8)}
          </a>
        )}
        <span className="mono muted push">{age(ask.createdAt)}</span>
      </header>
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
          Answer
        </button>
      </form>
      <ErrorLine error={answer.error} />
    </article>
  );
}
