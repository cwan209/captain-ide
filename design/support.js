/*
 * support.js: a small local stand-in for the Claude Design canvas runtime,
 * so the *.dc.html artboards open straight from disk (file://) in a browser.
 *
 * It covers what these artboards use: <x-dc> templates, <helmet>,
 * {{ path }} holes, <sc-for>, <sc-if>, on* event bindings, and a
 * `class Component extends DCLogic` with state / setState.
 * It is not the real runtime; the canvas on claude.ai remains the reference.
 */
(function () {
  'use strict';

  class DCLogic {
    constructor(props) { this.props = props || {}; this.state = {}; }
    setState(patch, cb) {
      const next = typeof patch === 'function' ? patch(this.state, this.props) : patch;
      this.state = Object.assign({}, this.state, next || {});
      schedule(cb);
    }
    forceUpdate(cb) { schedule(cb); }
  }
  window.DCLogic = DCLogic;

  let inst = null, tpl = null, host = null, pending = false, cbs = [];
  function schedule(cb) {
    if (cb) cbs.push(cb);
    if (pending) return;
    pending = true;
    Promise.resolve().then(() => { pending = false; render(); const c = cbs; cbs = []; c.forEach((f) => f()); });
  }

  const HOLE = /\{\{\s*([^}]*?)\s*\}\}/g;
  const WHOLE = /^\s*\{\{\s*([^}]*?)\s*\}\}\s*$/;
  const SVG_NS = 'http://www.w3.org/2000/svg';

  function lookup(expr, scope) {
    if (expr === 'true') return true;
    if (expr === 'false') return false;
    if (expr === 'null') return null;
    if (expr === 'undefined') return undefined;
    if (/^-?\d+(\.\d+)?$/.test(expr)) return Number(expr);
    if (/^(['"]).*\1$/.test(expr)) return expr.slice(1, -1);
    const parts = expr.split('.');
    let v;
    for (let i = scope.length - 1; i >= 0; i--) {
      if (scope[i] && Object.prototype.hasOwnProperty.call(scope[i], parts[0])) { v = scope[i][parts[0]]; break; }
    }
    for (let i = 1; i < parts.length && v != null; i++) v = v[parts[i]];
    return v;
  }
  function interp(str, scope) {
    return str.replace(HOLE, (_, e) => { const v = lookup(e, scope); return v == null || v === false ? '' : String(v); });
  }

  const EVENT_MAP = { doubleclick: 'dblclick' };
  function eventName(attr, el) {
    let n = attr.slice(2).toLowerCase();
    if (n === 'change') {
      const tag = el.tagName.toLowerCase();
      const type = (el.getAttribute('type') || '').toLowerCase();
      if (tag === 'textarea' || (tag === 'input' && type !== 'checkbox' && type !== 'radio')) n = 'input';
    }
    return EVENT_MAP[n] || n;
  }

  function renderNodes(nodes, scope, out, key, isSvg) {
    nodes.forEach((n, i) => renderNode(n, scope, out, key + '.' + i, isSvg));
  }

  function renderNode(n, scope, out, key, isSvg) {
    if (n.nodeType === 3) { out.appendChild(document.createTextNode(interp(n.nodeValue, scope))); return; }
    if (n.nodeType !== 1) return;
    const tag = n.tagName.toLowerCase();
    const kids = Array.from(n.childNodes);
    if (tag === 'sc-for') {
      const m = WHOLE.exec(n.getAttribute('list') || '');
      const list = m ? lookup(m[1], scope) : null;
      const as = n.getAttribute('as') || 'item';
      (Array.isArray(list) ? list : []).forEach((item, idx) => {
        const s = {}; s[as] = item; s.$index = idx;
        renderNodes(kids, scope.concat([s]), out, key + '[' + idx + ']', isSvg);
      });
      return;
    }
    if (tag === 'sc-if') {
      const m = WHOLE.exec(n.getAttribute('value') || '');
      if (m ? lookup(m[1], scope) : false) renderNodes(kids, scope, out, key, isSvg);
      return;
    }
    if (tag === 'helmet') return;
    const svg = isSvg || tag === 'svg';
    const el = svg ? document.createElementNS(SVG_NS, n.tagName) : document.createElement(tag);
    el.setAttribute('data-dck', key);
    let valueProp;
    Array.from(n.attributes).forEach((a) => {
      if (a.name.indexOf('hint-') === 0) return;
      const whole = WHOLE.exec(a.value);
      if (/^on[a-z]/i.test(a.name) && a.name.length > 2) {
        const fn = whole ? lookup(whole[1], scope) : null;
        if (typeof fn === 'function') el.addEventListener(eventName(a.name, n), fn);
        return;
      }
      const v = whole ? lookup(whole[1], scope) : interp(a.value, scope);
      if (a.name === 'value' && /^(input|textarea|select)$/.test(tag)) { valueProp = v; return; }
      if (a.name === 'checked' || a.name === 'disabled' || a.name === 'selected') {
        if (whole ? !!v : true) el.setAttribute(a.name, '');
        return;
      }
      if (v == null || v === false) return;
      el.setAttribute(a.name, v === true ? '' : String(v));
    });
    renderNodes(tag === 'template' ? Array.from(n.content.childNodes) : kids, scope, el, key, svg);
    out.appendChild(el);
    if (valueProp !== undefined) el.value = valueProp == null ? '' : String(valueProp);
  }

  function render() {
    if (!inst || !tpl) return;
    const vals = inst.renderVals ? inst.renderVals() || {} : {};
    const active = document.activeElement;
    const aKey = active && active.getAttribute ? active.getAttribute('data-dck') : null;
    let sel = null;
    try { if (aKey && active.selectionStart != null) sel = [active.selectionStart, active.selectionEnd]; } catch (e) { sel = null; }
    const scrolls = Array.from(host.querySelectorAll('[data-dck]')).filter((e) => e.scrollTop || e.scrollLeft)
      .map((e) => [e.getAttribute('data-dck'), e.scrollTop, e.scrollLeft]);
    const frag = document.createDocumentFragment();
    renderNodes(tpl, [vals], frag, 'r', false);
    host.replaceChildren(frag);
    scrolls.forEach(([k, t, l]) => { const e = host.querySelector('[data-dck="' + k + '"]'); if (e) { e.scrollTop = t; e.scrollLeft = l; } });
    if (aKey) {
      const e = host.querySelector('[data-dck="' + aKey + '"]');
      if (e) { e.focus(); if (sel) { try { e.setSelectionRange(sel[0], sel[1]); } catch (x) { /* not a text field */ } } }
    }
  }

  function boot() {
    const xdc = document.querySelector('x-dc');
    if (!xdc) return;
    const helmet = xdc.querySelector('helmet');
    if (helmet) Array.from(helmet.childNodes).forEach((c) => { if (c.nodeType === 1) document.head.appendChild(c.cloneNode(true)); });
    tpl = Array.from(xdc.childNodes).filter((c) => !(c.nodeType === 1 && c.tagName.toLowerCase() === 'helmet'));
    host = document.createElement('div');
    host.style.display = 'contents';
    xdc.replaceWith(host);

    const sc = document.querySelector('script[data-dc-script]');
    let props = {};
    try {
      const decl = JSON.parse(sc.getAttribute('data-props') || '{}');
      Object.keys(decl).forEach((k) => { if (k[0] !== '$' && decl[k] && 'default' in decl[k]) props[k] = decl[k].default; });
    } catch (e) { props = {}; }
    const Component = new Function('DCLogic', sc.textContent + '\n;return Component;')(DCLogic);
    inst = new Component(props);
    if (!inst.props) inst.props = props;
    if (!inst.state) inst.state = {};
    render();
    if (typeof inst.componentDidMount === 'function') inst.componentDidMount();
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
  else boot();
})();
