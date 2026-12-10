(function () {
  'use strict';
  // X6 page runtime. The host adds this script to the served copy of each HTML file only: the saved files never contain it.
  // It is idle until the host sends {"mode":true}. Messages to the host are "designllm.edit " + JSON.
  var PANEL_PROPS = ['font-family', 'font-size', 'font-weight', 'color', 'background-color', 'width', 'height', 'margin', 'padding',
    'text-align', 'display', 'flex-direction', 'justify-content', 'align-items', 'gap'];
  var ROOT_TAGS = { html: true, head: true, body: true };
  var VOID_TAGS = { area: true, base: true, br: true, col: true, embed: true, hr: true, img: true, input: true, link: true, meta: true,
    param: true, source: true, track: true, wbr: true };
  var NONCE = '__DLT_EDIT_NONCE__';
  var _webview = window.chrome && window.chrome.webview;
  var _postMessage = _webview && typeof _webview.postMessage === 'function' ? _webview.postMessage.bind(_webview) : null;
  var _addWebMessageListener = _webview && typeof _webview.addEventListener === 'function' ? _webview.addEventListener.bind(_webview) : null;
  // Built-ins captured before any page script runs, so a page cannot change what the runtime reads or sends by replacing
  // them (a page-defined Object.prototype.toJSON or Element.prototype.getAttribute, for example).
  var _uncurry = Function.prototype.bind.bind(Function.prototype.call);
  var _getAttribute = _uncurry(Element.prototype.getAttribute);
  var _hasAttribute = _uncurry(Element.prototype.hasAttribute);
  var _charCodeAt = _uncurry(String.prototype.charCodeAt);
  var _toLowerCase = _uncurry(String.prototype.toLowerCase);
  var _objectKeys = Object.keys;
  var _isArray = Array.isArray;
  var _jsonParse = JSON.parse;
  var _getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  // Event fields are prototype getters a page could redefine to turn the user's own key or click into another command.
  function getter(proto, name) {
    return _uncurry(_getOwnPropertyDescriptor(proto, name).get);
  }
  var _eventTarget = getter(Event.prototype, 'target');
  var _keyboard = {};
  ['key', 'ctrlKey', 'metaKey', 'shiftKey', 'altKey', 'isComposing', 'keyCode'].forEach(function (name) {
    _keyboard[name] = getter(KeyboardEvent.prototype, name);
  });
  var HEX = '0123456789abcdef';
  var active = false;
  var rev = '';
  var hoverEl = null;
  var selEl = null;
  var editing = null;
  var host = null;
  var boxes = null;
  var pending = false;

  // A JSON string literal. Control characters (C0, DEL and C1, which the host refuses raw) and every surrogate are escaped.
  function quote(text) {
    var out = '"';
    for (var i = 0; i < text.length; i++) {
      var c = _charCodeAt(text, i);
      if (c === 34) {
        out += '\\"';
      } else if (c === 92) {
        out += '\\\\';
      } else if (c < 32 || (c >= 0x7f && c <= 0x9f) || (c >= 0xd800 && c <= 0xdfff)) {
        out += '\\u' + HEX[(c >> 12) & 15] + HEX[(c >> 8) & 15] + HEX[(c >> 4) & 15] + HEX[c & 15];
      } else {
        out += text[i];
      }
    }
    return out + '"';
  }

  // JSON for the runtime's own messages: strings, numbers, booleans, null, arrays and own enumerable keys of objects. It never
  // calls toJSON or any other page-replaceable method. Undefined object values are left out, like the built-in serializer.
  function encode(value) {
    if (value === null || value === undefined) return 'null';
    var type = typeof value;
    if (type === 'string') return quote(value);
    if (type === 'boolean') return value ? 'true' : 'false';
    if (type === 'number') return value === value && value !== Infinity && value !== -Infinity ? '' + value : 'null';
    if (type !== 'object') return 'null';
    var out = '';
    var i;
    if (_isArray(value)) {
      for (i = 0; i < value.length; i++) out += (i ? ',' : '') + encode(value[i]);
      return '[' + out + ']';
    }
    var keys = _objectKeys(value);
    for (i = 0; i < keys.length; i++) {
      var item = value[keys[i]];
      if (item === undefined) continue;
      out += (out ? ',' : '') + quote(keys[i]) + ':' + encode(item);
    }
    return '{' + out + '}';
  }

  function post(message) {
    if (!active || !_postMessage) return;
    _postMessage('designllm.edit ' + NONCE + ' ' + encode(message));
  }

  function isOurs(node) {
    return !!node && node.nodeType === 1 && _hasAttribute(node, 'data-dlt-ui');
  }

  // The index of an element among its siblings, not counting the runtime's own overlay.
  function elementIndex(el) {
    var parent = el.parentElement;
    if (!parent) return 0;
    var index = 0;
    for (var i = 0; i < parent.children.length; i++) {
      var child = parent.children[i];
      if (child === el) return index;
      if (!isOurs(child)) index++;
    }
    return index;
  }

  function domPath(el) {
    var parts = [];
    for (var node = el; node && node.nodeType === 1; node = node.parentElement) {
      parts.unshift(node.tagName.toLowerCase() + ':' + elementIndex(node));
    }
    return parts.join('/');
  }

  function findByPath(path) {
    var parts = String(path || '').split('/');
    var head = /^([a-z][a-z0-9-]*):(\d+)$/.exec(parts[0] || '');
    if (!head || head[1] !== 'html' || head[2] !== '0') return null;
    var node = document.documentElement;
    for (var i = 1; i < parts.length; i++) {
      var m = /^([a-z][a-z0-9-]*):(\d+)$/.exec(parts[i]);
      if (!m) return null;
      var want = Number(m[2]);
      var seen = 0;
      var child = null;
      for (var c = node.firstElementChild; c; c = c.nextElementSibling) {
        if (isOurs(c)) continue;
        if (seen === want) {
          child = c;
          break;
        }
        seen++;
      }
      if (!child || child.tagName.toLowerCase() !== m[1]) return null;
      node = child;
    }
    return node;
  }

  function srcOf(el) {
    return _getAttribute(el, 'data-dlt-src') || '';
  }

  // Why an element cannot be edited, or '' when it can: no source element (a script made it), or the same source element
  // is also drawn by a copy (a script cloned it).
  function editability(el) {
    var src = srcOf(el);
    if (!src) return { ok: false, reason: 'script' };
    var all = document.querySelectorAll('[data-dlt-src]');
    var same = 0;
    for (var i = 0; i < all.length; i++) {
      if (srcOf(all[i]) === src) same++;
    }
    return same === 1 ? { ok: true, reason: '' } : { ok: false, reason: 'copy' };
  }

  function textEditable(el) {
    var tag = el.tagName.toLowerCase();
    if (VOID_TAGS[tag] || tag === 'script' || tag === 'style' || tag === 'svg' || tag === 'textarea') return false;
    if (!editability(el).ok) return false;
    for (var n = el.firstChild; n; n = n.nextSibling) {
      if (n.nodeType !== 3) return false;
    }
    return true;
  }

  function siblingOf(el, forward) {
    var node = forward ? el.nextElementSibling : el.previousElementSibling;
    while (node && isOurs(node)) node = forward ? node.nextElementSibling : node.previousElementSibling;
    return node;
  }

  function sides(el, prop) {
    var cs = getComputedStyle(el);
    var values = ['top', 'right', 'bottom', 'left'].map(function (side) { return cs.getPropertyValue(prop + '-' + side); });
    return values.every(function (v) { return v === values[0]; }) ? values[0] : values.join(' ');
  }

  function computedOf(el) {
    var cs = getComputedStyle(el);
    var out = {};
    PANEL_PROPS.forEach(function (prop) {
      out[prop] = prop === 'margin' || prop === 'padding' ? sides(el, prop) : cs.getPropertyValue(prop);
    });
    return out;
  }

  // The sheet's path inside the project, or null when the sheet has no source file (a style element a script added).
  function sheetPath(sheet) {
    var owner = sheet.ownerNode;
    if (!owner) return null;
    if (owner.tagName === 'STYLE') {
      var src = srcOf(owner);
      var cut = src.lastIndexOf(':');
      return cut > 0 ? src.slice(0, cut) : null;
    }
    if (owner.tagName === 'LINK' && sheet.href) {
      try {
        var url = new URL(sheet.href);
        if (url.origin !== location.origin) return null;
        return decodeURIComponent(url.pathname.replace(/^\//, ''));
      } catch (e) {
        return null;
      }
    }
    return null;
  }

  // Approximate specificity: [ids, classes and attributes and pseudo-classes, elements].
  function specificity(selector) {
    var s = String(selector).replace(/\[[^\]]*\]/g, ' [a]').replace(/::[\w-]+(\([^)]*\))?/g, ' e')
      .replace(/:[\w-]+(\([^)]*\))?/g, ' :c');
    var ids = (s.match(/#[\w-]+/g) || []).length;
    var classes = (s.match(/\.[\w-]+|\[a\]|:c/g) || []).length;
    var bare = s.replace(/#[\w-]+|\.[\w-]+/g, ' ');
    var elements = (bare.match(/(^|[\s>+~(])[a-zA-Z][\w-]*/g) || []).length + (s.match(/ e/g) || []).length;
    return [ids, classes, elements];
  }

  function compareSpecificity(a, b) {
    for (var i = 0; i < 3; i++) {
      if (a[i] !== b[i]) return a[i] - b[i];
    }
    return 0;
  }

  // For each panel property: where a change goes. The element's inline style when it already sets the property, or when no
  // rule sets it. The one stylesheet rule that sets it and that no other element uses, when that rule wins the cascade (the
  // specificity order is approximate, ties go to the later rule). Otherwise the inline style.
  function targetsOf(el) {
    var candidates = [];
    var sheets = document.styleSheets;
    for (var s = 0; s < sheets.length; s++) {
      var list = null;
      try {
        list = sheets[s].cssRules;
      } catch (e) {
        list = null;
      }
      if (!list) continue;
      var path = sheetPath(sheets[s]);
      for (var r = 0; r < list.length; r++) {
        var rule = list[r];
        if (rule.type !== 1) continue;
        var matches = false;
        try {
          matches = el.matches(rule.selectorText);
        } catch (e) {
          matches = false;
        }
        if (matches) candidates.push({ rule: rule, path: path, spec: specificity(rule.selectorText) });
      }
    }
    var out = {};
    PANEL_PROPS.forEach(function (prop) {
      if (el.style.getPropertyValue(prop)) {
        out[prop] = { kind: 'inline' };
        return;
      }
      var best = null;
      candidates.forEach(function (c) {
        if (!c.rule.style.getPropertyValue(prop)) return;
        if (!best || compareSpecificity(c.spec, best.spec) >= 0) best = c;
      });
      if (best && best.path && document.querySelectorAll(best.rule.selectorText).length === 1) {
        out[prop] = { kind: 'rule', path: best.path, selector: best.rule.selectorText };
      } else {
        out[prop] = { kind: 'inline' };
      }
    });
    return out;
  }

  function describe(el) {
    var ed = editability(el);
    var tag = el.tagName.toLowerCase();
    var attrs = {};
    ['href', 'src', 'alt', 'title'].forEach(function (name) {
      if (_hasAttribute(el, name)) attrs[name] = _getAttribute(el, name);
    });
    var canText = ed.ok && textEditable(el);
    return {
      kind: 'select',
      rev: rev,
      src: srcOf(el),
      dom: domPath(el),
      tag: tag,
      id: el.id || '',
      cls: _getAttribute(el, 'class') || '',
      editable: ed.ok,
      reason: ed.reason,
      textEditable: canText,
      text: ed.ok ? el.textContent.slice(0, 4000) : '',
      attrs: attrs,
      computed: computedOf(el),
      targets: targetsOf(el),
      canRemove: ed.ok && !ROOT_TAGS[tag],
      canMoveUp: ed.ok && !!siblingOf(el, false),
      canMoveDown: ed.ok && !!siblingOf(el, true)
    };
  }

  function ensureHost() {
    if (host) return;
    host = document.createElement('div');
    host.setAttribute('data-dlt-ui', '');
    host.style.cssText = 'position:fixed;left:0;top:0;width:0;height:0;overflow:visible;pointer-events:none;z-index:2147483647;';
    var root = host.attachShadow({ mode: 'closed' });
    root.innerHTML = '<style>' +
      '.box{position:fixed;box-sizing:border-box;pointer-events:none;display:none;}' +
      '.hover{border:1px dashed #d9480f;}' +
      '.sel{border:2px solid #d9480f;}' +
      '.handle{position:fixed;width:7px;height:7px;margin:-4px 0 0 -4px;background:#fff;border:1.5px solid #d9480f;box-sizing:border-box;pointer-events:none;display:none;}' +
      '.chip{position:fixed;display:none;max-width:320px;padding:2px 6px;border-radius:4px;background:#1c1c1c;color:#fff;' +
      'font:11px/1.4 "Segoe UI",system-ui,sans-serif;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;pointer-events:none;}' +
      '.chip.warn{background:#7a2e0e;}' +
      '</style>' +
      '<div class="box hover"></div><div class="box sel"></div>' +
      '<div class="handle"></div><div class="handle"></div><div class="handle"></div><div class="handle"></div>' +
      '<div class="handle"></div><div class="handle"></div><div class="handle"></div><div class="handle"></div>' +
      '<div class="chip"></div>';
    boxes = {
      hover: root.querySelector('.hover'),
      sel: root.querySelector('.sel'),
      handles: Array.prototype.slice.call(root.querySelectorAll('.handle')),
      chip: root.querySelector('.chip')
    };
    document.documentElement.appendChild(host);
  }

  // The outline of `el`: its box grown by `pad` points on every side, so the outline lies outside the element's own content.
  function place(box, el, pad) {
    if (!el || !el.isConnected) {
      box.style.display = 'none';
      return null;
    }
    var r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) {
      box.style.display = 'none';
      return null;
    }
    var o = { left: r.left - pad, top: r.top - pad, right: r.right + pad, bottom: r.bottom + pad };
    box.style.display = 'block';
    box.style.left = o.left + 'px';
    box.style.top = o.top + 'px';
    box.style.width = (o.right - o.left) + 'px';
    box.style.height = (o.bottom - o.top) + 'px';
    return o;
  }

  function chipText(el) {
    var text = el.tagName.toLowerCase();
    if (el.id) text += '#' + el.id;
    var cls = (_getAttribute(el, 'class') || '').trim().split(/\s+/)[0];
    if (cls) text += '.' + cls;
    var ed = editability(el);
    if (!ed.ok) text += ed.reason === 'script' ? '  (no source: made by a script)' : '  (copy of a source element)';
    return text;
  }

  function render() {
    pending = false;
    if (!active) {
      if (host) host.style.display = 'none';
      return;
    }
    ensureHost();
    host.style.display = '';
    var hover = hoverEl && hoverEl !== selEl ? hoverEl : null;
    var hoverBox = place(boxes.hover, hover, 2);
    var selBox = place(boxes.sel, selEl, 5);
    boxes.handles.forEach(function (h) { h.style.display = 'none'; });
    if (selBox) {
      // The handles sit on the middle of the 2 point selection line, which is outside the element.
      var l = selBox.left + 1, t = selBox.top + 1, rt = selBox.right - 1, b = selBox.bottom - 1;
      var mx = (l + rt) / 2, my = (t + b) / 2;
      var spots = [[l, t], [mx, t], [rt, t], [l, my], [rt, my], [l, b], [mx, b], [rt, b]];
      spots.forEach(function (p, i) {
        boxes.handles[i].style.display = 'block';
        boxes.handles[i].style.left = p[0] + 'px';
        boxes.handles[i].style.top = p[1] + 'px';
      });
    }
    var label = selEl || hover;
    var labelBox = selEl ? selBox : hoverBox;
    if (labelBox && label && label.isConnected) {
      boxes.chip.textContent = chipText(label);
      boxes.chip.className = 'chip' + (editability(label).ok ? '' : ' warn');
      boxes.chip.style.display = 'block';
      // Above the outline when there is room, else below it, so the chip does not sit on the element.
      var chipWidth = boxes.chip.offsetWidth, chipHeight = boxes.chip.offsetHeight;
      var chipLeft = Math.min(Math.max(0, labelBox.left), Math.max(0, window.innerWidth - chipWidth));
      var chipTop = labelBox.top - 4 - chipHeight;
      if (chipTop < 0) chipTop = labelBox.bottom + 4;
      boxes.chip.style.left = chipLeft + 'px';
      boxes.chip.style.top = chipTop + 'px';
    } else {
      boxes.chip.style.display = 'none';
    }
  }

  function schedule() {
    if (pending) return;
    pending = true;
    window.requestAnimationFrame(render);
  }

  function select(el) {
    selEl = el;
    if (!el) {
      post({ kind: 'deselect', rev: rev });
    } else {
      post(describe(el));
    }
    schedule();
  }

  function startText(el) {
    if (!active || !textEditable(el)) return;
    if (editing) finishText(false);
    editing = { el: el, original: el.textContent };
    el.setAttribute('contenteditable', 'plaintext-only');
    el.addEventListener('blur', onBlur);
    el.focus();
    var range = document.createRange();
    range.selectNodeContents(el);
    var sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
    schedule();
  }

  // Commit sends the text as one edit. Cancel puts the original text back.
  function finishText(commit) {
    var state = editing;
    if (!state) return;
    editing = null;
    var el = state.el;
    el.removeEventListener('blur', onBlur);
    el.removeAttribute('contenteditable');
    var value = el.textContent;
    if (commit && value !== state.original) {
      var ed = editability(el);
      if (ed.ok) {
        post({ kind: 'edit', rev: rev, op: 'text', src: srcOf(el), value: value });
      } else {
        el.textContent = state.original;
        post({ kind: 'refused', rev: rev, reason: ed.reason });
      }
    } else {
      el.textContent = state.original;
    }
    schedule();
  }

  // Every input handler ignores events a page script made (dispatchEvent), so only the user's own input becomes an edit.
  function onBlur(e) {
    if (!e.isTrusted) return;
    if (editing) finishText(true);
  }

  function act(op) {
    if (!selEl) return;
    var ed = editability(selEl);
    if (!ed.ok) {
      post({ kind: 'refused', rev: rev, reason: ed.reason });
      return;
    }
    post({ kind: 'edit', rev: rev, op: op, src: srcOf(selEl) });
  }

  // The element an event is about, read through the captured getter.
  function targetOf(e) {
    var el = _eventTarget(e);
    return el instanceof Element ? el : null;
  }

  // The fields of a key event the runtime acts on, read through the captured getters.
  function keyOf(e) {
    var key = _keyboard.key(e);
    return {
      key: key,
      lower: _toLowerCase(key),
      mod: _keyboard.ctrlKey(e) || _keyboard.metaKey(e),
      shift: _keyboard.shiftKey(e),
      alt: _keyboard.altKey(e),
      composing: _keyboard.isComposing(e) || _keyboard.keyCode(e) === 229
    };
  }

  function onMove(e) {
    if (!e.isTrusted || !active || editing) return;
    var el = targetOf(e);
    if (el && (isOurs(el) || el === document.documentElement)) el = null;
    if (el !== hoverEl) {
      hoverEl = el;
      schedule();
    }
  }

  function onClick(e) {
    if (!e.isTrusted || !active) return;
    var el = targetOf(e);
    if (editing && el && editing.el.contains(el)) return;
    e.preventDefault();
    e.stopPropagation();
    if (editing) finishText(true);
    if (!el || isOurs(el) || el === document.documentElement) {
      select(null);
      return;
    }
    select(el);
  }

  function onDoubleClick(e) {
    if (!e.isTrusted || !active) return;
    var el = targetOf(e);
    if (!el || isOurs(el) || editing) return;
    e.preventDefault();
    e.stopPropagation();
    if (selEl !== el) select(el);
    startText(el);
  }

  function onKey(e) {
    if (!e.isTrusted || !active) return;
    var k = keyOf(e);
    var mod = k.mod;
    var key = k.lower;
    if (editing) {
      if (k.composing) return;
      if (key === 'enter' && !k.shift) {
        e.preventDefault();
        e.stopPropagation();
        finishText(true);
      } else if (key === 'escape') {
        e.preventDefault();
        e.stopPropagation();
        finishText(false);
      }
      return;
    }
    if (mod && key === 'z' && !k.shift) {
      post({ kind: 'command', rev: rev, name: 'undo' });
      e.preventDefault();
      return;
    }
    if (mod && (key === 'y' || (key === 'z' && k.shift))) {
      post({ kind: 'command', rev: rev, name: 'redo' });
      e.preventDefault();
      return;
    }
    if (key === 'escape' && selEl) {
      e.preventDefault();
      select(null);
      return;
    }
    if (!selEl) return;
    if (mod && key === 'd') {
      e.preventDefault();
      act('duplicate');
    } else if (k.alt && k.key === 'ArrowUp') {
      e.preventDefault();
      act('move-up');
    } else if (k.alt && k.key === 'ArrowDown') {
      e.preventDefault();
      act('move-down');
    } else if (k.key === 'Delete' || k.key === 'Backspace') {
      e.preventDefault();
      act('remove');
    }
  }

  function restore(r) {
    if (!active || !r) return;
    var el = findByPath(r.dom);
    if (el && (!r.tag || el.tagName.toLowerCase() === r.tag) && (!r.id || el.id === r.id)) {
      select(el);
    } else {
      selEl = null;
      post({ kind: 'gone', rev: rev });
      schedule();
    }
  }

  function setMode(on) {
    if (on === active) return;
    active = on;
    if (!on) {
      if (editing) finishText(false);
      selEl = null;
      hoverEl = null;
    }
    schedule();
  }

  function onHost(data) {
    var m = null;
    try {
      m = typeof data === 'string' ? _jsonParse(data) : data;
    } catch (e) {
      return;
    }
    if (!m || typeof m !== 'object') return;
    if (typeof m.rev === 'string') rev = m.rev;
    if (typeof m.mode === 'boolean') setMode(m.mode);
    if (m.restore) restore(m.restore);
  }

  window.addEventListener('mousemove', onMove, true);
  window.addEventListener('click', onClick, true);
  window.addEventListener('dblclick', onDoubleClick, true);
  window.addEventListener('keydown', onKey, true);
  window.addEventListener('submit', function (e) {
    if (active) e.preventDefault();
  }, true);
  window.addEventListener('scroll', function () { if (active) schedule(); }, true);
  window.addEventListener('resize', function () { if (active) schedule(); });
  if (_addWebMessageListener) {
    _addWebMessageListener('message', function (e) {
      onHost(e.data);
    });
  }
})();
