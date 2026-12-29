// Runs in the page of a message, which runs no script of its own: tells the app how high the text is, hides the quoted
// message under a reply, and passes on the keys and the links under the pointer.
(() => {
  if (window.top !== window) return;
  const say = (message) => window.ipc.postMessage(JSON.stringify(message));

  // Where mail programs start the message they quote. In Outlook's the quote is everything after the mark.
  const QUOTES = [
    '.gmail_quote', '.gmail_quote_container', 'blockquote[type="cite"]', '.moz-cite-prefix', '.yahoo_quoted', '.protonmail_quote', '.betterletter_quote',
    '#appendonsend', '#divRplyFwdMsg', '#mail-editor-reference-message-container', '[name="messageReplySection"]', '[name="_MailOriginal"]',
  ].join(',');
  const HEADS = /^\s*(From|Od|Von|De|Da|Van|Från|Fra)\s*:/;

  const start = (box) => {
    const known = box.querySelector(QUOTES);
    // Outlook on a computer draws a line above `From:` and marks it with nothing else.
    const lined = [...box.querySelectorAll('div[style*="border-top"]')].find((line) => HEADS.test(line.textContent));
    if (!known || !lined) return known || lined;
    return known.compareDocumentPosition(lined) & Node.DOCUMENT_POSITION_PRECEDING ? lined : known;
  };

  const written = (range) => {
    const copy = range.cloneContents();
    copy.querySelectorAll('style').forEach((style) => style.remove());
    return copy.textContent.replace(/[\s\u200b\ufeff\u00a0]/g, '') !== '' || copy.querySelector('img') !== null;
  };

  const fold = (box) => {
    const first = start(box);
    if (!first) return;
    const before = document.createRange();
    before.setStart(box, 0);
    before.setEndBefore(first);
    // A message that is only a quote is a forwarded one: that is what there is to read.
    if (!written(before)) return;
    // Answers written between or under the quoted parts must stay in sight.
    const after = [];
    for (let next = first.nextSibling; next; next = next.nextSibling) after.push(next);
    const marked = first.matches('blockquote[type="cite"], .gmail_quote, .gmail_quote_container');
    const own = (node) => node.textContent.trim() !== '' && !(node instanceof Element && (node.matches(QUOTES) || node.matches('style, br')));
    if (marked && after.some(own)) return;
    const quote = document.createElement('details');
    quote.className = 'betterletter-fold';
    const open = document.createElement('summary');
    open.setAttribute('aria-label', document.documentElement.dataset.quoted);
    open.append('•••');
    first.before(quote);
    quote.append(open, first, ...after);
  };

  const run = () => {
    const box = document.getElementById('betterletter');
    if (!box) return;
    const page = Number(document.documentElement.dataset.page);
    fold(box);
    let last = -1;
    const measure = () => {
      // Tables made for a wide window shrink to the pane instead of running out of it.
      box.style.zoom = '';
      const room = document.documentElement.clientWidth;
      if (room > 0 && box.scrollWidth > room + 1) box.style.zoom = Math.max(room / box.scrollWidth, 0.5);
      const height = Math.ceil(box.getBoundingClientRect().height);
      if (height !== last) {
        last = height;
        say({height: {page, height}});
      }
    };
    new ResizeObserver(measure).observe(box);
    addEventListener('resize', measure);
    addEventListener('load', measure);
    measure();

    let over = null;
    const point = (link) => {
      const address = link ? link.href : null;
      if (address === over) return;
      over = address;
      say({over: address});
    };
    addEventListener('mouseover', (event) => point(event.target instanceof Element ? event.target.closest('a[href], area[href]') : null));
    document.documentElement.addEventListener('mouseleave', () => point(null));

    addEventListener('keydown', (event) => {
      if (event.metaKey || event.ctrlKey || event.isComposing) return;
      const digit = /^Digit(\d)$/.exec(event.code);
      say({key: {key: digit ? digit[1] : event.key, shift: event.shiftKey, alt: event.altKey}});
      // The page is as high as its text: these keys move the conversation around it.
      if ([' ', 'PageUp', 'PageDown', 'Home', 'End', 'ArrowUp', 'ArrowDown'].includes(event.key) && !event.shiftKey) event.preventDefault();
    });
  };

  if (document.readyState === 'loading') addEventListener('DOMContentLoaded', run);
  else run();
})();
