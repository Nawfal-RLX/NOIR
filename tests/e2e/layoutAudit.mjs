// What "the text stays where it belongs" means, as a check that runs in the page.
//
// Every piece of text on screen is looked at the way a person sees it: the part of it that is not
// clipped away by a box with `overflow` other than visible. That part must lie
//   * inside the tile it belongs to (a poster, a continue-watching card, an episode row, a search
//     result ...): text may be cut off with an ellipsis or a line clamp, but never run over into the
//     next tile or out of its own;
//   * inside the window.
// Text that is cut off must say so (`text-overflow: ellipsis` on something that can show one) and
// must be readable in full some other way (a `title`, `data-tip` or `data-full` on it or on what holds it). The one
// exception is the lettering on the stand-in of a picture that has not arrived: it is decoration (aria-hidden), so
// it may be cut short when the page prints the same words in full, outside of any decoration, and that copy is
// audited like all the other text.
// No text is written over other text (a dialog, a menu or a toast lies over the page by design and is a layer of its own).
// Besides, the picture frames of a list are the same size and the document never scrolls sideways.

const TILE = [
  '.poster', '.continue', '.gsearch__item', '.ep', '.disc', '.disc-ignored__list li', '.candidate', '.rd__row', '.root',
  '.unassigned__row', '.banner', '.toast', '.setting-row', '.stats__item', '.menu__item', '.chip', '.btn', '.badge',
  '.file-list li', '.upnext', '.hero__body', '.dhead__text', '.player__title', '.dialog__head', '.dialog__foot', '.dialog',
].join(', ');

