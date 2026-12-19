import type { BrowserTab, ParamsOf } from '@captain/protocol';
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type WheelEvent,
} from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { useQuery } from '../../api/useQuery.ts';
import { shortId } from '../../shared/format.ts';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';
import { useTransport } from '../../transport/context.tsx';

/** Keys the page gets as key events; everything printable goes in as text. */
const SPECIAL_KEYS = new Set([
  'Enter',
  'Backspace',
  'Tab',
  'Escape',
  'Delete',
  'ArrowLeft',
  'ArrowUp',
  'ArrowRight',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
]);

const modifiers = (e: { altKey: boolean; ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }) =>
  (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.metaKey ? 4 : 0) | (e.shiftKey ? 8 : 0);

/**
 * The tree's shared browser (TECH_DESIGN §20.1): the daemon's Chrome as a screencast drawn on a
 * canvas. Watching is free; a click or key in the canvas takes the browser over, and agents' actions
 * are refused until "Hand back". It is a picture of the page: no native text selection or file
 * pickers; "Open in Chrome" hands the URL to the person's own browser (without the tree's logins).
 */
export function BrowserPane(props: { taskId: string }) {
  const { taskId } = props;
  const list = useQuery('browser.list', { taskId }, ['task']);
  const session = list.data?.session;
  const tabs = session?.tabs ?? [];
  const [picked, setPicked] = useState<string | null>(null);
  const tab = tabs.find((t) => t.id === picked) ?? tabs.at(-1);

  if (list.error !== undefined) return <ErrorLine error={list.error} />;
  if (session === undefined) return null;
  return (
    <section className="browser-pane" aria-label="Browser">
      <header className="pane-head">
        <span>Browser</span>
        <span className="badge">{session.state}</span>
        {session.headed ? <span className="badge">window</span> : null}
        <span className="muted">
          agents may act on localhost
          {session.allowHosts.length === 0 ? '' : `, ${session.allowHosts.join(', ')}`}
        </span>
      </header>
      {tabs.length === 0 ? (
        <OpenBar taskId={taskId} />
      ) : (
        <>
          <div className="tab-strip" role="tablist">
            {tabs.map((t) => (
              <button
                key={t.id}
                type="button"
                role="tab"
                aria-selected={t.id === tab?.id}
                className={t.id === tab?.id ? 'chip on' : 'chip'}
                title={t.url}
                onClick={() => {
                  setPicked(t.id);
                }}
              >
                {t.title === '' ? shortId(t.id) : t.title.slice(0, 24)}
                <span className="muted"> {t.runId === null ? 'you' : shortId(t.runId)}</span>
              </button>
            ))}
          </div>
          {tab === undefined ? null : (
            <Screen key={tab.id} taskId={taskId} tab={tab} control={session.control} />
          )}
        </>
      )}
    </section>
  );
}

function OpenBar(props: { taskId: string }) {
  const open = useMutation('browser.open');
  const [url, setUrl] = useState('http://localhost:');
  return (
    <form
      className="row"
      onSubmit={(e) => {
        e.preventDefault();
        void open.mutate({ taskId: props.taskId, url });
      }}
    >
      <input
        className="input mono"
        value={url}
        aria-label="Address"
        onChange={(e) => {
          setUrl(e.target.value);
        }}
      />
      <button className="btn small" type="submit" disabled={open.pending}>
        Open
      </button>
      <ErrorLine error={open.error} />
    </form>
  );
}

interface Shown {
  seq: number;
  width: number;
  height: number;
  url: string;
  title: string;
  control: 'agent' | 'user';
  agentActing: boolean;
}

