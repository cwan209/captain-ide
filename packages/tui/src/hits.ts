/**
 * What a mouse click can land on. Views register a rectangle per target while they draw; the app
 * looks the click up in the last frame, newest registration first (a row wins over its panel).
 */
export type HitTarget =
  | { kind: 'home-focus'; focus: 'needs' | 'chat' | 'tasks' | 'tree' | 'links' }
  | { kind: 'task-focus'; focus: 'tree' | 'term' | 'links' }
  | { kind: 'tab'; tab: 'task' | 'plan' }
  | { kind: 'plan-focus'; focus: 'md' | 'tree' }
  | { kind: 'plan-row'; index: number }
  | { kind: 'node'; id: string }
  | { kind: 'top'; id: string }
  | { kind: 'needs'; index: number }
  | { kind: 'link'; index: number }
  | { kind: 'home' }
  | { kind: 'menu'; index: number };

export interface Hit {
  x: number;
  y: number;
  w: number;
  h: number;
  target: HitTarget;
}

export function hitAt(hits: readonly Hit[], x: number, y: number): HitTarget | null {
  for (let i = hits.length - 1; i >= 0; i--) {
    const h = hits[i];
    if (h && x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h) return h.target;
  }
  return null;
}
