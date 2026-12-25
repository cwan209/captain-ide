// Runs in a world of its own: the page sees neither these names nor the way to the app. While
// `quollPicking` is true, the element under the pointer is outlined and a click is told to the app
// instead of the page.
// The app may have set it before this runs.
globalThis.quollPicking ??= false;
(() => {
  const box = document.createElement('div');
  box.style.cssText =
    'position:fixed;z-index:2147483647;pointer-events:none;box-sizing:border-box;' +
    'border:2px solid #7c5cff;background:rgb(124 92 255 / 12%)';
  // A frame keeps its clicks to itself and a disabled button gets none, so what is below them gets
  // them, and `under` looks for them again.
  const DEAF = 'iframe,object,embed,:disabled';
  const deaf = document.createElement('style');
  deaf.textContent = `:is(${DEAF}){pointer-events:none!important}`;
  const under = ({ target, clientX: x, clientY: y }) => {
    const hit = [...target.querySelectorAll(DEAF)].filter((e) => {
      const { left, top, right, bottom } = e.getBoundingClientRect();
      return left <= x && x < right && top <= y && y < bottom;
    });
    return hit.at(-1) ?? target;
  };

  const only = (path) => document.querySelectorAll(path).length === 1;
  const step = (element) => {
    const name = CSS.escape(element.localName);
    const alike = [...(element.parentElement?.children ?? [])].filter(
      (e) => e.localName === element.localName,
    );
    return alike.length > 1 ? `${name}:nth-of-type(${alike.indexOf(element) + 1})` : name;
  };
  const path = (element) => {
    const steps = [];
    for (let e = element; e; e = e.parentElement) {
      const id = e.id ? `#${CSS.escape(e.id)}` : '';
      if (id && only(id)) return [id, ...steps].join('>');
      steps.unshift(step(e));
    }
    return steps.join('>');
  };
  const share = (at, from, size) =>
    size > 0 ? Math.min(1000, Math.max(0, Math.round(((at - from) / size) * 1000))) : 500;

  const tell = (event) => {
    if (!(event.target instanceof Element)) return;
    let element = under(event);
    let at = path(element);
    // The app takes no longer one.
    while (at.length > 1000 && element.parentElement) {
      element = element.parentElement;
      at = path(element);
    }
    const { left, top, width, height } = element.getBoundingClientRect();
    const text = (element.innerText ?? element.textContent ?? '').replace(/\s+/g, ' ').trim();
    const picked = {
      at,
      x: share(event.clientX, left, width),
      y: share(event.clientY, top, height),
      text: [...text].slice(0, 300).join(''),
    };
    globalThis.webkit.messageHandlers.quollPick.postMessage(JSON.stringify(picked));
  };

  const PRESSES = [
    'pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'dblclick', 'auxclick',
    'contextmenu', 'dragstart',
  ];
  for (const kind of PRESSES) {
    addEventListener(
      kind,
      (event) => {
        if (!globalThis.quollPicking || !event.isTrusted) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (kind === 'click') tell(event);
      },
      true,
    );
  }
  addEventListener(
    'pointermove',
    (event) => {
      if (!globalThis.quollPicking || !(event.target instanceof Element)) return box.remove();
      const { left, top, width, height } = under(event).getBoundingClientRect();
      Object.assign(box.style, {
        left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px`,
      });
      // Beside the body, so that no path to an element changes.
      if (!box.isConnected) document.documentElement.append(deaf, box);
    },
    true,
  );
  addEventListener('scroll', () => box.remove(), true);
  globalThis.quollSwitched = () => {
    box.remove();
    deaf.remove();
    if (globalThis.quollPicking) document.documentElement?.append(deaf);
  };
  document.addEventListener('pointerleave', () => box.remove(), true);
})();
