import type { Connector, Role } from '@captain/protocol';
import { useEffect, useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

const ROLES: readonly Role[] = ['captain', 'leader', 'worker', 'verifier'];
/** While a sign-in is open in the browser, look for its result this often. */
const POLL_MS = 2000;

/**
 * MCP connectors (§15): servers the daemon signs in to with OAuth for the agents. The sign-in
 * page opens in the person's browser and returns to the daemon; tokens never reach this page.
 */
export function ConnectorsPage() {
  const list = useQuery('connector.list', {}, []);
  const [waiting, setWaiting] = useState(false);
  const items = list.data?.items ?? [];
  const { refetch } = list;

  // Poll only while a sign-in is open and something still waits for one.
  const polling = waiting && items.some((c) => c.state === 'needs_login');

  useEffect(() => {
    if (!polling) return;
    const t = setInterval(refetch, POLL_MS);
    return () => {
      clearInterval(t);
    };
  }, [polling, refetch]);

  return (
    <section className="connectors">
      <h2>Connectors</h2>
      <p className="muted">
        MCP servers Captain signs in to for your agents, such as Jira and Confluence through{' '}
        <span className="mono">https://mcp.atlassian.com/v2/mcp</span>. Agents reach them through
        the daemon and never see a token. What an agent may do there is what the account you sign in
        with may do.
      </p>
      <ErrorLine error={list.error} />
      <ul className="connector-list">
        {items.map((c) => (
          <ConnectorRow
            key={c.name}
            connector={c}
            onChanged={refetch}
            onLoginStarted={() => {
              setWaiting(true);
            }}
          />
        ))}
      </ul>
      {items.length === 0 && !list.loading ? <p className="muted">No connectors yet.</p> : null}
      <AddConnector onAdded={refetch} />
    </section>
  );
}

function ConnectorRow(props: {
  connector: Connector;
  onChanged: () => void;
  onLoginStarted: () => void;
}) {
  const { connector: c, onChanged, onLoginStarted } = props;
  const login = useMutation('connector.login');
  const set = useMutation('connector.set');
  const remove = useMutation('connector.remove');
  const complete = useMutation('connector.complete');
  const [started, setStarted] = useState(false);
  const [landed, setLanded] = useState('');
  const [approve, setApprove] = useState(c.autoApprove.join(', '));
  const approveList = approve
    .split(/[\s,]+/)
    .map((x) => x.trim())
    .filter((x) => x !== '');
  const saveApprove = async () => {
    if ((await set.mutate({ name: c.name, autoApprove: approveList })) !== undefined) onChanged();
  };

  const finish = async () => {
    if ((await complete.mutate({ url: landed.trim() })) === undefined) return;
    setLanded('');
    setStarted(false);
    onChanged();
  };

  const connect = async () => {
    const r = await login.mutate({ name: c.name });
    if (r === undefined) return;
    // Electron asks before opening it in the browser; the browser version opens a tab.
    window.open(r.authorizeUrl, '_blank', 'noopener');
    setStarted(true);
    onLoginStarted();
  };

  const toggle = async (role: Role) => {
    const roles = c.roles.includes(role) ? c.roles.filter((r) => r !== role) : [...c.roles, role];
    if ((await set.mutate({ name: c.name, roles })) !== undefined) onChanged();
  };

  return (
    <li className="connector">
      <div className="connector-head">
        <strong>{c.name}</strong> <span className="mono muted">{c.url}</span>{' '}
        <span className={`connector-state ${c.state}`}>
          {c.state === 'needs_login' ? 'not signed in' : c.state}
        </span>
      </div>
      {c.lastError === null ? null : <div className="error-line">{c.lastError}</div>}
      <div className="connector-roles">
        Used by:
        {ROLES.map((r) => (
          <label key={r}>
            <input
              type="checkbox"
              checked={c.roles.includes(r)}
              disabled={set.pending}
              onChange={() => void toggle(r)}
            />{' '}
            {r}
          </label>
        ))}
      </div>
      <div className="connector-approve">
        <label>
          Run without asking (tool names; every other tool asks you in Needs you):
          <input
            className="mono"
            placeholder="e.g. searchJiraIssuesUsingJql, getJiraIssue"
            value={approve}
            onChange={(e) => {
              setApprove(e.target.value);
            }}
          />
        </label>
        <button
          className="btn"
          disabled={set.pending || approveList.join(',') === c.autoApprove.join(',')}
          onClick={() => void saveApprove()}
        >
          Save
        </button>
      </div>
      <div className="connector-actions">
        <button className="btn" disabled={login.pending} onClick={() => void connect()}>
          {c.state === 'connected' ? 'Sign in again' : 'Sign in'}
        </button>
        <button
          className="btn"
          disabled={remove.pending}
          onClick={() =>
            void remove
              .mutate(
                { name: c.name },
                {
                  title: `Remove connector ${c.name}?`,
                  body: 'Its tokens are deleted and agents lose its tools. Using it again means signing in again.',
                  action: 'Remove',
                },
              )
              .then((r) => {
                if (r !== undefined) onChanged();
              })
          }
        >
          Remove
        </button>
      </div>
      {started && c.state !== 'connected' ? (
        <div className="connector-paste">
          <p className="muted">
            Signed in on another device? Its browser lands on a 127.0.0.1 page that won&apos;t load.
            Paste that page&apos;s address here.
          </p>
          <input
            className="mono"
            placeholder="http://127.0.0.1:…/oauth/callback?code=…&state=…"
            value={landed}
            onChange={(e) => {
              setLanded(e.target.value);
            }}
          />
          <button
            className="btn"
            disabled={complete.pending || landed.trim() === ''}
            onClick={() => void finish()}
          >
            Finish sign-in
          </button>
        </div>
      ) : null}
      <ErrorLine error={login.error ?? set.error ?? remove.error ?? complete.error} />
    </li>
  );
}

function AddConnector(props: { onAdded: () => void }) {
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const add = useMutation('connector.add');
  const submit = async () => {
    const r = await add.mutate({ name: name.trim(), url: url.trim() });
    if (r === undefined) return;
    setName('');
    setUrl('');
    props.onAdded();
  };
  return (
    <form
      className="add-connector"
      onSubmit={(e) => {
        e.preventDefault();
        void submit();
      }}
    >
      <input
        aria-label="Connector name"
        placeholder="name, e.g. atlassian"
        value={name}
        maxLength={32}
        onChange={(e) => {
          setName(e.target.value);
        }}
      />
      <input
        aria-label="MCP server URL"
        placeholder="https://mcp.atlassian.com/v2/mcp"
        value={url}
        onChange={(e) => {
          setUrl(e.target.value);
        }}
      />
      <button type="submit" className="btn" disabled={add.pending || name === '' || url === ''}>
        Add
      </button>
      <ErrorLine error={add.error} />
    </form>
  );
}