export function auditPage(page, { label = '' } = {}) {
  return page.evaluate(
    ({ tileSelector, label }) => {
      const problems = [];
      const add = (kind, el, detail) => {
        const cls = typeof el.className === 'string' ? el.className.trim().split(/\s+/).slice(0, 2).join('.') : '';
        const text = (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 60);
        problems.push(`${label} ${kind}: <${el.tagName.toLowerCase()}${cls ? `.${cls}` : ''}> "${text}" ${detail}`.trim());
      };
      const vw = document.documentElement.clientWidth;
      // the whole body: dialogs are drawn into it, outside the application's own root
      const root = document.body;

      const rectsOf = (node) => {
        const range = document.createRange();
        range.selectNodeContents(node);
        const rects = [...range.getClientRects()]
          .filter((r) => r.width > 0.5 && r.height > 0.5)
          .map((r) => ({ left: r.left, right: r.right, top: r.top, bottom: r.bottom }));
        for (let n = node.parentElement; n && n !== document.documentElement; n = n.parentElement) {
          const cs = getComputedStyle(n);
          const x = cs.overflowX !== 'visible';
          const y = cs.overflowY !== 'visible';
          if (!x && !y) continue;
          const b = n.getBoundingClientRect();
          for (const r of rects) {
            if (x) {
              r.left = Math.max(r.left, b.left);
              r.right = Math.min(r.right, b.right);
            }
            if (y) {
              r.top = Math.max(r.top, b.top);
              r.bottom = Math.min(r.bottom, b.bottom);
            }
          }
        }
        return rects.filter((r) => r.right - r.left > 0.5 && r.bottom - r.top > 0.5);
      };

      const seen = (el) => {
        for (let n = el; n; n = n.parentElement) {
          const cs = getComputedStyle(n);
          if (cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0) return false;
        }
        return true;
      };

      // All the text the page prints outside of any decoration, as one string (a bar between the pieces keeps a match
      // from running over two of them). Looked up only when something decorative turns out to be cut short.
      let printed = null;
      const printedText = () => {
        if (printed !== null) return printed;
        const parts = [];
        const all = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
        for (let t = all.nextNode(); t; t = all.nextNode()) {
          const el = t.parentElement;
          if (!t.textContent.trim() || !el || ['SCRIPT', 'STYLE'].includes(el.tagName) || el.closest('[aria-hidden="true"]') || !seen(el)) continue;
          parts.push(t.textContent.replace(/\s+/g, ' ').trim());
        }
        printed = parts.join(' | ');
        return printed;
      };

      // What lies over the page by design (a dialog, a menu, a toast, a flyout) is a layer of its own: text is compared
      // with the text of its own layer only.
      const OVERLAY = '[role="dialog"], [role="menu"], [role="listbox"], [role="tooltip"], .dialog, .toast, .menu, .gsearch__panel';
      const layerOf = (el) => {
        for (let n = el; n && n !== document.body; n = n.parentElement) {
          if (n.matches(OVERLAY) || getComputedStyle(n).position === 'fixed') return n;
        }
        return document.body;
      };
      const pieces = [];

      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      for (let t = walker.nextNode(); t; t = walker.nextNode()) {
        if (!t.textContent || !t.textContent.trim()) continue;
        const el = t.parentElement;
        if (!el || ['SCRIPT', 'STYLE'].includes(el.tagName) || !seen(el)) continue;
        const tile = el.closest(tileSelector);
        const tb = tile ? tile.getBoundingClientRect() : null;
        const rects = rectsOf(t);
        // the lettering on a stand-in picture is decoration, and is not weighed against the text around it
        if (rects.length && !el.closest('[aria-hidden="true"]')) pieces.push({ el, rects, layer: layerOf(el) });
        for (const r of rects) {
          if (tb && (r.left < tb.left - 1.5 || r.right > tb.right + 1.5)) {
            add('escapes its tile', el, `(text ${Math.round(r.left)}-${Math.round(r.right)}, tile ${Math.round(tb.left)}-${Math.round(tb.right)})`);
            break;
          }
          if (r.right > vw + 1 || r.left < -1) {
            add('leaves the window', el, `(text ${Math.round(r.left)}-${Math.round(r.right)}, window ${vw})`);
            break;
          }
        }
      }

      // text over text: two pieces of text of one layer may not share ground. Each line is taken a little shorter than its
      // box (the box is as tall as the font, the ink is not), and a touch is not an overlap.
      const ink = (r) => {
        const d = (r.bottom - r.top) * 0.15;
        return { left: r.left, right: r.right, top: r.top + d, bottom: r.bottom - d };
      };
      const overlapped = new Set();
      for (let i = 0; i < pieces.length; i += 1) {
        for (let j = i + 1; j < pieces.length; j += 1) {
          const a = pieces[i];
          const b = pieces[j];
          if (a.layer !== b.layer || a.el === b.el) continue;
          let hit = null;
          for (const ra of a.rects) {
            const ia = ink(ra);
            for (const rb of b.rects) {
              const ib = ink(rb);
              const w = Math.min(ia.right, ib.right) - Math.max(ia.left, ib.left);
              const h = Math.min(ia.bottom, ib.bottom) - Math.max(ia.top, ib.top);
              if (w > 3 && h > 3) hit = { w, h };
              if (hit) break;
            }
            if (hit) break;
          }
          if (!hit || overlapped.has(a.el) || overlapped.has(b.el)) continue;
          overlapped.add(a.el);
          const other = `<${b.el.tagName.toLowerCase()}${typeof b.el.className === 'string' && b.el.className.trim() ? `.${b.el.className.trim().split(/\s+/)[0]}` : ''}> "${(b.el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 40)}"`;
          add('has other text written over it', a.el, `by ${other} (${Math.round(hit.w)}x${Math.round(hit.h)}px)`);
        }
      }

      // cut off text: with an ellipsis that can show, and readable in full
      for (const el of root.querySelectorAll('*')) {
        if (!seen(el)) continue;
        const cs = getComputedStyle(el);
        const hiddenX = cs.overflowX === 'hidden' || cs.overflowX === 'clip';
        const hiddenY = cs.overflowY === 'hidden' || cs.overflowY === 'clip';
        const hasText = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
        if (!hasText) continue;
        let cutX = hiddenX && el.scrollWidth > el.clientWidth + 1;
        const cutY = hiddenY && el.scrollHeight > el.clientHeight + 1;
        if (cutX && cs.webkitLineClamp && cs.webkitLineClamp !== 'none') {
          // A clamped box counts the lines it does not show, and the browser may count a few pixels more than the text
          // itself (the lettering of a stand-in set in the condensed face reports 5px). What is cut off sideways is a
          // line that is shown and reaches past the box.
          const box = el.getBoundingClientRect();
          cutX = [...el.childNodes].some((n) => {
            if (n.nodeType !== 3 || !n.textContent.trim()) return false;
            const range = document.createRange();
            range.selectNodeContents(n);
            return [...range.getClientRects()].some((r) => r.width > 0.5 && r.top < box.bottom - 1 && (r.right > box.right + 1 || r.left < box.left - 1));
          });
        }
        if (!cutX && !cutY) continue;
        const blocky = ['block', '-webkit-box', 'inline-block', 'list-item', 'flow-root', 'table-cell'].includes(cs.display);
        if (cutX && !(cs.textOverflow === 'ellipsis' && blocky)) add('is cut off without an ellipsis', el, `(display ${cs.display}, text-overflow ${cs.textOverflow})`);
        const whole = (el.textContent ?? '').trim().replace(/\s+/g, ' ');
        const head = whole.slice(0, 20);
        let readable = false;
        for (let n = el, depth = 0; n && depth < 6 && !readable; n = n.parentElement, depth += 1) {
          // what a person can see: a tooltip (title, data-tip) or the card's full-text flyout (data-full); not an aria-label
          for (const attr of ['title', 'data-full', 'data-tip']) {
            const v = n.getAttribute(attr);
            if (v && v.replace(/\s+/g, ' ').includes(head)) readable = true;
          }
        }
        // or a control next to it that opens the rest ("Read more")
        if (!readable && el.parentElement?.querySelector(':scope > button[aria-expanded]')) readable = true;
        // or, for the lettering on the stand-in of a picture that has not arrived (aria-hidden: it is decoration, what
        // is read out is the heading), the page prints the very same words in full somewhere that is not decoration.
        // That copy is audited like any other text, so a cut-off heading is still caught on its own.
        if (!readable && el.closest('[aria-hidden="true"]') && printedText().includes(whole)) readable = true;
        if (!readable) add('is cut off and cannot be read in full', el, '');
      }

      // pictures of a list are of one size
      const frames = new Map();
      for (const f of root.querySelectorAll('.poster__frame, .continue__frame')) {
        const parent = f.closest('.poster, .continue')?.parentElement;
        if (!parent || !seen(f)) continue;
        const key = `${parent.className}|${f.className}`;
        (frames.get(parent) ?? frames.set(parent, []).get(parent)).push(f.getBoundingClientRect());
        void key;
      }
      for (const [parent, list] of frames) {
        if (list.length < 2) continue;
        const w = list.map((r) => Math.round(r.width));
        const h = list.map((r) => Math.round(r.height));
        if (Math.max(...w) - Math.min(...w) > 1 || Math.max(...h) - Math.min(...h) > 1) {
          add('has pictures of different sizes', parent, `(widths ${[...new Set(w)]}, heights ${[...new Set(h)]})`);
        }
      }

      const sw = document.scrollingElement?.scrollWidth ?? 0;
      if (sw > vw + 1) problems.push(`${label} the page scrolls sideways (${sw} > ${vw})`);
      const main = document.querySelector('.shell__content');
      if (main && main.scrollWidth > main.clientWidth + 1) problems.push(`${label} the content area scrolls sideways (${main.scrollWidth} > ${main.clientWidth})`);
      return problems;
    },
    { tileSelector: TILE, label },
  );
}