function Screen(props: { taskId: string; tab: BrowserTab; control: 'agent' | 'user' }) {
  const { taskId, tab } = props;
  const transport = useTransport();
  const canvas = useRef<HTMLCanvasElement | null>(null);
  const [shown, setShown] = useState<Shown | null>(null);
  const [error, setError] = useState<string | null>(null);
  const takeover = useMutation('browser.takeover');
  const release = useMutation('browser.release');
  const goto = useMutation('browser.goto');
  const [address, setAddress] = useState(tab.url);
  const lastMove = useRef(0);

  // Poll for frames: the daemon answers a connection's calls in order, so a waiting call would
  // hold up every other request of the page (inputs included). ~15 polls a second, frames only
  // when the page changed.
  useEffect(() => {
    // An object, so the loop sees the cleanup's write after each await.
    const live = { on: true };
    const alive = () => live.on;
    let after = 0;
    const loop = async () => {
      while (alive()) {
        try {
          const f = await transport.call('browser.frame', { tab: tab.id, after });
          if (!alive()) break;
          setError(null);
          if (f.data !== '' && canvas.current !== null) {
            const bytes = Uint8Array.from(atob(f.data), (c) => c.charCodeAt(0));
            const bitmap = await createImageBitmap(new Blob([bytes], { type: 'image/jpeg' }));
            const c = canvas.current;
            c.width = bitmap.width;
            c.height = bitmap.height;
            c.getContext('2d')?.drawImage(bitmap, 0, 0);
            bitmap.close();
            after = f.seq;
          }
          if (f.data === '') await new Promise((r) => setTimeout(r, 66));
          // A poll with no new frame carries no size: keep the last one (clicks map through it).
          setShown((prev) => ({
            seq: f.seq,
            width: f.data === '' ? (prev?.width ?? 0) : f.width,
            height: f.data === '' ? (prev?.height ?? 0) : f.height,
            url: f.url,
            title: f.title,
            control: f.control,
            agentActing: f.agentActing,
          }));
        } catch (e) {
          setError(e instanceof Error ? e.message : String(e));
          await new Promise((r) => setTimeout(r, 1000));
        }
      }
    };
    void loop();
    return () => {
      live.on = false;
    };
  }, [transport, tab.id]);

  const control = shown?.control ?? props.control;

  const send = (event: ParamsOf<'browser.input'>['event']) => {
    transport.call('browser.input', { tab: tab.id, event }).catch((e: unknown) => {
      setError(e instanceof Error ? e.message : String(e));
    });
  };

  // Canvas pixels → the page's CSS pixels (the frame may be scaled down).
  const at = (e: MouseEvent | WheelEvent) => {
    const c = canvas.current;
    if (c === null || shown === null || shown.width === 0) return { x: 0, y: 0 };
    const r = c.getBoundingClientRect();
    return {
      x: ((e.clientX - r.left) / r.width) * shown.width,
      y: ((e.clientY - r.top) / r.height) * shown.height,
    };
  };

  const mouse = (type: 'mousePressed' | 'mouseReleased' | 'mouseMoved', e: MouseEvent) => {
    if (type === 'mouseMoved') {
      // Hover only matters while the person drives; at most ~30 moves a second.
      if (control !== 'user' || Date.now() - lastMove.current < 33) return;
      lastMove.current = Date.now();
    }
    const button =
      type === 'mouseMoved'
        ? 'none'
        : e.button === 2
          ? 'right'
          : e.button === 1
            ? 'middle'
            : 'left';
    send({
      kind: 'mouse',
      type,
      ...at(e),
      button,
      clickCount: type === 'mouseMoved' ? 0 : e.detail,
    });
  };

  const key = (type: 'keyDown' | 'keyUp', e: KeyboardEvent) => {
    // The page gets the keys, not the app's shortcuts.
    e.stopPropagation();
    if (e.metaKey && type === 'keyDown' && (e.key === 'v' || e.key === 'c')) return;
    e.preventDefault();
    if (SPECIAL_KEYS.has(e.key)) {
      send({ kind: 'key', type, key: e.key, code: e.code, modifiers: modifiers(e) });
    } else if (type === 'keyDown' && e.key.length === 1 && !e.ctrlKey && !e.metaKey) {
      send({ kind: 'text', text: e.key });
    }
  };

  return (
    <div className="browser-screen">
      <div className="row browser-bar">
        <form
          className="row grow"
          onSubmit={(e) => {
            e.preventDefault();
            void goto.mutate({ tab: tab.id, url: address });
          }}
        >
          <input
            className="input mono grow"
            aria-label="Address"
            value={address}
            onChange={(e) => {
              setAddress(e.target.value);
            }}
          />
        </form>
        {control === 'user' ? (
          <button
            className="btn small primary"
            type="button"
            onClick={() => void release.mutate({ taskId })}
          >
            Hand back to agents
          </button>
        ) : (
          <button
            className="btn small"
            type="button"
            onClick={() => void takeover.mutate({ taskId })}
          >
            Take over
          </button>
        )}
        <a
          className="btn small"
          href={shown?.url ?? tab.url}
          target="_blank"
          rel="noopener noreferrer"
        >
          Open in Chrome
        </a>
      </div>
      <div className="row browser-status">
        {control === 'user' ? (
          <span className="badge live">You are driving: agents wait</span>
        ) : shown?.agentActing === true ? (
          <span className="badge live">Agent is acting</span>
        ) : (
          <span className="badge">agents may act</span>
        )}
        <span className="muted mono">{shown?.url ?? tab.url}</span>
      </div>
      <ErrorLine error={goto.error ?? takeover.error ?? release.error} />
      {error === null ? null : <div className="error-line">{error}</div>}
      <canvas
        ref={canvas}
        className="browser-canvas"
        tabIndex={0}
        aria-label={`Page: ${shown?.title ?? tab.title}`}
        onMouseDown={(e) => {
          e.currentTarget.focus();
          mouse('mousePressed', e);
        }}
        onMouseUp={(e) => {
          mouse('mouseReleased', e);
        }}
        onMouseMove={(e) => {
          mouse('mouseMoved', e);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
        }}
        onWheel={(e) => {
          send({ kind: 'wheel', ...at(e), deltaX: e.deltaX, deltaY: e.deltaY });
        }}
        onKeyDown={(e) => {
          key('keyDown', e);
        }}
        onKeyUp={(e) => {
          key('keyUp', e);
        }}
        onPaste={(e) => {
          const text = e.clipboardData.getData('text');
          if (text !== '') send({ kind: 'text', text: text.slice(0, 4096) });
        }}
      />
    </div>
  );
}
