// vibelight: the outlines as one page that works from file:.
//
// Cursor's browser drops every link click that leads to a file: URL, so the
// HTML is one file, index.html, which holds this app and, in its data
// block, every outline's page and the search index, each compressed and
// written as base64. The app unpacks a page when a tab first shows it, which
// is no navigation. The address names the shown page as #<page>/<id>, a
// change of the fragment, which is allowed, so Back, Forward, and a reload
// work.
(function () {
  'use strict';

  var INDEX = 'index';
  var MARK = 'vibelight-target';
  var TABS_KEY = 'vibelight.tabs';
  // What a packed page's stamp line holds in place of its time, which the
  // data block keeps beside it, so a page that did not change keeps its
  // packed text. Only the stamp line gets the time back: the text can hold
  // the placeholder elsewhere.
  var PLACEHOLDER = '0000-00-00T00:00:00Z';
  var STAMP_LINE = /^<p class="stamp">Updated .*$/gm;

  var data = JSON.parse(document.getElementById('vibelight-data').textContent);
  var records = Object.create(null);
  data.pages.forEach(function (record) {
    records[record.stem] = record;
  });

  var pages = Object.create(null);
  var search = null;
  var searches = Object.create(null);
  var tabs = [];
  var active = -1;

  // Unpacks text of the data block: base64 of a zlib stream.
  function unpack(text) {
    var bytes = Uint8Array.from(atob(text), function (c) {
      return c.charCodeAt(0);
    });
    var stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('deflate'));
    return new Response(stream).text();
  }

  function full(tab) {
    // Preserve deep links from reports made before the API view.
    return !!tab.id && tab.id !== 'overview' && !tab.id.startsWith('api.');
  }

  function load(stem, key, outline, done, fail) {
    if (pages[key]) {
      done();
      return;
    }
    var record = records[stem];
    if (!record || typeof DecompressionStream === 'undefined') {
      fail();
      return;
    }
    unpack(outline ? record.data : record.review).then(function (content) {
      pages[key] = {
        title: record.title,
        content: content.replace(STAMP_LINE, function (line) {
          return line.split(PLACEHOLDER).join(record.stamp);
        })
      };
      done();
    }, fail);
  }

  function loadSearch(done) {
    var key = full(tabs[active]) ? 'search' : 'reviewSearch';
    if (!searches[key]) {
      searches[key] = unpack(data[key]).then(JSON.parse);
    }
    searches[key].then(function (index) {
      if (full(tabs[active]) === (key === 'search')) {
        search = index;
        done();
      }
    });
  }

  // The page and the id an address names: #<page>/<id>, or the index.
  function parse(hash) {
    hash = hash.replace(/^#/, '');
    try {
      hash = decodeURIComponent(hash);
    } catch (error) {
      // A malformed escape stays as written.
    }
    var slash = hash.indexOf('/');
    if (!hash) {
      return { stem: INDEX, id: '' };
    }
    if (slash < 0) {
      return { stem: hash, id: '' };
    }
    return { stem: hash.slice(0, slash) || INDEX, id: hash.slice(slash + 1) };
  }

  function address(stem, id) {
    return stem === INDEX && !id ? '' : encodeURIComponent(stem) + '/' + encodeURI(id || '');
  }

  // The renderer uses the original filename. Match a known page before
  // interpreting a '#' in a standalone file's name as a fragment.
  function destination(a) {
    var href = a.getAttribute('href');
    var page = /^([^/]+)\.html(?:#(.*))?$/.exec(href);
    var stem, id;
    if (page && records[page[1]]) {
      stem = page[1];
      id = page[2] || '';
    } else if (href.startsWith('#')) {
      id = href.slice(1);
      stem = id ? tabs[active].stem : INDEX;
    } else {
      return null;
    }
    if (full(tabs[active]) && a.closest('.vl-view')) id = 'full/' + id;
    return { stem: stem, id: id };
  }

  // The app's frame: the bar with its tabs and search, and the views.
  var bar = document.createElement('header');
  bar.className = 'vl-bar';
  bar.innerHTML =
    '<button class="vl-menu" aria-expanded="false">Exports</button>' +
    '<a class="vl-home" href="#"><svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6"><path d="M1 6l7 14L18 2M12 20l10-18"/></svg>VibeLight</a>' +
    '<a class="vl-workspace" href="#">Workspace</a>' +
    '<div class="vl-tabs" role="tablist"></div>' +
    '<button class="vl-mode">Full outline</button>' +
    '<button class="vl-editor" type="button" title="Configure source links">Editor</button>' +
    '<button class="vl-theme" type="button" value="system" aria-label="Theme">' +
    '<svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" ' +
    'stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">' +
    '<path></path></svg></button>' +
    '<div class="vl-search"><input type="search" placeholder="Search" ' +
    'aria-label="Search declarations" autocomplete="off" spellcheck="false">' +
    '<kbd>Ctrl K</kbd><ol class="vl-results" hidden></ol></div>';
  var theme = bar.querySelector('.vl-theme');
  var themes = {
    system: { name: 'System', next: 'light', icon: 'M4 3.5h16q2 0 2 2V15q0 2-2 2H4q-2 0-2-2V5.5q0-2 2-2ZM12 17v4M8 21h8' },
    light: { name: 'Light', next: 'dark', icon: 'M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5' },
    dark: { name: 'Dark', next: 'system', icon: 'M21 13A9 9 0 0 1 11 3a9 9 0 1 0 10 10Z' }
  };
  var system = window.matchMedia('(prefers-color-scheme: dark)');
  function applyTheme() {
    var choice = theme.value;
    var current = themes[choice];
    theme.querySelector('path').setAttribute('d', current.icon);
    theme.title = 'Theme: ' + current.name + '. Switch to ' + themes[current.next].name;
    theme.setAttribute('aria-label', theme.title);
    document.documentElement.dataset.theme = choice === 'system' ?
      (system.matches ? 'dark' : 'light') : choice;
  }
  try {
    var preferred = localStorage.getItem('vibelight.theme');
    if (preferred === 'light' || preferred === 'dark') theme.value = preferred;
  } catch (error) { /* Storage may be disabled for local files. */ }
  applyTheme();
  system.addEventListener('change', applyTheme);
  theme.addEventListener('click', function () {
    theme.value = themes[theme.value].next;
    applyTheme();
    try { localStorage.setItem('vibelight.theme', theme.value); } catch (error) { /* Optional. */ }
  });

  var mode = bar.querySelector('.vl-mode');
  mode.onclick = function () {
    var tab = tabs[active];
    go(tab.stem, full(tab) ? tab.reviewId || '' : tab.outlineId || 'full/');
  };
  var menu = bar.querySelector('.vl-menu');
  menu.onclick = function () {
    menu.setAttribute('aria-expanded', String(tabs[active].view.classList.toggle('show-nav')));
  };
  var tabStrip = bar.querySelector('.vl-tabs');
  var input = bar.querySelector('input');
  var results = bar.querySelector('.vl-results');
  var views = document.createElement('div');
  views.className = 'vl-views';
  document.body.textContent = '';
  document.body.appendChild(bar);
  document.body.appendChild(views);
  const editor = bar.querySelector('.vl-editor');
  editor.hidden = location.protocol !== 'file:';
  const settings = document.createElement('dialog');
  settings.className = 'editor-settings';
  settings.innerHTML = '<form method="dialog"><label>Editor URL for local source links' +
    '<input type="text" spellcheck="false" placeholder="editor://file{path}:{line}"></label>' +
    '<p>Use {path} for the absolute file path and {line} for the line number. Leave blank for ordinary file links.</p>' +
    '<button value="cancel" formnovalidate>Cancel</button> <button value="save">Save</button></form>';
  document.body.append(settings);
  const pattern = settings.querySelector('input');
  let editorUrl = '';
  function validEditor(value) {
    return /^[a-z][a-z0-9+.-]*:\/\/[^{}\s]*\{path\}\S*\{line\}\S*$/i.test(value)
      && !/^(javascript|data|vbscript|blob|file|https?|command):/i.test(value);
  }
  try {
    const saved = localStorage.getItem('vibelight.editor');
    if (saved && validEditor(saved)) editorUrl = saved;
  } catch (error) { /* Local storage is optional. */ }
  editor.onclick = function () {
    pattern.value = editorUrl;
    pattern.setCustomValidity('');
    settings.showModal();
  };
  pattern.oninput = function () { pattern.setCustomValidity(''); };
  settings.onsubmit = function (event) {
    if (event.submitter.value !== 'save') return;
    const value = pattern.value.trim();
    if (value && !validEditor(value)) {
      event.preventDefault();
      pattern.setCustomValidity('Enter an editor scheme followed by ://, {path} and {line}, in that order.');
      pattern.reportValidity();
      return;
    }
    editorUrl = value;
    try { localStorage.setItem('vibelight.editor', value); } catch (error) { /* Session only. */ }
    sourceLinks(views);
  };

  // One divider follows the active tab. Keep the preferred width when a
  // smaller window temporarily limits how far the sidebar can expand.
  var divider = document.createElement('div');
  divider.className = 'vl-divider';
  divider.tabIndex = 0;
  divider.title = 'Drag to resize the sidebar. Double-click to reset.';
  divider.setAttribute('role', 'separator');
  divider.setAttribute('aria-label', 'Sidebar width');
  divider.setAttribute('aria-orientation', 'vertical');
  var widthKey = 'vibelight.sidebarWidth';
  var defaultWidth = 280;
  var minWidth = 180;
  var preferredWidth = defaultWidth;
  var width, maxWidth, dragOffset;
  try {
    var storedWidth = Number(localStorage.getItem(widthKey));
    if (Number.isFinite(storedWidth) && storedWidth >= minWidth) preferredWidth = storedWidth;
  } catch (error) { /* Storage may be disabled for local files. */ }
  function applyWidth(value) {
    maxWidth = Math.max(minWidth, Math.floor(window.innerWidth / 2));
    width = Math.max(minWidth, Math.min(maxWidth, Math.round(value)));
    views.style.setProperty('--sidebar-width', width + 'px');
    divider.setAttribute('aria-valuemin', minWidth);
    divider.setAttribute('aria-valuemax', maxWidth);
    divider.setAttribute('aria-valuenow', width);
    divider.setAttribute('aria-valuetext', width + ' pixels');
  }
  function saveWidth(value) {
    applyWidth(value);
    preferredWidth = width;
    try { localStorage.setItem(widthKey, width); } catch (error) { /* Optional. */ }
  }
  applyWidth(preferredWidth);
  window.addEventListener('resize', function () { applyWidth(preferredWidth); });
  divider.onpointerdown = function (e) {
    if (e.button !== 0 || !e.isPrimary) return;
    dragOffset = e.clientX - width;
    divider.setPointerCapture(e.pointerId);
    divider.classList.add('dragging');
  };
  divider.onpointermove = function (e) {
    if (!e.isPrimary || !divider.hasPointerCapture(e.pointerId)) return;
    applyWidth(e.clientX - dragOffset);
  };
  divider.onlostpointercapture = function (e) {
    if (!e.isPrimary) return;
    divider.classList.remove('dragging');
    saveWidth(width);
  };
  divider.ondblclick = function () { saveWidth(defaultWidth); };
  divider.onkeydown = function (e) {
    if (e.key === 'ArrowLeft') saveWidth(width - 16);
    else if (e.key === 'ArrowRight') saveWidth(width + 16);
    else if (e.key === 'Home') saveWidth(minWidth);
    else if (e.key === 'End') saveWidth(maxWidth);
    else return;
    e.preventDefault();
  };
  views.addEventListener('mouseover', function (e) {
    var link = e.target.closest('.review nav a');
    if (link) link.title = link.scrollWidth > link.clientWidth ? link.textContent : '';
  });

  function save() {
    try {
      sessionStorage.setItem(
        TABS_KEY,
        JSON.stringify({
          tabs: tabs.map(function (tab) {
            return { stem: tab.stem, id: tab.id };
          }),
          active: active
        })
      );
    } catch (error) {
      // Storage is optional: without it a reload keeps only the shown page.
    }
  }

  function restore() {
    try {
      var saved = JSON.parse(sessionStorage.getItem(TABS_KEY) || 'null');
      if (saved && saved.tabs && saved.tabs.length) {
        return saved;
      }
    } catch (error) {
      // Nothing saved, or storage is off.
    }
    return null;
  }

  function newTab(stem, id) {
    var view = document.createElement('div');
    view.className = 'vl-view';
    view.hidden = true;
    views.appendChild(view);
    var tab = { stem: stem, id: id, view: view, shown: null, scroll: 0 };
    tabs.push(tab);
    return tabs.length - 1;
  }

  function drawTabs() {
    tabStrip.textContent = '';
    tabs.forEach(function (tab, i) {
      var button = document.createElement('div');
      button.className = 'vl-tab' + (i === active ? ' on' : '');
      button.setAttribute('role', 'tab');
      button.dataset.index = String(i);
      var label = document.createElement('span');
      label.textContent = records[tab.stem] ? records[tab.stem].title : tab.stem;
      if (tab.id.startsWith('api.')) label.textContent += ' / ' + tab.id.split(':')[0].split('.').pop();
      button.setAttribute('aria-selected', String(i === active));
      button.appendChild(label);
      if (tabs.length > 1) {
        var close = document.createElement('span');
        close.className = 'vl-close';
        close.textContent = '\u00d7';
        close.title = 'Close tab';
        button.appendChild(close);
      }
      tabStrip.appendChild(button);
    });
  }

  // A documented name sits under its comment, so the scroll goes to the
  // first comment line or box right before it, past the keywords and dim
  // attributes on its own line; a blank line between members stops it.
  function scrollTarget(el) {
    var top = el;
    var prev = el.previousElementSibling;
    while (prev && prev.matches('span.k, span.dim, span.c, div.mc')) {
      if (prev.matches('span.c, div.mc')) {
        top = prev;
      }
      prev = prev.previousElementSibling;
    }
    // A long comment should never push the selected signature off screen.
    var distance = el.getBoundingClientRect().bottom - top.getBoundingClientRect().top;
    return distance > window.innerHeight - bar.offsetHeight - 48 ? el : top;
  }

  function showPage(tab, outline) {
    var view = tab.view;
    var old = view.querySelector('.' + MARK);
    if (old) old.classList.remove(MARK);
    var id = tab.id.replace(/^full\//, '');
    var el = id ? view.querySelector('#' + CSS.escape(id)) : null;
    view.classList.remove('show-nav');
    menu.setAttribute('aria-expanded', 'false');
    var sidebar = view.querySelector('nav');
    menu.hidden = !sidebar;
    if (sidebar && sidebar.nextElementSibling !== divider) sidebar.after(divider);
    mode.textContent = outline ? 'Public API' : 'Full outline';
    menu.textContent = outline ? 'Outline' : 'Exports';
    if (outline) {
      tab.outlineId = tab.id;
      if (!sidebar) return el;
    } else {
      tab.reviewId = id;
    }
    var section = el && el.closest('main > section');
    if (!section) section = view.querySelector('main > section');
    if (!section) return null;
    var last = view.querySelector('main > section:not([hidden])');
    if (last && last !== section) last.hidden = true;
    section.hidden = false;
    var prev = view.querySelector('nav [aria-current]');
    if (prev) prev.removeAttribute('aria-current');
    function navLink(target) {
      return view.querySelector('nav a[href="#' + CSS.escape(target) + '"]');
    }
    var link = (outline && el && navLink(el.id)) || navLink(section.id);
    if (link) {
      link.setAttribute('aria-current', 'page');
      // A deep link, search result or Back can enter a collapsed module.
      for (var group = link.closest('details'); group; group = group.parentElement.closest('details')) {
        group.open = true;
      }
      var nav = link.closest('nav');
      if (link.offsetTop < nav.scrollTop || link.offsetTop + link.offsetHeight > nav.scrollTop + nav.clientHeight) {
        nav.scrollTop = link.offsetTop - nav.clientHeight / 2;
      }
    }
    return el === section ? null : el;
  }

  // A tab displays one section of the public API or the full outline. A
  // second navigation can finish while the previous page is inflating.
  function fill(tab, scroll) {
    var outline = full(tab);
    var key = (outline ? 'full:' : 'review:') + tab.stem;
    tab.loading = key;
    load(tab.stem, key, outline, function () {
      if (tab.loading !== key) return;
      if (tab.shown !== key) {
        tab.view.classList.remove('outline');
        tab.view.classList.toggle('review', !outline);
        tab.view.innerHTML = pages[key].content;
        if (outline) buildFullOutline(tab.view, records[tab.stem].kind);
        else buildReviewPaths(tab.view);
        sourceLinks(tab.view);
        tab.shown = key;
      }
      if (tabs[active] !== tab) return;
      drawTabs();
      var el = showPage(tab, outline);
      var heading = tab.view.querySelector('section:not([hidden]) h1, main > h1');
      var title = pages[key].title;
      document.title = heading ? heading.textContent + (heading.textContent.endsWith(' ' + title) ? '' : ' \u00b7 ' + title) : title;
      if (el) el.classList.add(MARK);
      if (scroll !== undefined) {
        window.scrollTo(0, scroll);
      } else if (el) {
        scrollTarget(el).scrollIntoView();
        window.scrollBy(0, -bar.offsetHeight - 8);
      } else {
        window.scrollTo(0, 0);
      }
    }, function () {
      if (tab.loading !== key) return;
      tab.shown = null;
      tab.view.textContent = 'Unable to open this page. Select Workspace to return to the list.';
    });
  }

  function activate(i, scroll) {
    if (tabs[active] && active !== i) {
      tabs[active].scroll = window.scrollY;
      tabs[active].view.hidden = true;
    }
    active = i;
    var tab = tabs[i];
    tab.view.hidden = false;
    drawTabs();
    history.replaceState(null, '', '#' + address(tab.stem, tab.id));
    save();
    fill(tab, scroll);
  }

  // Shows a page in the active tab, as a step Back can undo.
  function go(stem, id) {
    var next = '#' + address(stem, id);
    if (location.hash === next || (next === '#' && !location.hash)) {
      route();
    } else {
      location.hash = next;
    }
  }

  function open(stem, id) {
    var i = newTab(stem, id);
    activate(i);
  }

  function close(i) {
    var tab = tabs[i];
    tab.view.remove();
    tabs.splice(i, 1);
    if (!tabs.length) {
      active = -1;
      open(INDEX, '');
      return;
    }
    if (i === active) {
      active = -1;
      activate(Math.min(i, tabs.length - 1), tabs[Math.min(i, tabs.length - 1)].scroll);
    } else {
      if (i < active) {
        active -= 1;
      }
      drawTabs();
      save();
    }
  }

  // Follows the address in the active tab.
  function route() {
    var t = parse(location.hash);
    if (active < 0) {
      open(t.stem, t.id);
      return;
    }
    var tab = tabs[active];
    if (tab.stem !== t.stem) tab.reviewId = tab.outlineId = '';
    tab.stem = t.stem;
    tab.id = t.id;
    save();
    fill(tab);
  }

  function sourceLinks(view) {
    // Only the identifier links to source. Type references retain their report destinations.
    for (const name of view.querySelectorAll('.signature > strong')) {
      const owner = name.closest('.detail, section');
      const loc = owner && owner.querySelector(':scope > .heading > a.location');
      if (!loc) continue;
      const link = loc.cloneNode(false);
      link.className = 'src';
      name.replaceWith(link);
      link.append(name);
    }
    if (location.protocol !== 'file:') return;
    for (const a of view.querySelectorAll('a[href]')) {
      const href = a.dataset.source || a.getAttribute('href');
      if (!/\.rs(?:#L\d+)?$/i.test(href) || href.startsWith('#')) continue;
      const file = new URL(href, location.href);
      if (file.protocol !== 'file:') continue;
      a.dataset.source = href;
      const path = (file.host ? '//' + file.host : '') + file.pathname.replace(/^\/([a-z])%3a/i, '/$1:');
      a.href = editorUrl ? editorUrl.replace('{path}', () => path).replace('{line}', file.hash.slice(2) || '1') : href;
    }
  }

  document.addEventListener('click', function (e) {
    if (!bar.contains(e.target) && !e.target.closest('nav')) {
      tabs[active].view.classList.remove('show-nav');
      menu.setAttribute('aria-expanded', 'false');
    }
    var tabButton = e.target.closest ? e.target.closest('.vl-tab') : null;
    if (tabButton) {
      var index = Number(tabButton.dataset.index);
      if (e.target.classList.contains('vl-close')) {
        close(index);
      } else if (index !== active) {
        activate(index, tabs[index].scroll);
      }
      return;
    }
    if (e.defaultPrevented || e.button !== 0 || e.altKey || e.shiftKey) {
      return;
    }
    var a = e.target.closest ? e.target.closest('a[href]') : null;
    if (!a && !window.getSelection().toString()) {
      var row = e.target.closest('.review table:not(.representation) tbody tr');
      if (row && !row.closest('.doc, .mc')) a = row.querySelector('th a');
    }
    if (!a || a.target) {
      return;
    }
    var to = destination(a);
    if (to) {
      e.preventDefault();
      if (e.ctrlKey || e.metaKey) {
        open(to.stem, to.id);
      } else {
        go(to.stem, to.id);
      }
      return;
    }
  });

  // A middle click closes a tab, and opens a link in a new tab.
  document.addEventListener('auxclick', function (e) {
    if (e.button !== 1) {
      return;
    }
    var tabButton = e.target.closest ? e.target.closest('.vl-tab') : null;
    if (tabButton && tabs.length > 1) {
      e.preventDefault();
      close(Number(tabButton.dataset.index));
      return;
    }
    var a = e.target.closest ? e.target.closest('a[href]') : null;
    if (!a || a.target) {
      return;
    }
    var to = destination(a);
    if (to) {
      e.preventDefault();
      open(to.stem, to.id);
    }
  });

  window.addEventListener('hashchange', route);

  // Search: every declaration with an id, by its name and its path.
  var found = [];
  var chosen = 0;

  // An id reads <kind>.<path>.<name>; a facade's API heading reads
  // api.<path>.<name>, its path inside the facade.
  function describe(id, page) {
    if (id === 'overview') return { kind: 'crate', name: page, path: '', api: true };
    var parts = id.replace(/:\d+\./, '.').replace(/-\d+$/, '').split('.');
    var kind = parts.shift();
    var name = parts.pop() || '';
    if (kind === 'api') {
      return { kind: id.includes(':') ? 'member' : 'api', name: name, path: [page].concat(parts).join('::'), api: true };
    }
    return { kind: kind, name: name, path: parts.join('::'), api: false };
  }

  // Exact names first, then names that start with the query, then paths
  // that hold it; a facade's API before the crates behind it.
  function find(query) {
    var q = query.trim().toLowerCase();
    if (!q || !search) {
      return [];
    }
    var ranks = [[], [], []];
    for (var i = 0; i < search.ids.length; i += 1) {
      var entry = search.ids[i];
      var page = search.pages[entry[0]];
      var d = describe(entry[1], page);
      var name = d.name.toLowerCase();
      var rank = name === q ? 0 : name.indexOf(q) === 0 ? 1 : -1;
      if (rank < 0 && (d.path + '::' + name).toLowerCase().indexOf(q) >= 0) {
        rank = 2;
      }
      if (rank >= 0) {
        ranks[rank].push({ page: page, id: entry[1], d: d });
      }
    }
    var api = function (a, b) {
      return (b.d.api ? 1 : 0) - (a.d.api ? 1 : 0);
    };
    return ranks[0].sort(api).concat(ranks[1].sort(api), ranks[2].sort(api)).slice(0, 40);
  }

  function drawResults() {
    results.textContent = '';
    found.forEach(function (hit, i) {
      var li = document.createElement('li');
      li.className = i === chosen ? 'on' : '';
      li.dataset.index = String(i);
      li.innerHTML =
        '<span class="vl-kind"></span><span class="vl-name"></span><span class="vl-path"></span>';
      li.children[0].textContent = hit.d.kind;
      li.children[1].textContent = hit.d.name;
      li.children[2].textContent = hit.d.path;
      results.appendChild(li);
    });
    results.hidden = !found.length;
  }

  function pick(i, inNewTab) {
    var hit = found[i];
    if (!hit) {
      return;
    }
    input.value = '';
    found = [];
    drawResults();
    input.blur();
    var id = (full(tabs[active]) ? 'full/' : '') + hit.id;
    if (inNewTab) {
      open(hit.page, id);
    } else {
      go(hit.page, id);
    }
  }

  input.addEventListener('focus', function () {
    loadSearch(function () {
      found = find(input.value);
      drawResults();
    });
  });
  input.addEventListener('input', function () {
    loadSearch(function () {
      found = find(input.value);
      chosen = 0;
      drawResults();
    });
  });
  input.addEventListener('keydown', function (e) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (found.length) {
        chosen = (chosen + (e.key === 'ArrowDown' ? 1 : found.length - 1)) % found.length;
        drawResults();
      }
    } else if (e.key === 'Enter') {
      e.preventDefault();
      pick(chosen, e.ctrlKey || e.metaKey);
    } else if (e.key === 'Escape') {
      input.value = '';
      found = [];
      drawResults();
      input.blur();
    }
  });
  input.addEventListener('blur', function () {
    setTimeout(function () {
      results.hidden = true;
    }, 150);
  });
  results.addEventListener('mousedown', function (e) {
    var li = e.target.closest('li');
    if (li) {
      e.preventDefault();
      pick(Number(li.dataset.index), e.ctrlKey || e.metaKey);
    }
  });
  document.addEventListener('keydown', function (e) {
    var typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement && document.activeElement.tagName);
    if ((e.key === 'k' && (e.ctrlKey || e.metaKey)) || (e.key === '/' && !typing)) {
      e.preventDefault();
      input.focus();
      input.select();
    }
  });

  // Start: the saved tabs, then the page the address names.
  var saved = restore();
  if (saved) {
    saved.tabs.forEach(function (tab) {
      newTab(tab.stem, tab.id || '');
    });
    var want = parse(location.hash);
    var i = Math.min(Math.max(saved.active, 0), tabs.length - 1);
    tabs[i].stem = want.stem;
    tabs[i].id = want.id;
    activate(i);
  } else {
    route();
  }
})();
