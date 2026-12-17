import type { ReactNode } from 'react';

/**
 * PLAN.md, read-only (§9.5, #162): the few blocks plan.get generates and Captain writes. React
 * elements only, never innerHTML, so plan text can't inject markup; links only for http(s).
 */
export function Markdown(props: { source: string }) {
  return <div className="markdown">{blocks(props.source)}</div>;
}

function blocks(src: string): ReactNode[] {
  const out: ReactNode[] = [];
  const lines = src.replace(/\n$/, '').split('\n');
  let i = 0;
  const key = () => `b${String(out.length)}`;
  while (i < lines.length) {
    const line = lines[i] ?? '';
    if (/^\s*```/.test(line)) {
      const body: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```/.test(lines[i] ?? '')) body.push(lines[i++] ?? '');
      i++;
      out.push(<pre key={key()}>{body.join('\n')}</pre>);
      continue;
    }
    const h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      const level = Math.min(4, (h[1] ?? '#').length);
      const Tag = (['h1', 'h2', 'h3', 'h4'] as const)[level - 1] ?? 'h4';
      out.push(<Tag key={key()}>{inline(h[2] ?? '')}</Tag>);
      i++;
      continue;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      out.push(<hr key={key()} />);
      i++;
      continue;
    }
    if (/^\s*([-*+]|\d+[.)])\s+/.test(line)) {
      const ordered = /^\s*\d/.test(line);
      const items: string[] = [];
      while (i < lines.length && /^\s*([-*+]|\d+[.)])\s+/.test(lines[i] ?? ''))
        items.push((lines[i++] ?? '').replace(/^\s*([-*+]|\d+[.)])\s+/, ''));
      const lis = items.map((t, j) => <li key={j}>{inline(t)}</li>);
      out.push(ordered ? <ol key={key()}>{lis}</ol> : <ul key={key()}>{lis}</ul>);
      continue;
    }
    if (/^>\s?/.test(line)) {
      const q: string[] = [];
      while (i < lines.length && /^>\s?/.test(lines[i] ?? ''))
        q.push((lines[i++] ?? '').replace(/^>\s?/, ''));
      out.push(<blockquote key={key()}>{inline(q.join(' '))}</blockquote>);
      continue;
    }
    if (line.trim() === '') {
      i++;
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && (lines[i] ?? '').trim() !== '' && !isBlockStart(lines[i] ?? ''))
      para.push(lines[i++] ?? '');
    out.push(<p key={key()}>{inline(para.join(' '))}</p>);
  }
  return out;
}

function isBlockStart(line: string): boolean {
  return /^\s*```|^#{1,6}\s|^>\s?|^\s*([-*+]|\d+[.)])\s+/.test(line);
}

export function inline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  const re =
    /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)|(?<![\w*])[_*]([^_*]+?)[_*](?![\w*])/g;
  let at = 0;
  for (const m of text.matchAll(re)) {
    if (m.index > at) out.push(text.slice(at, m.index));
    const k = String(m.index);
    if (m[1] !== undefined) out.push(<strong key={k}>{m[1]}</strong>);
    else if (m[2] !== undefined) out.push(<code key={k}>{m[2]}</code>);
    else if (m[3] !== undefined) {
      const href = m[4] ?? '';
      out.push(
        /^https?:\/\//.test(href) ? (
          <a key={k} href={href} target="_blank" rel="noreferrer">
            {m[3]}
          </a>
        ) : (
          m[3]
        ),
      );
    } else if (m[5] !== undefined) out.push(<em key={k}>{m[5]}</em>);
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}
