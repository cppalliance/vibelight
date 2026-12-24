// The packed outline is ordered by module. Move its original nodes into
// sections once, keeping every source link and search anchor on the right page.
function buildFullOutline(view) {
  'use strict';
  const main = view.querySelector('main');
  const nav = view.querySelector('nav');
  if (!nav || !main) return; // The workspace has its own layout.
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
  function page(heading, name, parent) {
    const section = make('section');
    section.hidden = true;
    section.id = heading.id;
    heading.removeAttribute('id');
    const path = make('div', null, 'outline-path');
    if (parent) {
      path.append(link(home.id, crate));
      if (parent !== home) path.append(' / ', link(parent.id, parent.name));
    } else {
      path.textContent = 'Full outline';
    }
    const h = make('h1');
    h.append(...heading.childNodes);
    section.append(path, h);
    main.append(section);
    return {section, id:section.id, name};
  }

  const nodes = Array.from(main.children);
  const home = page(title, crate, null);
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
      const label = root ? 'Crate root' : node.textContent.replace(/ \d+$/, '').replace(crate + '::', '');
      current = page(node, label, home);
      if (module) {
        if (root) current.section.querySelector('h1').textContent = label;
        group = current;
        group.items = [];
        modules.push(group);
      } else {
        group = null;
        extra.push(current);
      }
    } else if (node.matches('h3') && group) {
      current = page(node, node.lastChild.textContent, group);
      group.items.push(current);
      declaration = true;
    } else {
      if (node.matches('pre')) {
        if (group && !declaration) current = group;
        declaration = false;
      }
      current.section.append(node);
    }
  }
  main.replaceChildren(...main.querySelectorAll(':scope > section'));
  // A single impl can list dozens of members. Keep the declaration's
  // location visible and leave the full list one click away.
  for (const source of main.querySelectorAll('p.source')) {
    const first = source.querySelector('a');
    if (!first || !source.querySelector('a ~ a') || source.textContent.length < 100) continue;
    const details = make('details', null, 'sources');
    const summary = make('summary', 'Implementation locations');
    source.before(details);
    details.append(summary, source);
    const location = first.cloneNode(true);
    location.classList.add('location');
    details.before(location);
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
  nav.replaceChildren(link(home.id, crate, 'crate-name'), make('b', 'Full outline'));
  for (const mod of modules) {
    mod.items.sort(byName);
    mod.entries = mod.items.slice();
    // Free functions and values keep their access labels on the module page.
    for (const item of mod.section.querySelectorAll(':scope > pre .src[id]')) {
      const symbol = symbols.get(item.id);
      if (symbol) mod.entries.push({id:item.id, name:symbol.textContent});
    }
  }
  if (modules.length) {
    const table = index('Module', modules);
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
    nav.append(make('h3', 'Modules'));
  }
  for (const mod of modules) {
    if (mod.items.length) {
      const table = index('Declaration', mod.items);
      const body = mod.section.querySelector(':scope > pre');
      if (body) body.before(table);
      else mod.section.append(table);
    }
    const entries = mod.entries;
    const a = link(mod.id, mod.name);
    if (!entries.length) {
      nav.append(a);
      continue;
    }
    const details = make('details', null, 'scope');
    const heading = make('summary');
    heading.append(a, make('small', String(entries.length)));
    details.append(heading);
    for (const item of entries.sort(byName)) {
      details.append(symbols.get(item.id) || link(item.id, item.name));
    }
    nav.append(details);
  }
  if (extra.length) nav.append(make('h3', 'Related'));
  for (const item of extra) nav.append(link(item.id, item.name));
}
