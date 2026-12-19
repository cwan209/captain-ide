import type { TransportStatus } from '@captain/protocol';
import { useTransportStatus } from './api/useStatus.ts';
import { ConnectorsPage } from './features/connectors/ConnectorsPage.tsx';
import { HomePage } from './features/home/HomePage.tsx';
import { TaskDetail } from './features/task-detail/TaskDetail.tsx';
import { WikiPage } from './features/wiki/WikiPage.tsx';
import { useRoute } from './routes.ts';

export function App() {
  const route = useRoute();
  const status = useTransportStatus();
  return (
    <div className="app">
      <header className="topbar">
        <a className="brand mono" href="#/">
          captain
        </a>
        <nav>
          <a className={route.page === 'home' ? 'nav on' : 'nav'} href="#/">
            Tasks
          </a>
          <a className={route.page === 'connectors' ? 'nav on' : 'nav'} href="#/connectors">
            Connectors
          </a>
          <a className={route.page === 'wiki' ? 'nav on' : 'nav'} href="#/wiki">
            Wiki
          </a>
        </nav>
        {route.page === 'task' ? (
          <span className="crumb mono">
            <a href="#/">tasks</a> / {route.taskId.slice(-8)}
          </span>
        ) : null}
        <StatusPill status={status} />
      </header>
      <StatusBanner status={status} />
      <main className="page">
        {route.page === 'home' ? (
          <HomePage />
        ) : route.page === 'connectors' ? (
          <ConnectorsPage />
        ) : route.page === 'wiki' ? (
          <WikiPage key={route.pageId ?? ''} pageId={route.pageId} />
        ) : (
          <TaskDetail key={route.taskId} taskId={route.taskId} />
        )}
      </main>
    </div>
  );
}

function StatusPill(props: { status: TransportStatus }) {
  const { status } = props;
  const text =
    status.state === 'connected'
      ? `daemon · epoch ${status.daemonEpoch}`
      : status.state === 'version_mismatch'
        ? 'version mismatch'
        : status.state;
  const tone =
    status.state === 'connected' ? 'ok' : status.state === 'connecting' ? 'muted' : 'bad';
  return (
    <span className="status-pill" data-state={status.state}>
      <span className={`dot ${tone}`} />
      {text}
    </span>
  );
}

/** Shown while the UI can't trust what it displays (§7.7). */
function StatusBanner(props: { status: TransportStatus }) {
  const { status } = props;
  switch (status.state) {
    case 'connected':
    case 'connecting':
      return null;
    case 'disconnected':
      return (
        <div className="banner bad" role="status">
          Daemon unreachable. Retrying in {Math.ceil(status.retryInMs / 1000)}s. What you see may be
          out of date; agents keep running.
          {status.hint === undefined ? null : <div className="banner-hint">{status.hint}</div>}
        </div>
      );
    case 'version_mismatch':
      return (
        <div className="banner bad" role="status">
          This window ({status.clientBuild}) and the daemon ({status.daemonBuild}) are different
          builds. Restart the app after the update finishes.
        </div>
      );
  }
}
