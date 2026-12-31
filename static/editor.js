// Message editor of phpBB (forums, private messages) and Splatt Forums. Loaded only on pages that have one.
(() => {
  // put text at the caret, or around the selected text
  const put = (box, open, close = '') => {
    const [from, to] = [box.selectionStart, box.selectionEnd], picked = box.value.slice(from, to);
    box.setRangeText(open + picked + close, from, to, 'end');
    if (close && !picked) box.selectionEnd = box.selectionStart = from + open.length;
    box.focus();
  };

  // ---- smiley popup: tells the page that opened it which smiley was clicked
  addEventListener('click', e => {
    const s = e.target.closest('[data-smile]'); if (!s) return;
    e.preventDefault();
    const box = document.querySelector('textarea');
    if (box) put(box, ` ${s.dataset.smile} `);
    else if (opener) opener.postMessage({ smile: s.dataset.smile }, '*');
  });
  addEventListener('message', e => {
    const box = document.querySelector('textarea');
    if (box && e.data && typeof e.data.smile === 'string' && /^\S{1,12}$/.test(e.data.smile)) put(box, ` ${e.data.smile} `);
  });

  // ---- phpBB toolbar: a click opens a tag (button gets a *), the next click closes it; selected text is wrapped
  const help = document.querySelector('[name=helpbox]');
  if (help) {
    const form = help.form, box = form.elements.message, open = [];
    const tags = {
      b: ['[b]', '[/b]', 'Bold text: [b]text[/b]  (alt+b)'],
      i: ['[i]', '[/i]', 'Italic text: [i]text[/i]  (alt+i)'],
      u: ['[u]', '[/u]', 'Underline text: [u]text[/u]  (alt+u)'],
      q: ['[quote]', '[/quote]', 'Quote text: [quote]text[/quote]  (alt+q)'],
      c: ['[code]', '[/code]', 'Code display: [code]code[/code]  (alt+c)'],
      l: ['[list]', '[/list]', 'List: [list]text[/list] (alt+l)'],
      o: ['[list=]', '[/list]', 'Ordered list: [list=]text[/list]  (alt+o)'],
      p: ['[img]', '[/img]', 'Insert image: [img]http://image_url[/img]  (alt+p)'],
      w: ['[url]', '[/url]', 'Insert URL: [url]http://url[/url] or [url=http://url]URL text[/url]  (alt+w)'],
    };
    const closeLast = () => { const b = open.pop(); put(box, tags[b.accessKey][1]); b.value = b.value.slice(0, -1); };
    const tip = (el, text) => ['mouseover', 'focus'].forEach(t => el.addEventListener(t, () => help.value = text));
    for (const b of form.querySelectorAll('input[accesskey]')) {
      const [start, end, text] = tags[b.accessKey] || []; if (!start) continue;
      tip(b, text);
      b.addEventListener('click', () => {
        if (box.selectionStart !== box.selectionEnd) return put(box, start, end);
        if (open.includes(b)) { while (open.includes(b)) closeLast(); return; }
        if (open.length && open[open.length - 1].accessKey === 'p') closeLast(); // nothing may stand inside [img]
        put(box, start); open.push(b); b.value += '*';
      });
    }
    const sizes = { Tiny: 7, Small: 9, Normal: 12, Large: 18, Huge: 24 };
    const { color, size } = form.elements;
    const label = s => s.selectedOptions[0].textContent.trim();
    if (color) {
      tip(color, 'Font color: [color=red]text[/color]  Tip: you can also use color=#FF0000');
      color.addEventListener('change', () => { if (color.selectedIndex) put(box, `[color=${label(color).toLowerCase().replace(' ', '')}]`, '[/color]'); });
    }
    if (size) {
      tip(size, 'Font size: [size=x-small]small text[/size]');
      size.addEventListener('change', () => put(box, `[size=${sizes[label(size)]}]`, '[/size]'));
    }
    const closeAll = form.querySelector('[data-close-tags]');
    if (closeAll) {
      tip(closeAll, 'Close all open bbCode tags');
      closeAll.addEventListener('click', e => { e.preventDefault(); while (open.length) closeLast(); box.focus(); });
    }
  }

  // ---- Splatt Forums toolbar: asks for the text, like the original
  const ask = {
    url: () => { const u = prompt('Enter the URL for the link you want to add.', 'http://'); if (u === null) return null;
      const t = prompt('Enter the web site title', 'Page Title'); return t === null ? null : `[URL=${u}]${t}[/URL]`; },
    email: () => one('Enter the email address you want to add.', '', '[EMAIL]', '[/EMAIL]'),
    image: () => one('Enter the URL for the image you want to display.', 'http://', '[IMG]', '[/IMG]'),
    bold: () => one('Enter the text that you want to make bold.', '', '[B]', '[/B]'),
    italic: () => one('Enter the text that you want to make italic.', '', '[I]', '[/I]'),
    quote: () => '[QUOTE]  [/QUOTE]',
    code: () => '[CODE]  [/CODE]',
    listopen: () => '[LIST]',
    listitem: () => one('Enter the new list item. Note that each list group must be preceeded by a List Close and must be ended with List Close.', '', '[*]', ''),
    listclose: () => '[/LIST]',
  };
  function one(question, preset, start, end) { const v = prompt(question, preset); return v === null ? null : start + v + end; }
  addEventListener('click', e => {
    const b = e.target.closest('[data-bb]'); if (!b) return;
    const text = ask[b.dataset.bb](), box = b.closest('form').querySelector('textarea');
    if (text !== null) put(box, text);
  });
})();
