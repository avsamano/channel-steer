(() => {
  const all = (q, el = document) => [...el.querySelectorAll(q)];
  const wait = document.getElementById('wait');
  document.addEventListener('click', e => {
    const a = e.target.closest('header a, .tabs a');
    if (a && !e.ctrlKey && !e.metaKey) wait.hidden = false;
  });
  // On a phone, the menu's current page can be off to the side.
  all('nav').forEach(n => { const on = n.querySelector('[aria-current]'); if (on) n.scrollLeft = on.offsetLeft - n.offsetLeft - 40; });
  addEventListener('pageshow', () => { wait.hidden = true; });

  // Times in the viewer's own time zone, and column names for the phone layout.
  const tidy = el => {
    all('time', el).forEach(t => { const d = new Date(t.dateTime); if (!isNaN(d)) t.textContent = d.toLocaleString([], {dateStyle: 'short', timeStyle: 'short'}); });
    all('table.stack', el).forEach(t => {
      const names = all('th', t).map(h => h.textContent);
      all('tr', t).forEach(r => all('td', r).forEach((c, i) => { c.dataset.l = names[i] || ''; }));
    });
  };
  tidy(document);

  // Search and filters.
  all('.find').forEach(box => {
    const within = document.querySelector(box.dataset.in);
    const [text, pick, count] = ['input', 'select', 'small'].map(q => box.querySelector(q));
    if (!within) return;
    const rows = all('tr', within).filter(r => !r.querySelector('th')).map(r => [r, r.textContent.toLowerCase()]);
    const closed = new Set(all('details', within).filter(d => !d.open));
    const run = () => {
      const words = text.value.toLowerCase().split(/\s+/).filter(Boolean), kind = pick ? pick.value : '';
      const on = words.length || kind;
      let found = 0;
      rows.forEach(([r, t]) => {
        const show = words.every(w => t.includes(w)) && (!kind || (r.dataset.f || '').split(' ').includes(kind));
        r.hidden = !show;
        found += show;
      });
      all('details', within).forEach(d => {
        const any = !!d.querySelector('tr:not(:has(th)):not([hidden])');
        d.hidden = !!on && !any;
        d.open = on ? any : !closed.has(d);
      });
      count.textContent = on ? found + ' found' : '';
    };
    let later;
    text.addEventListener('input', () => { clearTimeout(later); later = setTimeout(run, 150); });
    if (pick) pick.addEventListener('change', run);
    const asked = new URLSearchParams(location.search);
    if (asked.get('q')) text.value = asked.get('q');
    if (pick && asked.get('show')) pick.value = asked.get('show');
    run();
  });

  // Parts of a page that keep themselves current, without losing the reader's place.
  const live = all('[data-live]');
  if (live.length) setInterval(async () => {
    if (document.hidden) return;
    try {
      const res = await fetch(location.href);
      if (!res.ok) return;
      const next = new DOMParser().parseFromString(await res.text(), 'text/html');
      live.forEach(el => { const n = next.getElementById(el.id); if (n) { el.innerHTML = n.innerHTML; tidy(el); } });
    } catch { /* It tries again next time. */ }
  }, 15000);

  // Lists on the Settings page: each entry gets its own button, kept in the hidden text box.
  all('[data-list]').forEach(box => {
    const field = box.querySelector('input[name]'), add = box.querySelector('[data-add]'), chips = box.querySelector('.chips');
    const pairs = box.dataset.list === 'numbers', number = box.querySelector('[data-number]');
    let items = field.value.split(',').map(s => s.trim()).filter(Boolean);
    const draw = () => {
      field.value = items.join(',');
      chips.replaceChildren(...items.map((name, i) => {
        const li = document.createElement('li');
        li.append(pairs ? name.replace('=', ': ') : name);
        const button = (sign, label, act) => {
          const b = document.createElement('button');
          b.type = 'button'; b.textContent = sign; b.setAttribute('aria-label', label + ' ' + name);
          b.onclick = () => { act(); draw(); field.dispatchEvent(new Event('change', {bubbles: true})); };
          li.append(b);
        };
        if (box.dataset.list === 'ordered' && i) button('\u2191', 'Move up', () => { [items[i - 1], items[i]] = [items[i], items[i - 1]]; });
        button('\u00d7', 'Remove', () => { items.splice(i, 1); });
        return li;
      }));
    };
    const put = () => {
      let name = add.value.replaceAll(',', ' ').trim();
      if (!name || (pairs && !number.value)) return;
      if (pairs) {
        items = items.filter(x => x.split('=')[0] !== number.value && x.split('=').slice(1).join('=') !== name);
        name = number.value + '=' + name; number.value = '';
      }
      if (!items.includes(name)) items.push(name);
      add.value = '';
      draw();
      field.dispatchEvent(new Event('change', {bubbles: true}));
    };
    box.querySelector('[data-put]').onclick = put;
    add.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); put(); } });
    const names = add.getAttribute('list') && document.getElementById(add.getAttribute('list'));
    if (names && names.dataset.from) add.addEventListener('focus', async () => {
      try { (await (await fetch(names.dataset.from)).json()).forEach(n => { const o = document.createElement('option'); o.value = n; names.append(o); }); } catch { /* Typing still works. */ }
    }, {once: true});
    box.classList.add('ready');
    field.type = 'hidden';
    all('[hidden]', box).forEach(el => { el.hidden = false; });
    draw();
  });

  // Cards on the main Settings page save by themselves, and a link to a setting shows it.
  all('.decision').forEach(card => {
    card.querySelector('button').hidden = true;
    card.addEventListener('change', () => { wait.hidden = false; card.requestSubmit(); });
  });
  const reveal = () => {
    const at = location.hash && document.getElementById(decodeURIComponent(location.hash.slice(1)));
    if (!at) return;
    for (let el = at; el; el = el.parentElement) if (el.tagName === 'DETAILS') el.open = true;
    at.scrollIntoView({block: 'center'});
    (at.closest('.field') || at).classList.add('target');
  };
  addEventListener('hashchange', reveal);
  reveal();

  // The export takes a while, so show how far along it is.
  const start = document.getElementById('export');
  if (start) start.addEventListener('click', async e => {
    e.preventDefault();
    const box = document.getElementById('progress'), bar = box.querySelector('progress'), says = box.querySelector('span');
    const done = text => { says.textContent = text; start.classList.remove('off'); start.textContent = 'Download Again'; };
    if (start.classList.contains('off')) return;
    start.classList.add('off'); start.textContent = 'Preparing...'; box.hidden = false; bar.removeAttribute('value'); says.textContent = 'Starting';
    try {
      const began = await fetch('/settings/export/start', {method: 'POST'});
      if (!began.ok) throw 0;
      for (;;) {
        await new Promise(r => setTimeout(r, 500));
        const now = await (await fetch('/settings/export/status')).json();
        bar.max = now.of; bar.value = Math.max(0.3, now.done - 0.5); says.textContent = now.step;
        if (now.error) { bar.value = 0; return done('It didn\'t work: ' + now.error + '.'); }
        if (now.ready) { bar.value = bar.max; done('Done. Your download is starting.'); location.href = start.href; return; }
        if (!now.running) return done('It stopped before it finished. Try again.');
      }
    } catch { done('channel-steer didn\'t answer. Try again.'); }
  });

  const form = document.getElementById('settings');
  if (form) {
    let changed = false;
    const mark = () => { changed = true; document.getElementById('unsaved').hidden = false; };
    form.addEventListener('change', mark);
    form.addEventListener('input', e => { if (e.target.name) mark(); });
    form.addEventListener('submit', () => { changed = false; });
    addEventListener('beforeunload', e => { if (changed) e.preventDefault(); });
    all('[data-test]', form).forEach(b => b.onclick = async () => {
      const says = b.nextElementSibling;
      says.className = 'dim'; says.textContent = 'Testing...';
      try {
        const res = await fetch('/settings/test/' + b.dataset.test, {method: 'POST', body: new URLSearchParams(new FormData(form))});
        says.className = res.ok ? 'good' : 'bad';
        says.textContent = await res.text();
      } catch { says.className = 'bad'; says.textContent = 'channel-steer didn\'t answer.'; }
    });
  }
})();
