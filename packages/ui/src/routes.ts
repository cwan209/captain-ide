import { useEffect, useState } from 'react';

/**
 * Hash routes: they work unchanged under Electron's app protocol, the daemon's web server and the
 * dev server, with no server-side routing in any shell.
 */
export type Route = { page: 'home' } | { page: 'task'; taskId: string } | { page: 'connectors' };

const TASK = /^#\/task\/([a-z]{1,2}_[0-9a-f]{4,32})$/;

export function parseRoute(hash: string): Route {
  const m = TASK.exec(hash);
  if (m?.[1] !== undefined) return { page: 'task', taskId: m[1] };
  if (hash === '#/connectors') return { page: 'connectors' };
  return { page: 'home' };
}

export function hrefFor(route: Route): string {
  switch (route.page) {
    case 'home':
      return '#/';
    case 'task':
      return `#/task/${route.taskId}`;
    case 'connectors':
      return '#/connectors';
  }
}

export function navigate(route: Route): void {
  window.location.hash = hrefFor(route);
}

export function useRoute(): Route {
  const [route, setRoute] = useState(() => parseRoute(window.location.hash));
  useEffect(() => {
    const on = () => {
      setRoute(parseRoute(window.location.hash));
    };
    window.addEventListener('hashchange', on);
    return () => {
      window.removeEventListener('hashchange', on);
    };
  }, []);
  return route;
}
