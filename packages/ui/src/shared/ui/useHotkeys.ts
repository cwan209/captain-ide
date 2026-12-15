import { useEffect, useRef } from 'react';

/**
 * Single-key shortcuts for the page (j, k, Enter …). Ignored while typing in a field or a
 * terminal, so a keystroke meant for an agent never triggers navigation.
 */
export function useHotkeys(map: Readonly<Record<string, (e: KeyboardEvent) => void>>): void {
  const ref = useRef(map);
  useEffect(() => {
    ref.current = map;
  });
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const target = e.target;
      if (target instanceof HTMLElement) {
        if (target.isContentEditable || target.closest('input, textarea, select, .xterm') !== null)
          return;
      }
      const fn = ref.current[e.key];
      if (fn !== undefined) {
        e.preventDefault();
        fn(e);
      }
    };
    window.addEventListener('keydown', on);
    return () => {
      window.removeEventListener('keydown', on);
    };
  }, []);
}
