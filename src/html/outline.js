function buildReviewPaths(view) {
  const home = view.querySelector('nav .crate-name');
  if (!home) return;
  const links = new Map();
  const pages = [];
  for (const heading of view.querySelectorAll('main > section > .heading > h1')) {
    const title = heading.lastChild;
    const name = title.textContent.trim();
    const parts = name.split('::');
    const section = heading.closest('section');
    if (heading.firstElementChild.textContent === 'mod') links.set(name, section.id);
    title.textContent = ' ' + parts.pop();
    const path = document.createElement('div');
    path.className = 'outline-path';
    section.prepend(path);
    pages.push({path, ancestors:parts});
  }
  renderPaths(pages, home.textContent, 'overview', links);
}

// Resolve links after collecting all pages, even when a child precedes its parent.
function renderPaths(pages, crate, home, links) {
  for (const {path, ancestors} of pages) {
    function append(id, label) {
      if (!id) return path.append(label);
      const link = document.createElement('a');
      link.setAttribute('href', '#' + id);
      link.textContent = label;
      path.append(link);
    }
    append(home, crate);
    ancestors.forEach((segment, i) => {
      path.append(' / ');
      append(links.get(ancestors.slice(0, i + 1).join('::')), segment);
    });
  }
}

// The packed outline is ordered by module. Move its original nodes into
// sections once, keeping every source link and search anchor on the right page.
function buildFullOutline(view, targetKind) {
  'use strict';
  const main = view.querySelector('main');
  const nav = view.querySelector('nav');
  if (!main) return;
  if (!nav) {
    main.querySelector('h1')?.prepend(make('em', targetKind), ' ');
    return;
  }
  view.classList.add('review', 'outline');

  function make(tag, text, cls) {
    const node = document.createElement(tag);
    if (text) node.textContent = text;
    if (cls) node.className = cls;
    return node;
  }
  function link(id, name, cls) {
    const a = make('a', name, cls);
    a.setAttribute('href', '#' + id);
    return a;
  }
  function byName(a, b) {
    return a.name.localeCompare(b.name, 'en', {numeric:true, sensitivity:'base'});
  }
  function summary(doc) {
    const p = doc && doc.querySelector(':scope > p');
    return p ? p.textContent.trim().split(/(?<=\.)\s/)[0] : '';
  }
  function index(title, entries) {
    const table = make('table', null, 'outline-index');
    const row = table.createTHead().insertRow();
    row.append(make('th', title), make('th', 'Description'));
    const body = table.createTBody();
    for (const entry of entries) {
      const th = make('th');
      th.append(link(entry.id, entry.name));
      if (entry.entries) th.append(make('small', String(entry.entries.length)));
      body.insertRow().append(th, make('td', summary(entry.section.querySelector(':scope > .doc'))));
    }
    return table;
  }

  const title = main.querySelector('h1');
  const crate = title.firstChild.textContent.trim();
  const breadcrumbs = [];
  function page(heading, name, ancestors = []) {
    const section = make('section');
    section.hidden = true;
    section.id = heading.id;
    heading.removeAttribute('id');
    if (heading !== title) {
      const path = make('div', null, 'outline-path');
      breadcrumbs.push({path, ancestors});
      section.append(path);
    }
    const h = make('h1');
    if (heading === title) h.append(make('em', targetKind), ' ', ...heading.childNodes);
    else if (heading.matches('h3')) h.append(heading.querySelector('em'), ' ', name);
    else h.append(...heading.childNodes);
    section.append(h);
    main.append(section);
    return {section, id:section.id, name};
  }

  const nodes = Array.from(main.children);
  const moduleByName = new Map();
  const home = page(title, crate);
  let crateRoot;
  let current = home;
  let group;
  const modules = [];
  const extra = [];
  // An H3 always owns one declaration block. A subsequent block, including
  // its trailing macro notes, belongs to the enclosing module.
  let declaration = false;
  for (const node of nodes) {
    if (node === title) continue;
    if (node.matches('h2')) {
      declaration = false;
      const module = /^(mod\.|api\.mod(?:\.|$))/.test(node.id);
      const root = module && /^(mod\.[^.]+|api\.mod)$/.test(node.id);
      const label = root ? 'Crate root' : node.textContent.replace(/ \d+$/, '');
      const name = node.id.startsWith('api.mod.') && label.startsWith(crate + '::')
        ? label.slice(crate.length + 2) : label;
      const parts = module && !root ? name.split('::') : [];
      current = page(node, name, parts.slice(0, -1));
      if (module) {
        const h = current.section.querySelector('h1');
        if (root) {
          crateRoot = current;
          h.textContent = name;
        } else {
          h.replaceChildren(make('em', 'mod'), ' ', parts.at(-1));
          moduleByName.set(name, current);
        }
        group = current;
        group.items = [];
        modules.push(group);
      } else {
        group = null;
        extra.push(current);
      }
    } else if (node.matches('h3') && group) {
      current = page(node, node.lastChild.textContent.trim(), group === crateRoot ? [] : group.name.split('::'));
      group.items.push(current);
      declaration = true;
    } else {
      if (node.matches('pre, .export-module')) {
        if (group && !declaration) current = group;
        declaration = false;
      }
      current.section.append(node);
    }
  }
  main.replaceChildren(...main.querySelectorAll(':scope > section'));
  renderPaths(breadcrumbs, crate, home.id, new Map(modules.map(m => [m.name, m.id])));
  for (const marker of main.querySelectorAll('.export-module')) {
    const name = marker.textContent;
    const mod = moduleByName.get(name);
    const heading = make('h2', null, 'export-module');
    heading.append(mod ? link(mod.id, name) : name);
    const block = marker.nextElementSibling;
    marker.replaceWith(heading);
    const doc = mod?.section.querySelector(':scope > .doc');
    if (doc) heading.after(doc.cloneNode(true));
    if (!block?.matches('pre')) continue;
    for (const keyword of block.querySelectorAll('code > .k')) {
      if (keyword.textContent !== 'using') continue;
      const text = keyword.nextSibling;
      const target = text?.nextSibling;
      if (target?.nodeName === 'A') {
        target.title = target.textContent;
        target.textContent = target.textContent.split('::').pop();
      } else if (text?.nodeType === Node.TEXT_NODE) {
        text.textContent = text.textContent.replace(/^([^\n]*?)(?:crate::|self::)?([^\s=]+)::([^\s:]+)(?=\s|$)/,
          (all, prefix, path, item) => path === name ? prefix + item : all);
      }
    }
  }
  for (const token of main.querySelectorAll('pre > code > .k')) {
    if (!/^(?:pub(?:\([^)]+\))?|private):?$/.test(token.textContent)) continue;
    token.classList.add('access');
    if (token.textContent.endsWith(':')) {
      token.classList.add('access-section');
      token.textContent = token.textContent.slice(0, -1);
    }
  }
  const stamp = home.section.querySelector('.stamp');
  if (stamp) home.section.prepend(stamp);
  // Both layouts already encode emphasis, aliases and function suffixes
  // in their original links. Retain a single copy of each symbol.
  const symbols = new Map();
  for (const a of nav.querySelectorAll('ul.modules a, ul.symbols a')) {
    const id = a.getAttribute('href').slice(1);
    if (!symbols.has(id)) symbols.set(id, a);
  }
  nav.replaceChildren(link(home.id, crate, 'crate-name'));
  for (const mod of modules) {
    mod.items.sort(byName);
    mod.entries = mod.items.slice();
    // Free functions and values keep their access labels on the module page.
    for (const item of mod.section.querySelectorAll(':scope > pre .src[id]')) {
      const symbol = symbols.get(item.id);
      if (symbol) mod.entries.push({id:item.id, name:symbol.textContent});
    }
  }
  const submodules = modules.filter(mod => mod !== crateRoot);
  if (submodules.length) {
    const table = index('Module', submodules);
    table.querySelector('th').append(make('small', 'Items'));
    // Put the module list within reach even when the crate has a long guide.
    const doc = home.section.querySelector(':scope > .doc');
    if (doc) {
      const intro = doc.querySelector(':scope > p:first-child');
      if (intro) doc.before(intro);
      doc.before(table);
    } else home.section.querySelector('h1').after(table);
    const api = home.section.querySelector('#api');
    if (api) table.before(api);
  }
  const scopeByPath = new Map();
  const totals = new Map();
  for (const mod of submodules) {
    let path = '';
    for (const part of mod.name.split('::')) {
      path = path ? path + '::' + part : part;
      totals.set(path, (totals.get(path) || 0) + mod.entries.length);
    }
  }
  function ensureScope(path) {
    if (scopeByPath.has(path)) return scopeByPath.get(path);
    const parts = path.split('::');
    const short = parts[parts.length - 1];
    const mod = moduleByName.get(path);
    const details = make('details', null, 'scope');
    const heading = make('summary');
    heading.append(mod ? link(mod.id, short) : make('span', short));
    heading.append(make('small', String(totals.get(path))));
    details.append(heading);
    if (parts.length > 1) {
      ensureScope(parts.slice(0, -1).join('::')).append(details);
    } else {
      nav.append(details);
    }
    scopeByPath.set(path, details);
    return details;
  }
  function populate(mod, parent) {
    if (mod.items.length) {
      const table = index('Declaration', mod.items);
      const body = mod.section.querySelector(':scope > .export-module, :scope > pre');
      if (body) body.before(table);
      else mod.section.append(table);
    }
    for (const item of mod.entries.sort(byName)) {
      parent.append(symbols.get(item.id) || link(item.id, item.name));
    }
  }
  if (crateRoot) {
    const a = link(crateRoot.id, 'Crate');
    const count = crateRoot.entries.length;
    if (count) {
      const details = make('details', null, 'scope');
      const heading = make('summary');
      heading.append(a, make('small', String(count)));
      details.append(heading);
      populate(crateRoot, details);
      nav.append(details);
    } else nav.append(a);
  }
  if (submodules.length) nav.append(make('h3', 'Modules'));
  for (const mod of submodules) populate(mod, ensureScope(mod.name));
  if (extra.length) nav.append(make('h3', 'Related'));
  for (const item of extra) nav.append(link(item.id, item.name));
  // Leave the definition in place. Move each impl with its member and macro notes.
  for (const source of main.querySelectorAll('section > p.source')) {
    const first = source.querySelector('a');
    if (!first || !first.nextElementSibling) continue;
    const list = make('ul', null, 'sources');
    let row;
    for (let node = first.nextSibling; node;) {
      const next = node.nextSibling;
      if (node.nodeName === 'A') {
        row = make('li');
        list.append(row);
      }
      if (node.nodeType === Node.TEXT_NODE && next && next.nodeName === 'A') {
        node.textContent = node.textContent.replace(/, (impl )?$/, '');
      }
      if (row) row.append(node);
      node = next;
    }
    if (row) source.parentElement.append(make('h2', 'Implementation locations'), list);
  }
}
