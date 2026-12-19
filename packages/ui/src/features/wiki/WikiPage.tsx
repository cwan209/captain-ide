import type { LinkView, WikiPage as Page, WikiSummary } from '@captain/protocol';
import { useState } from 'react';
import { useQuery } from '../../api/useQuery.ts';
import { age } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { Markdown } from '../../shared/ui/Markdown.tsx';
import { hrefFor } from '../../routes.ts';

/**
 * The wiki (§5.6, §9.5: view + search in the browser; editing is the terminal's `e`). Superseded
 * pages stay listed and searchable, greyed, pointing at what replaced them (DECISIONS §5).
 */
export function WikiPage(props: { pageId: string | null }) {
  return (
    <section className="wiki">
      {props.pageId === null ? <WikiList /> : <WikiView id={props.pageId} />}
    </section>
  );
}

function WikiList() {
  const [typed, setTyped] = useState('');
  const [query, setQuery] = useState('');
  const list = useQuery('wiki.list', query === '' ? {} : null, []);
  const found = useQuery('wiki.search', query === '' ? null : { query }, []);
  const rows: { page: WikiSummary; snippet: string | null }[] =
    query === ''
      ? (list.data?.items ?? []).map((page) => ({ page, snippet: null }))
      : (found.data?.items ?? []);
  const loading = query === '' ? list.loading : found.loading;
  return (
    <>
      <h2>Wiki</h2>
      <form
        className="wiki-search"
        onSubmit={(e) => {
          e.preventDefault();
          setQuery(typed.trim());
        }}
      >
        <input
          type="search"
          placeholder="Search titles and pages (any language)"
          value={typed}
          onChange={(e) => {
            setTyped(e.target.value);
            if (e.target.value === '') setQuery('');
          }}
        />
        <button type="submit">Search</button>
      </form>
      <ErrorLine error={query === '' ? list.error : found.error} />
      <ul className="wiki-list">
        {rows.map(({ page, snippet }) => (
          <li key={page.id} className={page.state === 'superseded' ? 'superseded' : undefined}>
            <a href={hrefFor({ page: 'wiki', pageId: page.id })}>{page.title}</a>{' '}
            <span className="wiki-kind">{page.kind}</span>
            {page.state === 'superseded' ? <span className="muted"> superseded</span> : null}
            <span className="muted"> · {age(page.updatedAt)}</span>
            {snippet === null ? null : <div className="wiki-snippet muted">{snippet}</div>}
          </li>
        ))}
      </ul>
      {rows.length === 0 && !loading ? (
        <p className="muted">{query === '' ? 'No pages yet.' : `Nothing found for “${query}”.`}</p>
      ) : null}
    </>
  );
}

function linkText(l: LinkView): string {
  const what =
    l.role === 'source' && l.direction === 'out'
      ? 'Made from'
      : l.role === 'uses' && l.direction === 'in'
        ? 'Used by'
        : l.role === 'supersedes'
          ? l.direction === 'out'
            ? 'Replaces'
            : 'Replaced by'
          : l.role;
  return `${what} ${l.deleted ? `deleted ${l.kind}` : l.kind}`;
}

function linkHref(l: LinkView): string | null {
  if (l.deleted) return null;
  if (l.kind === 'task') return hrefFor({ page: 'task', taskId: l.id });
  if (l.kind === 'wiki') return hrefFor({ page: 'wiki', pageId: l.id });
  return null;
}

function WikiView(props: { id: string }) {
  const shown = useQuery('wiki.show', { id: props.id }, []);
  const page: Page | undefined = shown.data?.page;
  return (
    <>
      <p>
        <a href={hrefFor({ page: 'wiki', pageId: null })}>← Wiki</a>
      </p>
      <ErrorLine error={shown.error} />
      {page === undefined ? null : (
        <article className={page.state === 'superseded' ? 'wiki-page superseded' : 'wiki-page'}>
          <h2>{page.title}</h2>
          <p className="muted mono">
            {page.kind} · by {page.author} · v{page.version} · {age(page.updatedAt)}
            {page.labels.length > 0 ? ` · ${page.labels.join(', ')}` : ''}
          </p>
          {page.state === 'superseded' && page.supersededBy !== null ? (
            <div className="banner warn" role="status">
              Superseded by{' '}
              <a href={hrefFor({ page: 'wiki', pageId: page.supersededBy })}>
                {page.supersededBy.slice(-8)}
              </a>
              : {page.supersededReason}
            </div>
          ) : null}
          <ul className="wiki-links">
            {(shown.data?.links ?? []).map((l) => {
              const href = linkHref(l);
              const label = l.title ?? l.id.slice(-8);
              return (
                <li key={`${l.direction}${l.role}${l.id}`}>
                  {linkText(l)} {href === null ? <span>{label}</span> : <a href={href}>{label}</a>}
                </li>
              );
            })}
          </ul>
          <Markdown source={withoutTitle(page.body, page.title)} />
        </article>
      )}
    </>
  );
}

/** Agents often open the body with `# <title>` again; the page heading already shows it. */
export function withoutTitle(body: string, title: string): string {
  const start = body.trimStart();
  const nl = start.indexOf('\n');
  const first = nl === -1 ? start : start.slice(0, nl);
  return first.trim() === `# ${title.trim()}` ? (nl === -1 ? '' : start.slice(nl + 1)) : body;
}
