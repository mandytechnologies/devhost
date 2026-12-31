'use strict';
// DevHost window. Plain JavaScript, no build step. Talks to the Rust side through Tauri commands.

const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);

const S = {
  page: 'sites',
  sites: [],
  services: { web: false, php: false, db: false, mail: false, ready: true },
  components: [],
  dl: '',            // live download progress text
  checks: null,
  q: '',
  busy: {},          // key (site name or '*') -> label such as "Starting…"
  pending: null,     // a site being added, not in the list yet
  panel: null,       // name of the site shown in the side panel
  php: ['8.1', '8.2', '8.3', '8.4', '8.5'],
  search: null,
  dbs: null,         // every database on the MySQL server (null: not loaded)
  dbErr: '',
  dbSel: [],         // ticked database names
  dbQ: '',
  logsSite: null,
  logs: '',
  loaded: false,
};

const $ = (s, el = document) => el.querySelector(s);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const tilde = (p) => String(p || '').replace(/^\/Users\/[^/]+/, '~');
const slug = (s) => String(s || '').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');

const ICON = {
  sites: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"/>',
  services: '<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>',
  databases: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/>',
  mail: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="m3 7 9 6 9-6"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>',
  apache: '<path d="M12 3 4 7v5c0 4.4 3.4 8.2 8 9 4.6-.8 8-4.6 8-9V7z"/><path d="M9 12l2 2 4-4"/>',
  mysql: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v6c0 1.7 3.6 3 8 3s8-1.3 8-3V6M4 12v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/>',
  ports: '<path d="M7 4v16M7 4 4 7M7 4l3 3M17 20V4M17 20l-3-3M17 20l3-3"/>',
  settings: '<path d="M4 7h10M18 7h2M4 17h2M10 17h10"/><circle cx="16" cy="7" r="2"/><circle cx="8" cy="17" r="2"/>',
  logs: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>',
};
const NAV = [['sites', 'Sites'], ['services', 'Services'], ['databases', 'Databases'], ['mail', 'Mail catcher'], ['search', 'Search Engine'], ['apache', 'Apache'], ['mysql', 'MySQL'], ['ports', 'Ports'], ['logs', 'Logs'], ['settings', 'Settings']];

// ---------- helpers ----------

function toast(msg, isErr = false, ttl = 0) {
  // A new message replaces the old one, so an old error never stays on screen.
  $('#toast-root').querySelectorAll('.toast').forEach((t) => t.remove());
  const el = document.createElement('div');
  el.className = 'toast' + (isErr ? ' err' : '');
  el.innerHTML = `<div>${esc(msg)}</div><button aria-label="Dismiss">×</button>`;
  el.querySelector('button').onclick = () => el.remove();
  $('#toast-root').appendChild(el);
  // Errors stay until closed (so they can be read or copied) unless the caller gives a time.
  if (ttl || !isErr) setTimeout(() => el.remove(), ttl || 4500);
}

// ---------- button loaders ----------
// A button that starts slow work shows a spinner and fades until the work finishes, so a
// click always gives feedback. Buttons are remembered by their data-* attributes (or id or
// text), because the page is often redrawn while the work runs.
const loadingKeys = new Map();
let lastBtn = null;
const MIN_LOADER_MS = 500;
function btnKey(b) {
  const d = [...b.attributes].filter((a) => a.name.startsWith('data-')).map((a) => `${a.name}=${a.value}`).join('&');
  return d || (b.id ? `#${b.id}` : `text:${b.textContent.trim()}`);
}
function paintLoading() {
  document.querySelectorAll('button.btn').forEach((b) => b.classList.toggle('loading', !b.classList.contains('svc') && loadingKeys.has(btnKey(b))));
}
function track(btn, work) {
  if (!btn || !work || typeof work.then !== 'function' || btn.classList.contains('svc')) return work;
  const key = btnKey(btn);
  const started = Date.now();
  loadingKeys.set(key, (loadingKeys.get(key) || 0) + 1);
  paintLoading();
  const done = () => setTimeout(() => {
    const n = (loadingKeys.get(key) || 1) - 1;
    if (n) loadingKeys.set(key, n); else loadingKeys.delete(key);
    paintLoading();
  }, Math.max(0, MIN_LOADER_MS - (Date.now() - started)));
  work.then(done, done);
  return work;
}
new MutationObserver(() => { if (loadingKeys.size) paintLoading(); }).observe(document.body, { childList: true, subtree: true });

function confirmBox(title, text, okLabel, onOk, okClass = 'danger') {
  const opener = lastBtn;
  const root = $('#modal-root');
  root.innerHTML = `<div class="scrim" data-close></div>
    <div class="modal" role="dialog" aria-label="${esc(title)}"><h2>${esc(title)}</h2>
    <p style="margin:0 0 18px;color:var(--soft);line-height:1.5">${esc(text)}</p>
    <div class="acts"><button class="btn ghost" data-close>Cancel</button><button class="btn ${okClass}" id="ok">${esc(okLabel)}</button></div></div>`;
  root.onclick = (e) => { if (e.target.closest('[data-close]')) root.innerHTML = ''; };
  $('#ok', root).onclick = () => { root.innerHTML = ''; track(opener, Promise.resolve(onOk())); };
}

// Run a slow action with a busy label on `key`, show errors, then refresh.
async function act(key, label, fn, okMsg) {
  if (label) S.busy[key] = label;
  if (label) pollProgress();
  update();
  try {
    const r = await fn();
    const msg = typeof okMsg === 'function' ? okMsg(r) : okMsg;
    if (msg) toast(msg);
    return r;
  } catch (e) {
    toast(String(e), true);
  } finally {
    delete S.busy[key];
    await refresh();
  }
}

const siteBusy = (name) => S.busy[name] || S.busy['*'] || null;

// ---------- data ----------

// Show only the version number, like 8.19.21, not 8.19.21-darwin-x86_64.
const cleanVer = (v) => String(v || '').replace(/-(darwin|macos|linux)[\w.-]*$/, '');

async function refresh() {
  try {
    const [sites, services, cfg] = await Promise.all([invoke('list_sites'), invoke('services'), invoke('settings').catch(() => null)]);
    S.sites = sites;
    S.services = services;
    if (cfg && S.page !== 'ports') S.cfg = cfg;
    S.loaded = true;
  } catch (e) {
    S.loaded = true;
    toast(String(e), true);
  }
  update();
}

async function loadComponents() {
  try { S.components = await invoke('components'); } catch (_) {}
  if (S.page === 'services') render();
}

const fmtBytes = (b) => (b >= 1048576 ? `${(b / 1048576).toFixed(0)} MB` : `${Math.max(1, Math.round(b / 1024))} KB`);

// While programs download, show what is coming in. Stops by itself when nothing is running.
let dlTimer = null;
function pollProgress() {
  if (dlTimer) return;
  dlTimer = setInterval(async () => {
    let p = null;
    try { p = await invoke('progress'); } catch (_) {}
    const amount = p ? (p.percent != null ? ` ${p.percent}%` : p.bytes ? ` ${fmtBytes(p.bytes)}` : '') : '';
    const next = p ? `${p.stage || `Downloading ${p.label}`}…${amount}` : '';
    const pct = p && p.percent != null ? p.percent : null;
    if (next !== S.dl) { S.dl = next; S.dlPct = pct; banner(); update(); }
    if (!Object.keys(S.busy).length && !S.pending) { clearInterval(dlTimer); dlTimer = null; S.dl = ''; banner(); }
  }, 700);
}

async function loadChecks() {
  try { S.checks = await invoke('doctor'); } catch (e) { toast(String(e), true); }
  if (S.page === 'services') render();
}

// ---------- MySQL versions ----------

const dbVersions = () => (S.cfg && S.cfg.mysql_versions) || [{ id: '8.4', port: (S.cfg && S.cfg.mysql_port) || 3306, enabled: true, installed: true, running: !!S.services.db, sites: [] }];
const dbVersion = (id) => dbVersions().find((v) => v.id === id) || { id, port: '', enabled: false, running: false, sites: [] };
// Versions other than 8.4 that at least one site uses.
const extraVersions = () => dbVersions().filter((v) => v.id !== '8.4' && v.sites.length);
// A database on 8.4 is named by itself; one on another version as "5.7:name".
const dbKey = (d) => ((d.mysql || '8.4') === '8.4' ? d.name : `${d.mysql}:${d.name}`);
const dbLabel = (key) => (key.includes(':') ? `${key.split(':')[1]} (MySQL ${key.split(':')[0]})` : key);
const dbOnKey = (key) => (S.dbs || []).find((d) => dbKey(d) === key);

// ---------- shell ----------

function renderSidebar() {
  $('#sidebar').innerHTML = `
    <div class="brand" data-tauri-drag-region><div class="logo"><svg width="17" height="17" viewBox="0 0 102 101" fill="#fff" aria-hidden="true"><path d="M53.9515 0.89612C55.882 2.18301 55.9388 3.95551 56.0361 7.0149C56.0523 8.46366 56.0442 10.1309 56.0442 11.9277C56.0442 16.8325 56.0442 21.9557 56.0442 26.8524C56.0442 32.7041 55.9712 35.982 53.8055 40.2716C50.7962 46.2609 45.321 51.5865 39.0834 54.2736C33.9003 56.645 26.1783 55.7385 19.8028 55.9166C16.9071 55.9166 13.7436 55.9166 10.9209 55.9166C7.66014 55.8114 5.36464 56.2403 2.63112 55.2934C-0.897308 53.8203 -0.824305 47.0298 2.53378 45.492C5.1213 44.4803 7.32758 44.8769 10.7911 44.7798C13.8329 44.7798 17.0774 44.7798 20.1435 44.7798C26.8921 44.6988 33.4623 45.5244 38.1182 41.429C40.3082 39.6403 42.328 37.4388 43.5122 34.857C45.5968 30.454 44.6965 22.6113 44.8911 16.9296C44.8911 14.372 44.8911 11.782 44.8911 9.50774C44.8911 6.53738 44.8668 4.19023 45.54 2.67672C46.8622 -0.317924 51.291 -0.601201 53.919 0.847559L53.9596 0.871839L53.9515 0.89612Z"/><path d="M85.715 8.94125C88.7324 9.63731 93.7128 14.3397 91.8309 17.7309C91.0928 19.204 89.6571 20.5637 88.4323 21.802C84.2793 25.8246 78.7311 31.2635 74.643 35.1646C72.9234 36.7995 70.7658 38.6125 68.3649 37.4956C65.4123 36.1196 61.0809 32.0243 63.5062 28.5764C64.2524 27.4433 65.315 26.3911 66.3127 25.3875C69.7276 22.0125 74.7079 17.1158 78.3823 13.498C81.3511 10.7542 82.8355 8.64179 85.6582 8.94935H85.715V8.94125Z"/><path d="M31.702 62.788C33.7542 63.3788 35.8712 65.5317 37.0474 67.3852C38.5074 69.5057 38.1181 71.6505 36.4228 73.4797C31.2883 78.9105 24.8966 85.264 19.4864 90.4601C18.0182 91.7712 16.3067 92.6049 14.4898 91.6984C12.2267 90.5734 9.94744 88.202 9.12008 85.7739C8.28461 83.0706 10.7423 81.0229 12.4295 79.2099C15.82 75.8025 20.8004 70.8249 24.4667 67.1423C27.1921 64.6009 28.8063 62.2052 31.6371 62.7718L31.6939 62.788H31.702Z"/><path d="M100.365 46.8193L100.34 46.7788C98.556 43.857 93.0808 44.8607 89.5199 44.6664C84.7829 44.6664 79.8431 44.6664 75.1142 44.6664C69.6715 44.6826 66.3864 44.7231 62.3875 46.3337C55.3064 49.1826 49.1823 55.2933 46.3596 62.4481C44.1127 67.7818 44.9239 75.5031 44.7697 81.9861C44.7697 84.746 44.7697 87.7569 44.7697 90.4521C44.859 93.5276 44.494 95.7129 45.4105 98.3029C46.8625 101.71 52.7513 101.807 54.8116 99.0556C55.3145 98.3514 55.5578 97.5502 55.7038 96.6841C55.9796 95.0249 55.9309 92.7911 55.939 90.2335V86.2596C55.939 83.2325 55.939 80.1812 55.939 77.1866C55.9553 71.4563 56.0932 67.8708 58.6726 63.9292C64.7966 54.9858 71.9508 55.779 82.4144 55.8032C85.5211 55.8032 88.8548 55.8032 91.9128 55.8032C94.7923 55.8032 97.0878 55.7871 98.5722 55.0991C101.508 53.7555 101.882 49.4174 100.373 46.8193H100.365Z"/><path d="M76.4121 67.2314C73.6299 64.6415 71.9833 62.2134 69.0632 62.7718L69.0064 62.788C66.9624 63.3465 64.8372 65.3699 63.6773 67.1991C62.2173 69.3034 62.7851 71.432 64.4641 73.2126C69.6878 78.6596 76.5419 85.4745 81.7656 90.452C84.4099 92.9368 86.8838 92.3379 89.3821 90.0393C92.2211 87.4007 93.6162 84.5842 90.5664 81.4519C86.389 77.0166 80.9301 71.8124 76.4202 67.2395L76.4121 67.2314Z"/><path d="M14.8064 9.05438C17.6697 8.46354 19.2676 10.7702 22.0498 13.3278C25.7729 16.9942 30.8587 21.988 34.3466 25.4278C36.8043 27.8478 39.4324 30.3568 36.9828 33.8128C36.0013 35.3182 34.4196 36.8479 32.7973 37.5358C30.372 38.6851 28.2144 36.7265 26.4867 35.0754C22.7636 31.4575 16.7612 25.5249 12.7299 21.5671C11.6105 20.4421 10.3695 19.2523 9.58271 17.9655C7.3602 14.5904 11.6673 10.058 14.7415 9.06247L14.7983 9.04628L14.8064 9.05438Z"/></svg></div><b>DevHost</b></div>
    <div class="eyebrow">Workspace</div>
    ${NAV.map(([id, label]) => `<button class="nav ${S.page === id ? 'on' : ''}" data-nav="${id}"><svg viewBox="0 0 24 24" aria-hidden="true">${ICON[id]}</svg>${label}</button>`).join('')}
    <div class="spacer"></div>
    <div id="verbox">${verHtml()}</div>`;
}

// ---------- app settings ----------

S.settings = S.settings || null;

async function loadSettings() {
  try { S.settings = await invoke('get_app_settings'); } catch (_) { S.settings = S.settings || { launch_at_login: false, auto_update: false }; }
  if (S.page === 'settings') render();
}

// ---------- import from MAMP Pro ----------
S.mamp = { busy: '', lines: null, error: '', conf: null, added: 0, skip: new Set() };

async function mampRun(apply) {
  const m = S.mamp;
  if (m.busy) return;
  const pending = apply ? (m.lines || []).filter((l) => l.changes && !m.skip.has(l.domain)).length : 0;
  m.busy = apply ? 'Adding sites…' : 'Reading MAMP Pro…';
  m.error = '';
  m.added = 0;
  render();
  try {
    m.lines = await invoke('import_mamp', { apply, conf: m.conf, skip: apply ? [...m.skip] : [] });
    if (apply) {
      m.skip.clear();
      m.added = m.lines.filter((l) => l.changes).length;
      toast(m.added ? `${m.added} site(s) imported` : 'Nothing was imported', m.added < pending);
    }
  } catch (e) {
    m.error = String(e);
    m.lines = null;
  }
  m.busy = '';
  if (apply) await refresh();
  if (S.page === 'settings') render();
}

async function mampChooseFolder() {
  try {
    const dir = await invoke('choose_mamp_conf');
    if (dir) { S.mamp.conf = dir; mampRun(false); }
  } catch (e) { toast(String(e), true); }
}

// One row of an import list. A row that will be imported is highlighted and can be skipped.
function mampRow({ title, sub, mono, status, ok, ready, skipped, kind, locked, pick = '' }) {
  const state = skipped ? ' skipped' : ready ? ' ready' : '';
  const note = skipped ? 'skipped' : status;
  return `<div class="line improw${state}"><div class="grow"><div class="t">${esc(title)}</div><div class="s${mono ? ' mono' : ''}">${esc(sub)}</div></div>
    <div class="imp${ok ? '' : ' bad'}">${esc(note)}</div>
    ${pick}
    ${ready || skipped ? `<button class="btn ghost sm" data-mampskip="${kind}" data-key="${esc(title)}" aria-label="${skipped ? 'Include' : 'Skip'} ${esc(title)}" ${locked ? 'disabled' : ''}>${skipped ? 'Include' : 'Skip'}</button>` : ''}</div>`;
}

function mampToggleSkip(kind, key) {
  const set = kind === 'db' ? S.mampDb.skip : S.mamp.skip;
  if (!set.delete(key)) set.add(key);
  render();
}

// "Skip all" and "Include all" above a list. Shown when there are at least two rows to choose from.
function mampAll(kind, keys, locked) {
  if (keys.length < 2) return '';
  const set = kind === 'db' ? S.mampDb.skip : S.mamp.skip;
  const skipped = keys.filter((k) => set.has(k)).length;
  const button = (all, label, off) => `<button class="btn ghost sm" data-mampall="${all}" data-kind="${kind}" ${off || locked ? 'disabled' : ''}>${label}</button>`;
  return `<div class="impall"><span>${keys.length - skipped} of ${keys.length} selected</span>${button('include', 'Include all', !skipped)}${button('skip', 'Skip all', skipped === keys.length)}</div>`;
}

function mampSkipAll(kind, skip) {
  const set = kind === 'db' ? S.mampDb.skip : S.mamp.skip;
  const rows = kind === 'db' ? S.mampDb.list : S.mamp.lines;
  set.clear();
  if (skip) (rows || []).filter((r) => r.changes).forEach((r) => set.add(kind === 'db' ? r.name : r.domain));
  render();
}

function mampSection() {
  const m = S.mamp;
  const lines = m.lines || [];
  const done = m.lines && m.added > 0;
  // A skipped row comes back from the app as "no change", so look at the skip list too.
  const count = lines.filter((l) => l.changes && !m.skip.has(l.domain)).length;
  const rows = lines.map((l) => mampRow({ title: l.domain, sub: l.folder, mono: true, status: `PHP ${l.php} · ${l.status}`, ok: l.ok,
    ready: !done && l.changes, skipped: !done && m.skip.has(l.domain), kind: 'site', locked: !!m.busy })).join('');
  return `<div class="sec">Move from MAMP Pro</div>
    <div class="line"><div class="grow"><div class="t">Import from MAMP Pro</div><div class="s">Bring your sites, folders, PHP versions and aliases into DevHost. You see the list before anything is added. MAMP Pro is not changed.</div></div>
      <button class="btn" data-mamp="preview" ${m.busy ? 'disabled' : ''}>${m.busy ? esc(m.busy) : m.lines ? 'Read again' : 'Import from MAMP'}</button></div>
    ${m.error ? `<div class="card" role="alert"><p>${esc(m.error)}</p><div class="stack" style="margin-top:10px"><button class="btn sm" data-mamp="folder">Choose MAMP Pro's conf folder</button></div></div>` : ''}
    ${done ? '' : mampAll('site', lines.filter((l) => l.changes).map((l) => l.domain), !!m.busy)}
    ${rows}
    ${m.lines && !done && count ? `<div class="stack" style="margin-top:10px"><button class="btn" data-mamp="apply" ${m.busy ? 'disabled' : ''}>Add ${count} site${count === 1 ? '' : 's'}</button></div>` : ''}
    ${m.lines && !done && !count ? `<div class="card"><p>${m.skip.size ? 'Every new site is skipped.' : 'There is nothing new to add.'}</p></div>` : ''}
    ${done ? '<div class="card" role="status"><p>Done. Quit MAMP Pro, then press <b>Start services</b> on the Sites page. To copy the database contents, use <b>Import databases from MAMP</b> below.</p></div>' : ''}`;
}

S.mampDb = { busy: '', list: null, error: '', pass: 'root', skip: new Set() };

async function mampDbFind() {
  const m = S.mampDb;
  if (m.busy) return;
  m.busy = 'Reading MAMP…';
  m.error = '';
  render();
  try { m.list = await invoke('mamp_databases', { password: m.pass }); }
  catch (e) { m.error = String(e); m.list = null; }
  m.busy = '';
  if (S.page === 'settings') render();
}

async function mampDbCopy() {
  const m = S.mampDb;
  if (m.busy) return;
  const todo = (m.list || []).filter((d) => d.changes && !m.skip.has(d.name));
  let copied = 0;
  for (const [i, d] of todo.entries()) {
    m.busy = `Copying ${i + 1} of ${todo.length}: ${d.name}…`;
    d.status = 'copying…';
    if (S.page === 'settings') render();
    try {
      Object.assign(d, await invoke('copy_mamp_database', { name: d.name, password: m.pass, version: d.version }));
      if (d.status.startsWith('copied')) copied++;
    } catch (e) {
      d.status = `failed: ${e}`;
      d.ok = false;
    }
    d.changes = false;
  }
  m.busy = '';
  S.dbs = null;
  toast(`Copied ${copied} of ${todo.length} database(s)`, copied < todo.length);
  if (S.page === 'settings') render();
}

function mampDbSection() {
  const m = S.mampDb;
  const list = m.list || [];
  const count = list.filter((d) => d.changes && !m.skip.has(d.name)).length;
  const skippedAll = !count && list.some((d) => d.changes);
  const rows = list.map((d) => mampRow({ title: d.name, sub: mampDbSub(d), pick: mampDbPick(d, !!m.busy), status: d.status, ok: d.ok,
    ready: d.changes, skipped: d.changes && m.skip.has(d.name), kind: 'db', locked: !!m.busy })).join('');
  return `<div class="line"><div class="grow"><div class="t">Import databases from MAMP</div><div class="s">Copies the tables and content. Start MySQL in MAMP, and press Start services in DevHost first. Databases that already have tables in DevHost are left as they are.</div></div>
      <label class="s" for="mamp-pass">MAMP password</label><input id="mamp-pass" type="password" value="${esc(m.pass)}" style="width:110px" ${m.busy ? 'disabled' : ''}>
      <button class="btn" data-mamp="dbfind" ${m.busy ? 'disabled' : ''}>${m.list ? 'Read again' : 'Find databases'}</button></div>
    ${m.busy ? `<div class="card" role="status"><div class="t" style="font-weight:600">${esc(m.busy)}</div><div class="pbar ind" aria-hidden="true"><span></span></div></div>` : ''}
    ${m.error ? `<div class="card" role="alert"><p>${esc(m.error)}</p></div>` : ''}
    ${mampAll('db', list.filter((d) => d.changes).map((d) => d.name), !!m.busy)}
    ${rows}
    ${count && !m.busy ? `<div class="stack" style="margin-top:10px"><button class="btn" data-mamp="dbcopy">Copy ${count} database${count === 1 ? '' : 's'}</button></div>` : ''}
    ${m.list && !count && !m.busy ? `<div class="card"><p>${skippedAll ? 'Every remaining database is skipped.' : 'There is nothing left to copy.'}</p></div>` : ''}`;
}

document.addEventListener('input', (e) => { if (e.target.id === 'mamp-pass') S.mampDb.pass = e.target.value; });
// What is "already there" depends on the version picked for that database.
document.addEventListener('change', (e) => {
  const name = e.target.getAttribute && e.target.getAttribute('data-mampver');
  if (!name) return;
  const d = (S.mampDb.list || []).find((x) => x.name === name);
  d.version = e.target.value;
  const have = (d.have || {})[d.version] || 0;
  d.changes = !have && d.tables > 0;
  d.status = have ? `already in DevHost (${have} tables), left as it is` : d.tables ? 'ready to copy' : 'empty in MAMP, nothing to copy';
  S.mampDb.skip.delete(name);
  render();
});

// The version menu on one database row, and what it means for the site that uses it.
function mampDbPick(d, locked) {
  const on = dbVersions().filter((v) => v.enabled);
  if (on.length < 2 || !d.ok || !d.tables || !d.version) return '';
  return `<select class="mampver" data-mampver="${esc(d.name)}" aria-label="MySQL version for ${esc(d.name)}" ${locked ? 'disabled' : ''}>${on.map((v) => `<option value="${v.id}" ${v.id === d.version ? 'selected' : ''}>MySQL ${v.id}</option>`).join('')}</select>`;
}
function mampDbSub(d) {
  const site = d.site && siteByName(d.site);
  const move = site && d.changes && d.version !== (site.mysql || '8.4') ? `, moves to MySQL ${d.version}` : '';
  return `${d.tables} tables · ${d.mb} MB${d.site ? ` · used by ${d.site}${move}` : ''}`;
}

// ---------- theme ----------

const THEMES = [['system', 'System default', 'Matches your Mac'], ['light', 'Light', ''], ['dark', 'Dark', '']];
function getTheme() { try { return localStorage.getItem('devhost-theme') || 'system'; } catch (_) { return 'system'; } }
function applyTheme() {
  const t = getTheme();
  const dark = t === 'dark' || (t === 'system' && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}
function setTheme(t) {
  try { localStorage.setItem('devhost-theme', t); } catch (_) {}
  applyTheme();
  render();
}
applyTheme();
if (window.matchMedia) window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', applyTheme);

function pageSettings() {
  const s = S.settings || { launch_at_login: false, auto_update: false };
  const row = (key, title, text) => `<div class="line"><div class="grow"><div class="t">${title}</div><div class="s">${text}</div></div><button class="switch ${s[key] ? 'on' : ''}" role="switch" aria-checked="${!!s[key]}" aria-label="${title}" data-appset="${key}"></button></div>`;
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Settings</h1><div class="sub">How DevHost itself behaves</div></div></div>
    <div class="scroll"><div class="body">
      <div class="sec">Appearance</div>
      <div class="line"><div class="grow"><div class="t">Theme</div><div class="s">Choose a light or dark look, or follow your Mac.</div></div>
        <div class="seg" role="radiogroup" aria-label="Theme">${THEMES.map(([id, label]) => `<button class="${getTheme() === id ? 'on' : ''}" role="radio" aria-checked="${getTheme() === id}" data-theme-pick="${id}">${label}</button>`).join('')}</div></div>
      <div class="sec">Startup</div>
      ${row('launch_at_login', 'Open DevHost when I log in', 'DevHost opens when you sign in to your Mac, so it can check for updates and start in the menu bar.')}
      <div class="sec">Updates</div>
      ${row('auto_update', 'Install updates automatically', 'When a new version is found, DevHost downloads it and restarts at once. Your services stop for a few seconds, then start again when you press Start services.')}
      <div class="card"><p>Version ${esc(S.ver || '')}. DevHost looks for updates when it opens and every 6 hours. You can also press <b>Check for updates</b> at the bottom of the sidebar.</p></div>
      ${mampSection()}
      ${mampDbSection()}
    </div></div>`;
}

async function toggleSetting(key) {
  const cur = S.settings || { launch_at_login: false, auto_update: false };
  const next = { ...cur, [key]: !cur[key] };
  try {
    S.settings = await invoke('set_app_settings', { launchAtLogin: next.launch_at_login, autoUpdate: next.auto_update });
    toast(S.settings[key] ? 'Switched on' : 'Switched off');
    if (key === 'auto_update' && S.settings.auto_update) checkUpdate(false);
  } catch (e) { toast(String(e), true, 8000); }
  render();
}

// ---------- app updates ----------

S.ver = S.ver || '';
S.update = S.update || null;

function verHtml() {
  const u = S.update;
  const v = S.ver ? `Version ${esc(S.ver)}` : 'DevHost';
  if (S.installing) {
    const p = S.updProgress;
    const pct = p && p.total ? Math.min(100, Math.round((p.done / p.total) * 100)) : null;
    const mb = p ? (p.done / 1048576).toFixed(0) : '0';
    return `<div class="ver">${v}</div>
      <div class="upd"><b>${pct === null ? 'Downloading…' : `Downloading… ${pct}%`}</b>
      <div class="pbar"><i style="width:${pct === null ? 8 : pct}%"></i></div>
      <span class="s">${mb} MB. DevHost restarts when it is done.</span></div>`;
  }
  if (u && u.available) {
    return `<div class="ver">${v}</div>
      <div class="upd"><b>Version ${esc(u.version)} is available</b>
      <button class="btn sm" data-installupdate>Update and restart</button></div>`;
  }
  return `<div class="ver">${v}</div><div class="ver"><button class="btn ghost sm" data-checkupdate>Check for updates</button></div>`;
}

function paintVer() { const el = $('#verbox'); if (el) el.innerHTML = verHtml(); }

// manual: the person pressed the button, so say what happened. Otherwise stay quiet unless there is news.
async function checkUpdate(manual) {
  try {
    const u = await invoke('check_update');
    S.update = u;
    paintVer();
    if (u.available && S.settings && S.settings.auto_update) return installUpdate();
    if (u.available) toast(`DevHost ${u.version} is available`);
    else if (manual) toast(u.configured ? 'You are already up to date. Check again later.' : 'Updates are not set up yet. Run scripts/setup-updates.sh (see the README).', !u.configured, 6000);
  } catch (e) { if (manual) toast(String(e), true, 6000); }
}

async function installUpdate() {
  if (S.installing) return;
  S.installing = true; S.updProgress = null; paintVer();
  try { await invoke('install_update'); }
  catch (e) { toast(String(e), true); }
  S.installing = false; paintVer();
}

// Download progress from the engine: shown in the sidebar box.
try {
  const ev = window.__TAURI__ && window.__TAURI__.event;
  if (ev) ev.listen('update-progress', (e) => { S.updProgress = e.payload; paintVer(); });
} catch (_) {}

function banner() {
  const el = $('#banner');
  const working = Object.keys(S.busy).length || S.pending;
  if (S.loaded && !S.services.ready) {
    const msg = S.dl || (working ? 'Getting ready…' : '');
    el.innerHTML = `<div class="banner"><span class="grow">${msg
      ? `<b>${esc(msg)}</b> This only happens once.`
      : '<b>DevHost needs to download its programs.</b> Web server, PHP, database and mail catcher, about 330 MB, one time only.'}</span>${msg ? '' : '<button class="btn sm" data-fix="setup">Download now</button>'}</div>`;
  } else {
    el.innerHTML = '';
  }
}

function render() {
  S.sig = null;
  renderSidebar();
  banner();
  // Keep the scroll position: this runs every few seconds on some pages.
  const keep = $('#page .scroll');
  const top = keep ? keep.scrollTop : 0;
  const same = keep && keep.dataset.page === S.page;
  const pages = { sites: pageSites, services: pageServices, databases: pageDatabases, mail: pageMail, search: pageSearch, apache: pageApache, mysql: pageMysql, ports: pagePorts, logs: pageLogs, settings: pageSettings };
  $('#page').innerHTML = pages[S.page]();
  const next = $('#page .scroll');
  if (next) {
    next.dataset.page = S.page;
    if (same) next.scrollTop = top;
  }
  if (S.page === 'logs') loadLogs();
}

// Refresh after new data without disturbing inputs the person is typing in.
function update() {
  banner();
  if (S.page === 'sites') {
    const rows = $('#rows');
    if (rows) { rows.innerHTML = rowsHtml(); $('#sub').textContent = subText(); $('#bar').innerHTML = barHtml(); $('#svcbtn').innerHTML = svcBtnHtml(); }
    else render();
  } else if (S.page === 'services' || S.page === 'databases' || S.page === 'mail' || S.page === 'search') {
    const sig = JSON.stringify([S.page, S.services, S.sites, S.components, S.checks, S.busy, S.engBusy, S.engUpd, S.dl, S.search, S.dbs, S.dbSel, S.cfg && [S.cfg.http_port, S.cfg.https_port, S.cfg.mysql_port]]);
    if (sig !== S.sig) { render(); S.sig = sig; }
  }
  syncPanel();
}

// ---------- sites ----------

const visibleSites = () => {
  const q = S.q.trim().toLowerCase();
  return S.sites.filter((s) => !q || s.name.includes(q) || s.domain.includes(q));
};

function subText() {
  const n = S.sites.length, r = S.sites.filter((s) => s.running).length;
  if (!n && !S.pending) return 'No sites yet';
  return `${n + (S.pending ? 1 : 0)} site${n + (S.pending ? 1 : 0) === 1 ? '' : 's'} · ${r} running`;
}

function rowHtml(s) {
  const busy = siteBusy(s.name);
  const state = busy ? 'busy' : s.running ? 'run' : 'stop';
  const label = busy || (s.running ? 'Running' : 'Stopped');
  return `<div class="cols row" data-open="${esc(s.name)}">
    <div style="min-width:0"><div class="nm">${esc(s.name)}</div><div class="path">${esc(tilde(s.folder))}</div></div>
    <div style="min-width:0"><button class="url ${s.running ? '' : 'off'}" data-site="${esc(s.name)}" title="Open ${esc(s.url)}">${esc(s.url)}</button></div>
    <div><span class="chip">${esc(s.php)}</span></div>
    <div><span class="chip">${esc(s.mysql || '8.4')}</span></div>
    <div>${s.https ? '<span class="chip ok">Trusted</span>' : '<span class="chip off">Off</span>'}</div>
    <div class="status ${state}">
      ${busy ? '<span class="spin"></span>' : '<span class="dot"></span>'}
      <span>${esc(label)}</span>
    </div>
    <div>${searchChip(s)}</div></div>`;
}

// Each version is its own engine. A site picks the one it needs.
const ENGINES = { elasticsearch: 'Elasticsearch 8', elasticsearch7: 'Elasticsearch 7', opensearch: 'OpenSearch 2.19', opensearch3: 'OpenSearch 3' };
const ENGINE_PORTS = { elasticsearch: 9200, elasticsearch7: 9202, opensearch: 9201, opensearch3: 9203 };
const engineOf = (id) => (ENGINES[id] ? id : 'elasticsearch');
const engineInfo = (id) => ((S.search && S.search.engines) || []).find((e) => e.id === id);

// Engine and version menu for one site.
function engineSeg(name, cur, disabled) {
  const opts = Object.keys(ENGINES).map((id) => {
    const e = engineInfo(id);
    const tag = e && !e.installed ? ' · needs download' : '';
    return `<option value="${id}" ${cur === id ? 'selected' : ''}>${ENGINES[id]}${tag}</option>`;
  }).join('');
  return `<select class="engsel" aria-label="Search engine for ${esc(name)}" data-siteenginesel="${esc(name)}" ${disabled ? 'disabled' : ''}>${opts}</select>`;
}

// The engine choice and address in a site's panel.
function siteEngineInfo(s, busy) {
  const cur = engineOf(s.search_engine);
  if (!S.search && !S.searchAsk) {
    S.searchAsk = true;
    invoke('search_view').then((v) => { S.search = v; update(); }).catch(() => {});
  }
  const e = engineInfo(cur);
  const port = e ? e.port : ENGINE_PORTS[cur];
  const off = e && !e.enabled ? `<p style="color:var(--soft);margin:0 0 6px">${ENGINES[cur]} is switched off. It starts when you pick it.</p>` : '';
  return `<div style="margin:0 0 8px">${engineSeg(s.name, cur, busy)}</div>${off}<p style="color:var(--soft);line-height:1.45;margin:0 0 6px">Host <b class="mono">http://127.0.0.1:${port}</b> · index prefix <b class="mono">${esc(String(s.name).replace(/-/g, '_'))}_</b><br>PHP sees them as <span class="mono">DEVHOST_SEARCH_HOST</span> and <span class="mono">DEVHOST_SEARCH_PREFIX</span>.</p>`;
}

// Search column: off for the site, on and running, or on but the engine is not running yet.
function searchChip(s) {
  if (!s.search) return '<span class="chip off">Off</span>';
  const v = S.services || {};
  const id = engineOf(s.search_engine);
  const name = ENGINES[id];
  return (v.engines && v.engines[id]) ? `<span class="chip ok" title="${name}">On</span>` : `<span class="chip warn" title="Search is on for this site, but ${name} is not running">Engine off</span>`;
}

function pendingRow(p) {
  return `<div class="cols row"><div><div class="nm">${esc(p.name)}</div><div class="path">${esc(tilde(p.folder))}</div></div>
    <div class="url off">${esc(p.url)}</div><div><span class="chip">${esc(p.php)}</span></div><div><span class="chip">${esc(p.mysql)}</span></div><div></div>
    <div class="status busy"><span class="spin"></span><span>Starting…</span></div><div></div></div>`;
}

function rowsHtml() {
  const list = visibleSites();
  if (!list.length && !S.pending) {
    if (S.q) return `<div class="empty"><h2>No match</h2><p>No site matches “${esc(S.q)}”.</p></div>`;
    return `<div class="empty"><div class="big"><svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2.2" stroke-linecap="round"><path d="M5 7h14M5 12h14M5 17h9"/></svg></div>
      <h2>Add your first site</h2><p>Pick a website folder and DevHost gives it an address like <b>https://mysite.local</b>, with PHP, a database and trusted HTTPS.</p>
      <button class="btn" data-add>Add site</button></div>`;
  }
  return list.map(rowHtml).join('') + (S.pending ? pendingRow(S.pending) : '');
}

function barHtml() {
  const v = S.services;
  const dot = (on, name, note) => `<div class="svc"><span class="d ${on ? 'on' : ''}"></span><b>${name}</b><span>${note}</span></div>`;
  const anyBusy = Object.keys(S.busy).length || S.pending;
  return `${dot(v.web, 'Web server', `:${S.cfg ? S.cfg.http_port : 80} :${S.cfg ? S.cfg.https_port : 443}`)}${dot(v.php, 'PHP', 'FastCGI')}${dot(v.dbs ? v.dbs['8.4'] : v.db, 'MySQL 8.4', `:${S.cfg ? S.cfg.mysql_port : 3306}`)}${extraVersions().map((x) => dot(x.running, x.id, `:${x.port}`)).join('')}${dot(v.mail, 'Mailpit', ':8025')}
    <div style="flex:1;color:var(--muted)">${anyBusy && !v.ready ? 'The first start downloads programs and can take a few minutes.' : ''}</div>
`;
}

const servicesOn = () => { const v = S.services; return !!(v.web || v.php || v.db || v.mail); };

// One button starts or stops everything: web server, PHP, database, mail catcher and every site.
function svcBtnHtml() {
  const b = S.busy['*'];
  if (b) return `<button class="btn svc" disabled><span class="spin"></span>${esc(b === 'Starting…' || b === 'Stopping…' ? b.replace('…', ' services…') : b)}</button>`;
  if (S.pending) return `<button class="btn svc" disabled><span class="spin"></span>Working…</button>`;
  return servicesOn()
    ? '<button class="btn svc stop" data-stopsvc><svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor"><rect x="5" y="5" width="14" height="14" rx="2.5"/></svg>Stop services</button>'
    : '<button class="btn svc" data-startsvc><svg width="12" height="12" viewBox="0 0 24 24" fill="#fff"><path d="M7 4.5v15l12-7.5z"/></svg>Start services</button>';
}

function pageSites() {
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Sites</h1><div class="sub" id="sub">${subText()}</div></div>
    <div class="tools"><span id="svcbtn">${svcBtnHtml()}</span><label class="search"><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="11" cy="11" r="6"/><path d="m20 20-4-4"/></svg><input id="q" placeholder="Search sites" value="${esc(S.q)}"></label>
    <button class="btn" data-add><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2.6" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>Add site</button></div></div>
    <div class="cols thead"><div>Site</div><div>Local URL</div><div>PHP</div><div>MySQL</div><div>SSL</div><div>Status</div><div>Search</div></div>
    <div class="scroll" id="rows">${rowsHtml()}</div>
    <div class="bar" id="bar">${barHtml()}</div>`;
}

// ---------- add site ----------

function openAdd() {
  const f = { folder: '', name: '', domain: '', php: '8.3', docroot: '', https: true, database: '', mysql: '8.4', nameTouched: false, domainTouched: false };
  const root = $('#modal-root');
  root.innerHTML = `<div class="scrim" data-close></div>
  <div class="modal" role="dialog" aria-label="Add a site"><h2>Add a site</h2>
    <div class="f"><label>Website folder</label><div class="pick"><input class="field" id="a-folder" placeholder="Choose a folder…" readonly><button class="btn ghost" id="a-browse">Browse…</button></div>
      <div class="hint">The folder that holds your site, for example a WordPress install.</div></div>
    <div class="two"><div class="f"><label>Name</label><input class="field" id="a-name" placeholder="my-site" autocomplete="off" spellcheck="false"></div>
    <div class="f"><label>Local address</label><input class="field" id="a-domain" placeholder="my-site.local" autocomplete="off" spellcheck="false"></div></div>
    <div class="two"><div class="f"><label>PHP version</label><select id="a-php">${S.php.map((v) => `<option ${v === f.php ? 'selected' : ''}>${v}</option>`).join('')}</select></div>
    <div class="f"><label>Public folder <span style="font-weight:400;color:var(--muted)">(optional)</span></label><input class="field" id="a-docroot" placeholder="public" autocomplete="off" spellcheck="false"></div></div>
    ${dbVersions().filter((v) => v.enabled).length > 1 ? `<div class="f"><label>MySQL version</label><select id="a-mysql">${dbVersions().filter((v) => v.enabled).map((v) => `<option value="${v.id}">${v.id}${v.id === '8.4' ? ' (default)' : ''} · port ${v.port}</option>`).join('')}</select></div>` : ''}
    <div class="f"><label>Database <span style="font-weight:400;color:var(--muted)">(optional)</span></label><select id="a-db"><option value="">New database (named after the site)</option><option value="+">New database with my own name…</option>${(S.dbs || []).filter((d) => /^[A-Za-z0-9_]+$/.test(d.name) && (d.mysql || '8.4') === '8.4').map((d) => `<option value="${esc(d.name)}">${esc(d.name)}${d.site ? ' (used by ' + esc(d.site) + ')' : ''}</option>`).join('')}</select>
      <input class="field mono" id="a-dbname" aria-label="Database name" placeholder="my_database" autocapitalize="off" autocomplete="off" spellcheck="false" hidden>
      <div class="hint">Leave the first choice to create one automatically, or name your own, or pick one you already have.</div></div>
    <div class="f"><div class="toggle-row"><button class="switch on" id="a-https" role="switch" aria-checked="true" aria-label="Use HTTPS"></button><span>Use trusted HTTPS</span></div>
      <div class="hint">DevHost makes a certificate your browser trusts. macOS may ask for your password the first time.</div></div>
    <div class="acts"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="a-go">Add and start</button></div></div>`;

  const q = (id) => $(id, root);
  // The list of databases may not be loaded yet (MySQL running is needed); fill the dropdown when it arrives.
  const fillDbs = () => {
    const sel = q('#a-db');
    if (!sel || !S.dbs) return;
    const keep = sel.value;
    sel.innerHTML = '<option value="">New database (named after the site)</option><option value="+">New database with my own name…</option>' + S.dbs.filter((d) => /^[A-Za-z0-9_]+$/.test(d.name) && (d.mysql || '8.4') === f.mysql).map((d) => `<option value="${esc(d.name)}">${esc(d.name)}${d.site ? ' (used by ' + esc(d.site) + ')' : ''}</option>`).join('');
    sel.value = keep;
  };
  if (!S.dbs) invoke('list_databases').then((d) => { S.dbs = d; fillDbs(); }).catch(() => {});
  root.onclick = (e) => { if (e.target.closest('[data-close]')) root.innerHTML = ''; };
  q('#a-browse').onclick = (e) => track(e.currentTarget, (async () => {
    try {
      const p = await invoke('choose_folder');
      if (!p) return;
      f.folder = p;
      q('#a-folder').value = tilde(p);
      if (!f.nameTouched) q('#a-name').value = f.name = slug(p.split('/').pop());
      if (!f.domainTouched) q('#a-domain').value = f.domain = f.name ? `${f.name}.local` : '';
    } catch (e) { toast(String(e), true); }
  })());
  q('#a-name').oninput = (e) => {
    f.nameTouched = true; f.name = e.target.value.trim();
    if (!f.domainTouched) q('#a-domain').value = f.domain = f.name ? `${f.name}.local` : '';
  };
  q('#a-domain').oninput = (e) => { f.domainTouched = true; f.domain = e.target.value.trim(); };
  q('#a-php').onchange = (e) => { f.php = e.target.value; };
  if (q('#a-mysql')) q('#a-mysql').onchange = (e) => {
    f.mysql = e.target.value;
    // Databases belong to one version, so the list changes with it.
    fillDbs();
    if (!q('#a-db').value) { f.database = ''; q('#a-db').value = ''; q('#a-dbname').hidden = true; }
  };
  q('#a-db').onchange = (e) => {
    f.database = e.target.value;
    q('#a-dbname').hidden = f.database !== '+';
    q('#a-dbname').placeholder = `${(f.name || 'my-site').replace(/-/g, '_')}_db`;
    if (f.database === '+') q('#a-dbname').focus();
  };
  q('#a-docroot').oninput = (e) => { f.docroot = e.target.value.trim(); };
  q('#a-https').onclick = (e) => { f.https = !f.https; e.target.classList.toggle('on', f.https); e.target.setAttribute('aria-checked', f.https); };
  q('#a-go').onclick = async () => {
    if (!f.folder) return toast('Choose your website folder first.', true);
    const name = f.name || slug(f.folder.split('/').pop());
    const domain = f.domain || `${name}.local`;
    // A blank name means the default, <site>_db.
    const database = f.database === '+' ? q('#a-dbname').value.trim() : f.database;
    if (f.database === '+' && database && !/^[A-Za-z0-9_]{1,64}$/.test(database)) return toast('A database name can use letters, numbers and underscores only.', true);
    root.innerHTML = '';
    pollProgress();
    S.pending = { name, folder: f.folder, php: f.php, mysql: f.mysql, url: `${f.https ? 'https' : 'http'}://${domain}` };
    S.page = 'sites'; render();
    try {
      await invoke('add_site', { args: { folder: f.folder, name, domain, php: f.php, docroot: f.docroot || '.', https: f.https, database: database || null, mysql: f.mysql === '8.4' ? null : f.mysql } });
      toast(`${name} is running at ${S.pending.url}`);
    } catch (e) { toast(String(e), true); }
    S.pending = null;
    await refresh();
  };
}

// Change the folder and the main address of a site that is already added.
function openEdit(name) {
  const s = siteByName(name);
  if (!s) return;
  let folder = s.folder;
  const root = $('#modal-root');
  root.innerHTML = `<div class="scrim" data-close></div>
  <div class="modal" role="dialog" aria-label="Edit ${esc(name)}"><h2>Edit ${esc(name)}</h2>
    <div class="f"><label>Website folder</label><div class="pick"><input class="field" id="e-folder" value="${esc(tilde(folder))}" readonly><button class="btn ghost" id="e-browse">Browse…</button></div>
      <div class="hint">DevHost only points to the new folder. No files are moved or deleted.</div></div>
    <div class="f"><label>Local address</label><input class="field" id="e-domain" value="${esc(s.domain)}" autocapitalize="off" autocomplete="off" spellcheck="false">
      <div class="hint">WordPress and Magento also save the address in their database. Update it there if you change this.</div></div>
    <div class="acts"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="e-go">Save</button></div></div>`;
  const q = (id) => $(id, root);
  root.onclick = (e) => { if (e.target.closest('[data-close]')) root.innerHTML = ''; };
  q('#e-browse').onclick = (e) => track(e.currentTarget, (async () => {
    try {
      const p = await invoke('choose_folder');
      if (p) { folder = p; q('#e-folder').value = tilde(p); }
    } catch (err) { toast(String(err), true); }
  })());
  q('#e-go').onclick = () => {
    const domain = q('#e-domain').value.trim().toLowerCase().replace(/^https?:\/\//, '').replace(/\/+$/, '');
    if (!domain) return toast('Type a local address such as my-site.local', true);
    const moved = folder !== s.folder, renamed = domain !== s.domain;
    root.innerHTML = '';
    if (!moved && !renamed) return;
    act(name, 'Saving… (your password may be needed)', () => invoke('update_site', { name, folder: moved ? folder : null, domain: renamed ? domain : null }), `${name} was updated`);
  };
}

// ---------- side panel ----------

let panelSig = '';
const siteByName = (n) => S.sites.find((s) => s.name === n);

function syncPanel() {
  const s = S.panel && siteByName(S.panel);
  const sig = s ? [s.domain, s.folder, s.running, s.php, s.https, siteBusy(s.name), !!s.search, s.database, s.search_engine, (s.aliases || []).join(','), s.mysql, dbVersions().map((v) => `${v.id}${v.enabled}${v.running}${v.port}`).join()].join('|') : 'none';
  if (sig === panelSig) return;
  panelSig = sig;
  if (!s) { $('#panel-root').innerHTML = ''; panelShown = ''; return; }
  drawPanel(s);
}

let panelShown = '';
function drawPanel(s) {
  const busy = siteBusy(s.name);
  const root = $('#panel-root');
  // Redrawing the panel that is already open (a toggle finished, a status changed) must not
  // slide in again or jump back to the top: that is what made it blink.
  const again = panelShown === s.name && root.querySelector('.panel');
  const oldScroll = again ? root.querySelector('.panel').scrollTop : 0;
  const focusId = again && document.activeElement && root.contains(document.activeElement) ? document.activeElement.id : '';
  const typed = again && root.querySelector('#p-alias') ? root.querySelector('#p-alias').value : '';
  panelShown = s.name;
  root.innerHTML = `<div class="scrim${again ? ' still' : ''}" data-closepanel></div>
  <aside class="panel${again ? ' still' : ''}" role="dialog" aria-label="${esc(s.name)}"><button class="x" data-closepanel aria-label="Close">×</button>
    <h2>${esc(s.name)}</h2>
    <div class="status ${busy ? 'busy' : s.running ? 'run' : 'stop'}" style="margin-top:6px">${busy ? '<span class="spin"></span>' : ''}<span>${esc(busy || (s.running ? 'Running' : 'Stopped'))}</span></div>
    <div class="kv">
      <div class="k">Address</div><div class="v"><a href="#" data-site="${esc(s.name)}" style="color:var(--accent)">${esc(s.url)}</a> <button class="btn ghost sm kvedit" data-editsite="${esc(s.name)}" aria-label="Edit address" ${busy ? 'disabled' : ''}>Edit</button></div>
      <div class="k">Folder</div><div class="v mono" style="font-size:12px">${esc(tilde(s.folder))} <button class="btn ghost sm kvedit" data-editsite="${esc(s.name)}" aria-label="Edit folder" ${busy ? 'disabled' : ''}>Edit</button></div>
      <div class="k">PHP</div><div class="v"><select id="p-php" ${busy ? 'disabled' : ''}>${S.php.map((v) => `<option ${v === s.php ? 'selected' : ''}>${v}</option>`).join('')}</select></div>
      <div class="k">HTTPS</div><div class="v">${s.https ? 'Trusted certificate' : 'Off'}</div>
      <div class="k">MySQL</div><div class="v">${mysqlPick(s, busy)}</div>
      <div class="k">Database</div><div class="v"><select id="p-db" ${busy ? 'disabled' : ''}>${dbOptions(s)}</select></div>
    </div>
    <div class="sec">Aliases</div>
    <p style="color:var(--soft);line-height:1.45;margin:6px 0 8px">Extra addresses for this site, like the other sites of a multisite network. Type several at once, separated by commas. Each one gets its own entry in /etc/hosts and the HTTPS certificate.</p>
    ${(s.aliases || []).map((a) => `<div class="line" style="padding:6px 0"><div class="grow mono" style="font-size:13px">${esc(a)}</div><button class="btn ghost sm" data-aliasdel="${esc(s.name)}" data-alias="${esc(a)}" ${busy ? 'disabled' : ''}>Remove</button></div>`).join('')}
    <div class="stack" style="margin:8px 0 14px"><input class="field" id="p-alias" placeholder="your-site.local" autocapitalize="off" spellcheck="false" ${busy ? 'disabled' : ''}><button class="btn sm" data-aliasadd="${esc(s.name)}" ${busy ? 'disabled' : ''}>Add</button></div>
    <div class="stack">
      <button class="btn sm" data-site="${esc(s.name)}">Open site</button>
      <button class="btn ghost sm" data-folder="${esc(s.name)}">Open folder</button>
      <button class="btn ghost sm" data-terminal="${esc(s.name)}">Terminal</button>
      <button class="btn ghost sm" data-logs="${esc(s.name)}">Logs</button>
    </div>
    <div class="sec">Search engine</div>
    <div class="toggle-row" style="margin:8px 0"><button class="switch ${s.search ? 'on' : ''}" role="switch" aria-checked="${!!s.search}" aria-label="Use a search engine" data-sitesearch="${esc(s.name)}" ${busy ? 'disabled' : ''}></button><span>Give this site a search engine</span></div>
    ${s.search ? siteEngineInfo(s, busy) : ''}
    <div class="sec">Database</div>
    <div class="stack"><button class="btn ghost sm" data-export="${esc(s.name)}">Export .sql</button><button class="btn ghost sm" data-import="${esc(s.name)}">Import .sql</button></div>
    <div class="sec" style="margin-top:22px">Remove</div>
    <p style="color:var(--soft);line-height:1.45;margin:6px 0 10px">Stops the site and takes it off the list. Your files and database stay where they are.</p>
    <button class="btn danger" data-remove="${esc(s.name)}">Remove from DevHost</button>
  </aside>`;
  const sel = $('#p-php', root);
  if (sel) sel.onchange = (e) => changePhp(s.name, e.target.value);
  const msel = $('#p-mysql-ver', root);
  if (msel) msel.onchange = (e) => changeMysql(s, e.target);
  const dsel = $('#p-db', root);
  if (dsel) dsel.onchange = (e) => changeDb(s.name, e.target.value);
  if (again) {
    root.querySelector('.panel').scrollTop = oldScroll;
    const al = $('#p-alias', root);
    if (al && typed) al.value = typed;
    if (focusId && $('#' + focusId, root)) $('#' + focusId, root).focus();
  }
  if (!S.dbs && !S.dbErr) loadDbs();
}

// Shown on Apple Silicon Macs until MySQL 5.7 has been set up.
const ROSETTA_COMMAND = 'softwareupdate --install-rosetta --agree-to-license';
function rosettaNotice() {
  const v = dbVersion('5.7');
  if (v.rosetta !== true && v.rosetta !== false) return '';
  if (v.rosetta) return `<div class="card note"><h3>Rosetta is installed</h3><p>This Mac is ready for MySQL 5.7. ${v.enabled ? 'Move a site to 5.7, or press Start services, to finish setting it up.' : 'Switch MySQL 5.7 on to set it up.'}</p></div>`;
  return `<div class="card note" role="alert"><h3>MySQL 5.7 needs Rosetta on this Mac</h3>
    <p>This Mac has an Apple chip and MySQL 5.7 is an Intel program. Rosetta is Apple's free tool that runs it. MySQL 8.0 and 8.4 do not need it.</p>
    <ol><li>Open <b>Terminal</b> (press Command and Space, type Terminal, press Return).</li>
      <li>Copy this command, paste it into Terminal and press Return:
        <div class="cmd"><code>${ROSETTA_COMMAND}</code><button class="btn ghost sm" data-copyrosetta>Copy</button></div></li>
      <li>If it asks for your Mac password, type it and press Return. Nothing shows while you type.</li>
      <li>Wait until it says Rosetta was installed, then press <b>Check again</b>.</li></ol>
    <button class="btn" data-rosettacheck>Check again</button></div>`;
}

function mysqlPick(s, busy) {
  const current = s.mysql || '8.4';
  const list = dbVersions().filter((v) => v.enabled || v.id === current);
  const v = dbVersion(current);
  const note = list.length < 2 ? 'Switch on 8.0 or 5.7 on the MySQL page' : `Port ${v.port} · ${v.running ? 'running' : 'stopped'}${current === '8.4' ? '' : `. A config that uses 127.0.0.1 needs :${v.port}`}`;
  return `<select id="p-mysql-ver" ${busy ? 'disabled' : ''}>${list.map((x) => `<option ${x.id === current ? 'selected' : ''}>${x.id}</option>`).join('')}</select>
    <div style="color:var(--muted);font-size:12px;margin-top:4px">${esc(note)}</div>`;
}

function changeMysql(s, select) {
  const to = select.value, from = s.mysql || '8.4';
  select.value = from; // stays as it is until confirmed
  confirmBox(`Move ${s.name} to MySQL ${to}?`,
    `DevHost copies the database ${s.database} from MySQL ${from} to ${to} and keeps the old copy. If ${to} already has its own copy, that one is used, without the changes made since. If your config uses 127.0.0.1, set the port to ${dbVersion(to).port}.`,
    'Move', async () => {
      await act(s.name, `Moving to MySQL ${to}…`, () => invoke('set_site_mysql', { name: s.name, version: to }), (note) => note);
      loadDbs();
    }, '');
}

const runImport = (key) => act('*', `Choose the .sql file to import into ${dbLabel(key)}…`, () => invoke('import_database', { name: key }), (ok) => (ok ? `Imported into ${dbLabel(key)}` : 'Import cancelled')).then(loadDbs);

// Import a .sql file into a database, on the version picked here.
function openImport(key) {
  const on = dbVersions().filter((v) => v.enabled);
  if (on.length < 2) return runImport(key);
  const name = key.includes(':') ? key.split(':')[1] : key;
  const from = key.includes(':') ? key.split(':')[0] : '8.4';
  const site = (S.dbs || []).find((d) => d.name === name && d.site);
  const note = (v) => {
    const there = (S.dbs || []).find((d) => d.name === name && (d.mysql || '8.4') === v);
    const lines = [there && there.tables ? `Tables in the file replace those with the same name in ${name} on MySQL ${v}.` : `${name} is created on MySQL ${v}.`];
    if (site && site.mysql !== v) lines.push(`${site.site} uses MySQL ${site.mysql}. Move it to ${v} to use this copy.`);
    else if (v !== '8.4' && !dbVersion(v).sites.length) lines.push(`No site uses MySQL ${v} yet, so after a restart this database is listed only once a site does.`);
    return lines.join(' ');
  };
  const root = $('#modal-root');
  root.innerHTML = `<div class="scrim" data-close></div>
  <div class="modal" role="dialog" aria-label="Import a .sql file"><h2>Import into ${esc(name)}</h2>
    <div class="f"><label for="i-ver">MySQL version</label><select id="i-ver">${on.map((v) => `<option value="${v.id}" ${v.id === from ? 'selected' : ''}>${v.id} · port ${v.port}</option>`).join('')}</select>
      <div class="hint" id="i-note">${esc(note(from))}</div></div>
    <div class="acts"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="i-go">Choose file…</button></div></div>`;
  root.onclick = (e) => { if (e.target.closest('[data-close]')) root.innerHTML = ''; };
  $('#i-ver', root).onchange = (e) => { $('#i-note', root).textContent = note(e.target.value); };
  $('#i-go', root).onclick = () => {
    const v = $('#i-ver', root).value;
    root.innerHTML = '';
    runImport(v === '8.4' ? name : `${v}:${name}`);
  };
}

// The site's own database first, then every other database on its server.
function dbOptions(s) {
  const here = (S.dbs || []).filter((d) => (d.mysql || '8.4') === (s.mysql || '8.4'));
  const names = here.map((d) => d.name).filter((n) => /^[A-Za-z0-9_]+$/.test(n));
  if (!names.includes(s.database)) names.unshift(s.database);
  return names.map((n) => `<option value="${esc(n)}" ${n === s.database ? 'selected' : ''}>${esc(n)}${here.some((d) => d.name === n) ? '' : ' (new)'}</option>`).join('');
}

function changeDb(name, database) {
  act(name, 'Changing database…', () => invoke('set_site_database', { name, database }), `${name} now uses ${database}`).then(loadDbs);
}

function changePhp(name, version) {
  act(name, `Switching to PHP ${version}…`, () => invoke('set_php', { name, version }), `${name} now runs PHP ${version}`);
}

function closePanel() { S.panel = null; panelSig = ''; panelShown = ''; $('#panel-root').innerHTML = ''; }

// ---------- other pages ----------

function pageServices() {
  const v = S.services;
  const svc = (on, name, note) => `<div class="line"><span class="tick ${on ? 'ok' : 'bad'}">${on ? '✓' : '–'}</span><div class="grow"><div class="t">${name}</div><div class="s">${note}</div></div><span class="chip ${on ? 'ok' : 'off'}">${on ? 'Running' : 'Stopped'}</span></div>`;
  const programs = S.components.length
    ? S.components.map((c) => `<div class="line"><span class="tick ${c.installed ? 'ok' : 'bad'}">${c.installed ? '✓' : '–'}</span><div class="grow"><div class="t">${esc(c.label)}</div><div class="s">${c.installed ? esc(cleanVer(c.version) || 'Installed') : `Not downloaded yet · ${esc(c.size)}`}</div></div>${c.installed ? '' : `<button class="btn sm" data-install="${esc(c.id)}">Download</button>`}</div>`).join('')
    : '<div class="card"><p>Loading…</p></div>';
  const checks = S.checks
    ? S.checks.map((c) => {
        let btn = '';
        if (!c.ok && /downloaded/i.test(c.label)) btn = '<button class="btn sm" data-fix="setup">Download</button>';
        else if (!c.ok && /hosts/i.test(c.label)) btn = '<button class="btn sm" data-fix="hosts">Fix</button>';
        return `<div class="line"><span class="tick ${c.ok ? 'ok' : 'bad'}">${c.ok ? '✓' : '!'}</span><div class="grow"><div class="t">${esc(c.label)}</div>${c.ok ? '' : `<div class="s">${esc(c.hint)}</div>`}</div>${btn}</div>`;
      }).join('')
    : '<div class="card"><p>Checking…</p></div>';
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Services</h1><div class="sub">Shared services that every site uses</div></div>
    <div class="tools"><button class="btn ghost" data-fix="recheck">Check again</button>${v.ready ? '' : '<button class="btn" data-fix="setup">Download programs</button>'}</div></div>
    <div class="scroll"><div class="body">
      ${svc(v.web, 'Web server (Apache)', 'Apache serves each address on ports 80 and 443 with trusted HTTPS, and reads .htaccess')}
      ${svc(v.php, 'PHP', 'One PHP process per version in use, started only when a site needs it')}
      ${svc(v.dbs ? v.dbs['8.4'] : v.db, 'MySQL 8.4', 'The default database server, one database per site')}
      ${extraVersions().map((x) => svc(x.running, `MySQL ${x.id}`, `Port ${x.port}, used by ${esc(x.sites.join(', '))}`)).join('')}
      ${svc(v.mail, 'Mailpit', v.mail_enabled === false ? 'Switched off. Outgoing mail is discarded (turn it on from the Mail catcher page)' : 'Catches every email your sites send, so nothing leaves your Mac')}
      <div class="sec">Programs</div>${programs}
      <div class="sec">Setup checks</div>${checks}
    </div></div>`;
}

async function loadDbs() {
  try { S.dbs = await invoke('list_databases'); S.dbErr = ''; } catch (e) { S.dbs = null; S.dbErr = String(e); }
  S.dbSel = S.dbSel.filter((n) => dbOnKey(n));
  if (S.page === 'databases') render();
  syncPanel();
}

const dbShown = () => {
  const q = S.dbQ.trim().toLowerCase();
  return (S.dbs || []).filter((d) => !q || d.name.toLowerCase().includes(q) || (d.site || '').toLowerCase().includes(q));
};

function dbRowsHtml() {
  const list = dbShown();
  if (!list.length) return '<div class="card"><p>No databases match.</p></div>';
  const several = new Set((S.dbs || []).map((d) => d.mysql || '8.4')).size > 1 || dbVersions().filter((v) => v.enabled).length > 1;
  return list.map((d) => `<div class="line"><input type="checkbox" data-dbsel="${esc(dbKey(d))}" aria-label="Select ${esc(dbLabel(dbKey(d)))}" ${S.dbSel.includes(dbKey(d)) ? 'checked' : ''}>
    <div class="grow"><div class="t mono" style="font-size:13px">${esc(d.name)}${several ? ` <span class="chip">MySQL ${esc(d.mysql || '8.4')}</span>` : ''}</div><div class="s">${d.tables} table${d.tables === 1 ? '' : 's'} · ${d.mb} MB${d.site ? ` · used by <b>${esc(d.site)}</b>` : ''}</div></div>
    <button class="btn ghost sm" data-dbexport="${esc(dbKey(d))}">Export .sql</button><button class="btn ghost sm" data-dbimport="${esc(dbKey(d))}">Import .sql</button><button class="btn ghost sm" data-dbdrop="${esc(dbKey(d))}" aria-label="Delete ${esc(dbLabel(dbKey(d)))}">Delete</button></div>`).join('');
}

// "Change version" for the ticked databases; offered once a second version is switched on.
function dbVersionPick(n) {
  const on = dbVersions().filter((v) => v.enabled);
  if (on.length < 2) return '';
  return `<select class="dbver" id="dbver" aria-label="Change the MySQL version of the ticked databases" ${n && !S.busy['*'] ? '' : 'disabled'} title="${n ? '' : 'Tick one or more databases first'}">
    <option value="">${n ? `Change version of ${n} selected…` : 'Change MySQL version…'}</option>${on.map((v) => `<option value="${v.id}">MySQL ${v.id}</option>`).join('')}</select>`;
}

function changeDbVersions(to) {
  const picked = S.dbSel.map((key) => (S.dbs || []).find((d) => dbKey(d) === key)).filter(Boolean);
  const move = picked.filter((d) => (d.mysql || '8.4') !== to);
  if (!move.length) return toast(`Already on MySQL ${to}`);
  // A database the target already has, with tables in it, is never copied over.
  const exists = (d) => (S.dbs || []).some((x) => x.name === d.name && (x.mysql || '8.4') === to && x.tables);
  const fresh = move.filter((d) => !exists(d)), skip = move.filter((d) => exists(d) && !d.site), reuse = move.filter((d) => exists(d) && d.site);
  const names_ = (list) => list.map((d) => d.name).join(', ');
  if (skip.length === move.length) return toast(`MySQL ${to} already has ${names_(skip)}, so there is nothing to copy. To copy again, delete the ${to} row first`, true);
  const sites = move.filter((d) => d.site).map((d) => d.site);
  const lines = [];
  if (fresh.length) lines.push(`DevHost copies ${fresh.length === 1 ? fresh[0].name : `${fresh.length} databases`} to MySQL ${to} and keeps the old cop${fresh.length === 1 ? 'y' : 'ies'}.`);
  if (skip.length) lines.push(`${to} already has ${names_(skip)}, so ${skip.length === 1 ? 'it' : 'they'} will not be copied.`);
  if (reuse.length) lines.push(`${to} already has ${names_(reuse)}: the site uses that copy, without changes made since.`);
  if (sites.length) lines.push(`Also moves to ${to}: ${sites.join(', ')}. If a config uses 127.0.0.1, set the port to ${dbVersion(to).port}.`);
  if (to !== '8.4' && !dbVersion(to).sites.length && !sites.length) lines.push(`No site uses MySQL ${to} yet, so after a restart these are listed only once a site does.`);
  confirmBox(`Change to MySQL ${to}?`, lines.join(' '), 'Change version', async () => {
    const names = move.map(dbKey);
    await act('*', `Copying to MySQL ${to}…`, () => invoke('copy_databases', { names, version: to }), (note) => { S.dbSel = []; return note; });
    loadDbs();
  }, '');
}

document.addEventListener('change', (e) => {
  if (e.target.id !== 'dbver') return;
  const to = e.target.value;
  e.target.value = '';
  if (to) changeDbVersions(to);
});

// The running job on the Databases page, with a bar. Without a figure the bar just moves.
function dbProgress() {
  const busy = S.busy['*'];
  if (!busy) return '';
  const pct = S.dl ? S.dlPct : null;
  return `<div class="card dbjob" role="status"><div class="t" style="font-weight:600">${esc(S.dl || busy)}</div><div class="pbar${pct == null ? ' ind' : ''}" aria-hidden="true"><span style="${pct == null ? '' : `width:${pct}%`}"></span></div></div>`;
}

function pageDatabases() {
  const conn = `<div class="card"><h3>Connect from your Mac</h3><p class="mono" style="margin-top:6px;user-select:text">Host 127.0.0.1 · Port ${S.cfg ? S.cfg.mysql_port : 3306} · User root · Password root</p>
      ${dbVersions().filter((v) => v.enabled && v.id !== '8.4').map((v) => `<p class="mono" style="user-select:text">MySQL ${v.id}: port ${v.port}</p>`).join('')}
      <p style="margin-top:8px">In wp-config.php use host <b class="mono">localhost</b>, user <b class="mono">root</b>, password <b class="mono">root</b>. Works with TablePlus, Sequel Ace and similar tools.</p></div>`;
  if (!S.dbs) {
    // MySQL is not running (or not loaded yet): show each site's own database like before.
    const rows = S.sites.map((s) => `<div class="line"><div class="grow"><div class="t">${esc(s.name)}</div><div class="s mono">${esc(s.database)}</div></div>
      <button class="btn ghost sm" data-export="${esc(s.name)}">Export .sql</button><button class="btn ghost sm" data-import="${esc(s.name)}">Import .sql</button></div>`).join('');
    return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Databases</h1><div class="sub">Every database on the shared MySQL server</div></div><div class="tools"><button class="btn ghost" data-dbreload>Refresh</button></div></div>
      <div class="scroll"><div class="body">${conn}
      <div class="card"><p>${esc(S.dbErr || 'Loading…')}</p></div>${rows}</div></div>`;
  }
  const n = S.dbSel.length;
  const allOn = dbShown().length > 0 && dbShown().every((d) => S.dbSel.includes(dbKey(d)));
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Databases</h1><div class="sub">${S.dbs.length} on the running MySQL server${new Set(S.dbs.map((d) => d.mysql)).size > 1 ? 's' : ''}</div></div>
    <div class="tools"><button class="btn ghost" data-dbreload>Refresh</button><button class="btn" data-dbexportsel ${n ? '' : 'disabled'}>Export selected${n ? ` (${n})` : ''}</button></div></div>
    <div class="scroll"><div class="body">${conn}
      ${dbProgress()}
      <div style="display:flex;gap:16px;align-items:center;margin:4px 0 8px"><label style="display:flex;gap:8px;align-items:center;font-weight:600"><input type="checkbox" data-dbselall ${allOn ? 'checked' : ''}> Select all</label><input class="field" id="dbq" style="flex:1;max-width:360px" placeholder="Find a database or site…" value="${esc(S.dbQ)}" autocomplete="off" spellcheck="false">${dbVersionPick(n)}</div>
      <div id="dbrows">${dbRowsHtml()}</div>
    </div></div>`;
}

function pageMail() {
  const on = S.services.mail_enabled !== false;
  const state = !on ? 'is switched off' : S.services.mail ? 'is running' : 'is stopped';
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Mail catcher</h1><div class="sub">Mailpit shows every email your sites try to send</div></div>
    <div class="tools"><button class="btn ${on ? 'ghost' : ''}" data-mailtoggle="${on ? 'off' : 'on'}">${on ? 'Turn off' : 'Turn on'}</button></div></div>
    <div class="scroll"><div class="body"><div class="line"><span class="tick ${on && S.services.mail ? 'ok' : 'bad'}">${on && S.services.mail ? '✓' : '–'}</span>
      <div class="grow"><div class="t">Mailpit ${state}</div><div class="s mono">http://127.0.0.1:8025</div></div>
      <button class="btn" data-mail ${on && S.services.mail ? '' : 'disabled'}>Open inbox</button></div>
      ${on ? '' : '<div class="card"><h3>Mail is off</h3><p>Emails from your sites are quietly discarded. WordPress still thinks they were sent, so nothing shows an error. Turn it back on to see them in the inbox.</p></div>'}
      <div class="card"><h3>Using it in WordPress</h3><p>DevHost sets up outgoing mail for each site. If a plugin asks for SMTP settings, use host <b class="mono">127.0.0.1</b> and port <b class="mono">1025</b>, with no login.</p></div></div></div>`;
}

// ---------- apache: modules and log file ----------

async function loadSearch() {
  try { S.search = await invoke('search_view'); } catch (e) { toast(String(e), true); }
  if (S.page === 'search') render();
}

// The result of "Check for updates" for one engine.
function updateLine(e) {
  const u = (S.engUpd || []).find((x) => x.id === e.id);
  if (!u) return '';
  if (u.latest == null) return '<p class="s" style="margin:8px 0 0;color:var(--soft)">Could not check. Are you online?</p>';
  if (!u.available) return `<p class="s" style="margin:8px 0 0;color:var(--soft)">✓ Up to date (${esc(cleanVer(u.installed))})</p>`;
  return `<div class="line" style="margin-top:8px;padding:8px 10px"><div class="grow"><div class="t">Update available</div><div class="s mono">${esc(cleanVer(u.installed))} → ${esc(u.latest)}</div></div><button class="btn sm" data-searchupdate="${e.id}">Update</button></div>`;
}

function engineCard(e) {
  const ok = e.enabled && e.running;
  const eb = (S.engBusy || {})[e.id];
  const state = eb ? (eb === 'on' ? 'is starting…' : 'is stopping…') : !e.enabled ? 'is switched off' : e.running ? 'is running' : 'is stopped';
  const size = e.id.startsWith('elastic') ? '600 MB' : '300 MB';
  const note = {
    elasticsearch: 'The newest Elasticsearch.',
    elasticsearch7: 'For older Magento and plugins that need Elasticsearch 7.',
    opensearch: 'The version Magento 2.4.8 is tested with.',
    opensearch3: 'The newest OpenSearch. Magento 2.4.8 is tested with 2.19.',
  }[e.id] + (e.installed ? '' : ` The first time you use it, DevHost downloads it (about ${size}, one time).`);
  return `<div class="card engine">
    <div class="line" style="padding:0;background:none;border:0">${eb ? '<span class="spin" style="margin:0 4px"></span>' : `<span class="tick ${ok ? 'ok' : 'bad'}">${ok ? '✓' : '–'}</span>`}
      <div class="grow"><div class="t">${e.name} ${state}</div><div class="s mono">${esc(e.url)}${e.installed ? (e.version ? ' · ' + esc(cleanVer(e.version)) : '') : ' · not downloaded yet'}</div></div>
      <button class="switch ${(eb ? eb === 'on' : e.enabled) ? 'on' : ''}" ${eb ? 'disabled' : ''} role="switch" aria-checked="${eb ? eb === 'on' : e.enabled}" aria-label="Turn ${e.name} ${e.enabled ? 'off' : 'on'}" data-searchtoggle="${e.id}:${e.enabled ? 'off' : 'on'}"></button></div>
    <div class="portrow" style="grid-template-columns:76px 110px 1fr"><label for="s-port-${e.id}">Port</label><input class="field mono" id="s-port-${e.id}" inputmode="numeric" value="${e.port}"><span class="s">Default ${ENGINE_PORTS[e.id]}</span></div>
    <div class="portrow" style="grid-template-columns:76px 110px 1fr"><label for="s-heap-${e.id}">Memory</label><input class="field mono" id="s-heap-${e.id}" inputmode="numeric" value="${e.heap_mb}"><span class="s">MB. 512 is enough</span></div>
    ${note ? `<p class="s" style="margin:8px 0 0;color:var(--soft)">${note}</p>` : ''}
    ${updateLine(e)}
    <div class="stack" style="margin-top:10px"><button class="btn sm" data-searchsave="${e.id}">Save settings</button></div>
  </div>`;
}

function pageSearch() {
  const v = S.search;
  const sub = 'Elasticsearch and OpenSearch, in the version each site needs';
  if (!v || !v.engines) return headHtml('Search Engine', sub) + '<div class="scroll"><div class="body"><div class="card"><p>Loading…</p></div></div></div>';
  const anyOn = v.engines.some((e) => e.enabled);
  const sites = v.sites.length
    ? v.sites.map((s) => `<div class="line"><div class="grow"><div class="t">${esc(s.name)}</div><div class="s mono">${esc(s.domain)} · prefix ${esc(s.prefix)}</div></div>${engineSeg(s.name, engineOf(s.engine), !s.on)}<button class="switch ${s.on ? 'on' : ''}" role="switch" aria-checked="${s.on}" aria-label="Search for ${esc(s.name)}" data-sitesearch="${esc(s.name)}"></button></div>`).join('')
    : '<div class="card"><p>No sites yet. Add a site first.</p></div>';
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Search Engine</h1><div class="sub">${sub}</div></div></div>
    <div class="scroll"><div class="body">
      ${S.dl || S.busy.search ? `<div class="card" role="status"><div class="t" style="font-weight:600">${esc(S.dl || S.busy.search)}</div><div class="pbar${S.dlPct == null ? ' ind' : ''}" aria-hidden="true"><span style="${S.dlPct == null ? '' : `width:${S.dlPct}%`}"></span></div></div>` : ''}
      <div style="display:flex;align-items:center;justify-content:space-between;gap:10px"><div class="sec" style="margin:0">Engines</div><button class="btn ghost sm" data-searchcheck>Check for updates</button></div>
      ${anyOn ? '' : '<div class="card"><h3>Search is off</h3><p>Pick a version for a site below, or turn one on here. A version is downloaded the first time (Elasticsearch about 600 MB, OpenSearch about 300 MB). Versions run side by side on their own ports.</p></div>'}
      <div class="engines">${v.engines.map(engineCard).join('')}</div>
      <div class="sec">Sites</div>${sites}
      <p class="s" style="color:var(--soft);margin:6px 0 0">Pick the engine and version each site uses. If you pick one that is switched off, DevHost turns it on for you.</p>
      <div class="card"><h3>Using it</h3><p>Security is off, so no password. Each version has its own address (shown on its card). Sites you switch on above also get <span class="mono">DEVHOST_SEARCH_HOST</span> and <span class="mono">DEVHOST_SEARCH_PREFIX</span> in PHP, pointing at the engine you picked for the site.</p>
      <p><b>ElasticPress:</b> in wp-config.php add <span class="mono">define('EP_HOST', getenv('DEVHOST_SEARCH_HOST'));</span> and <span class="mono">define('EP_INDEX_PREFIX', getenv('DEVHOST_SEARCH_PREFIX'));</span><br><b>Magento:</b> in Stores › Configuration › Catalog › Catalog › Catalog Search, pick Elasticsearch 7, Elasticsearch 8 or OpenSearch to match the site's engine, host <span class="mono">127.0.0.1</span>, the port shown for that engine, no authentication, and use the site's prefix as the index prefix.</p></div>
    </div></div>`;
}

async function loadApache() {
  try {
    const [mods, log] = await Promise.all([invoke('apache_modules'), invoke('apache_log')]);
    S.apache = { mods, log, err: null, q: S.apache ? S.apache.q : '' };
  } catch (e) {
    S.apache = { mods: [], log: '', err: String(e), q: '' };
  }
  if (S.page === 'apache') render();
}

function apacheRows() {
  const q = (S.apache.q || '').trim().toLowerCase();
  const rows = S.apache.mods.filter((m) => !q || m.name.includes(q) || m.description.toLowerCase().includes(q));
  if (!rows.length) return '<div class="card"><p>No module matches.</p></div>';
  return rows.map((m) => `<label class="line modrow">
      <input type="checkbox" data-mod="${esc(m.short)}" ${m.enabled ? 'checked' : ''} ${m.locked ? 'disabled' : ''}>
      <div class="grow"><div class="t mono">${esc(m.name)}</div><div class="s">${esc(m.description || '')}${m.locked ? ' (needed by DevHost)' : ''}</div></div></label>`).join('');
}

function pageApache() {
  const A = S.apache;
  if (!A) return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Apache</h1><div class="sub">Modules and log file</div></div></div><div class="scroll"><div class="body"><div class="card"><p>Loading…</p></div></div></div>`;
  if (A.err) return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Apache</h1><div class="sub">Modules and log file</div></div></div><div class="scroll"><div class="body"><div class="card"><h3>Apache is not available</h3><p>${esc(A.err)}</p></div></div></div>`;
  const on = A.mods.filter((m) => m.enabled).length;
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Apache</h1><div class="sub">${on} of ${A.mods.length} modules on. Changes apply straight away, without dropping sites.</div></div></div>
    <div class="scroll"><div class="body">
      <div class="card"><h3>Apache error log file</h3>
        <div class="f"><div class="pick"><input class="field mono" id="apachelog" value="${esc(A.log)}" spellcheck="false">
        <button class="btn ghost" data-chooselog>Choose…</button></div></div>
        <div style="display:flex;gap:8px;margin-top:10px"><button class="btn" data-savelog>Save</button><button class="btn ghost" data-resetlog>Use default</button><button class="btn ghost" data-showlog>Show in Finder</button></div></div>
      <div class="sec">Modules</div>
      <div class="search" style="width:100%"><input id="modq" placeholder="Search modules" value="${esc(A.q || '')}"></div>
      <div id="modrows" style="display:flex;flex-direction:column;gap:8px">${apacheRows()}</div>
    </div></div>`;
}

// ---------- ports and MySQL ----------

async function loadCfg() {
  try {
    const [cfg, tools] = await Promise.all([invoke('settings'), invoke('db_tools')]);
    S.cfg = cfg; S.tools = tools;
  } catch (e) { S.cfgErr = String(e); }
  if (S.page === 'mysql' || S.page === 'ports') render();
}

const headHtml = (title, sub) => `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>${title}</h1><div class="sub">${sub}</div></div></div>`;

function pagePorts() {
  const c = S.cfg;
  if (!c) return headHtml('Ports', 'Which ports each service listens on') + '<div class="scroll"><div class="body"><div class="card"><p>Loading…</p></div></div></div>';
  const row = (id, label, value, note) => `<div class="portrow"><label for="${id}">${label}</label><input class="field mono" id="${id}" inputmode="numeric" value="${value}"><span class="s">${note}</span></div>`;
  return headHtml('Ports', 'Which ports each service listens on') + `<div class="scroll"><div class="body">
    <div class="card"><h3>Ports</h3>
      ${row('p-http', 'Apache', c.http_port, 'http. Valid values are 2 to 65535')}
      ${row('p-https', 'Apache (SSL)', c.https_port, 'https. Valid values are 2 to 65535')}
      ${row('p-mysql', 'MySQL', c.mysql_port, 'Valid values are 1024 to 65535')}
      <p style="margin-top:10px">If you use a port other than 80 and 443, site addresses need it, like <span class="mono">https://site.local:8443</span>. Applying new ports restarts running services.</p>
      <div style="display:flex;gap:8px;margin-top:12px;flex-wrap:wrap">
        <button class="btn" data-applyports>Apply</button>
        <button class="btn ghost" data-stdports>Set ports to 80, 443 &amp; 3306</button>
        <button class="btn ghost" data-detectports>Auto-detect free ports</button></div></div>
    <div class="card"><h3>Run servers as</h3><p>DevHost runs every service as your own macOS user, so there is no password prompt and your site files keep their normal owner. This cannot be changed.</p></div>
  </div></div>`;
}

function pageMysql() {
  const c = S.cfg;
  if (!c) return headHtml('MySQL', 'Database server options') + '<div class="scroll"><div class="body"><div class="card"><p>Loading…</p></div></div></div>';
  const tools = (S.tools || []).filter((x) => x.installed);
  const versionRow = (v) => {
    const busy = S.busy[`mysql:${v.id}`];
    const locked = v.id === '8.4' || (v.enabled && v.sites.length > 0) || !!busy;
    const used = v.sites.length ? `${v.sites.length} site${v.sites.length === 1 ? '' : 's'}: ${v.sites.join(', ')}` : 'No sites';
    const extra = v.id === '8.4' ? 'Default, always on' : !v.installed ? 'Downloads when switched on' : used;
    return `<div class="line"><button class="switch ${v.enabled ? 'on' : ''}" role="switch" aria-checked="${v.enabled}" aria-label="MySQL ${v.id}" data-mysqlver="${v.id}" ${locked ? 'disabled' : ''}></button>
      <div class="grow"><div class="t">MySQL ${v.id}</div><div class="s">Port ${v.port} · ${esc(v.id === '8.4' && v.sites.length ? `${extra} · ${used}` : extra)}${v.id === '5.7' ? '. Intel build: Apple Silicon Macs need Rosetta' : ''}</div></div>
      ${busy ? `<span class="spin"></span><span>${esc(busy)}</span>` : `<span class="chip ${v.running ? 'ok' : 'off'}">${v.running ? 'Running' : v.enabled ? 'Stopped' : 'Off'}</span>`}</div>`;
  };
  return headHtml('MySQL', 'Each version runs on its own port, with its own databases.') + `<div class="scroll"><div class="body">
    <div class="sec">Versions</div>
    ${dbVersions().map(versionRow).join('')}
    ${rosettaNotice()}
    <div class="sec">Settings for all versions</div>
    <label class="line"><input type="checkbox" data-mysqlenable ${c.mysql_enabled ? 'checked' : ''}><div class="grow"><div class="t">Include MySQL server when starting services</div><div class="s">Turn off for sites that need no database. A running MySQL is stopped.</div></div></label>
    <div class="card"><h3>Password of the database user "root"</h3>
      <p>${c.password_is_default ? 'It is still the default, <span class="mono">root</span>.' : 'It has been changed.'} MySQL must be running to change it. Each site's wp-config.php keeps its own copy, so update DB_PASSWORD there afterwards.</p>
      <div class="f"><div class="pick"><input class="field mono" id="newpw" type="password" placeholder="New password" autocomplete="new-password"><button class="btn" data-changepw>Change password</button></div></div></div>
    <label class="line"><input type="checkbox" data-mysqlnet ${c.mysql_network ? 'checked' : ''}><div class="grow"><div class="t">Allow network access to MySQL</div><div class="s">${c.mysql_network ? 'From other computers on your network.' : 'Only from this Mac.'} Change the password first: with the default one anyone on your network could log in.</div></div></label>
    <div class="card"><h3>Administer MySQL with</h3>
      ${tools.length ? `<div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px">${tools.map((x) => `<button class="btn ghost" data-dbtool="${esc(x.name)}">Open ${esc(x.name)}</button>`).join('')}</div>` : '<p>No database app found (Sequel Ace, TablePlus, MySQL Workbench).</p>'}
      <p style="margin-top:10px">Connect with host <span class="mono">127.0.0.1</span>, port <span class="mono">${dbVersions().filter((v) => v.enabled).map((v) => v.port).join('</span> or <span class="mono">')}</span>, user <span class="mono">root</span>.</p></div>
    <div class="card"><h3>MySQL 8.4 error log file</h3>
      <div class="f"><div class="pick"><input class="field mono" id="mysqllog" value="${esc(c.mysql_log)}" spellcheck="false"><button class="btn ghost" data-choosemysqllog>Choose…</button></div></div>
      <div style="display:flex;gap:8px;margin-top:10px"><button class="btn" data-savemysqllog>Save</button><button class="btn ghost" data-resetmysqllog>Use default</button><button class="btn ghost" data-showmysqllog>Show in Finder</button></div></div>
  </div></div>`;
}

function pageLogs() {
  if (!S.logsSite && S.sites.length) S.logsSite = S.sites[0].name;
  const opts = S.sites.map((s) => `<option ${s.name === S.logsSite ? 'selected' : ''}>${esc(s.name)}</option>`).join('');
  return `<div class="head" data-tauri-drag-region><div data-tauri-drag-region><h1>Logs</h1><div class="sub">Recent web server and PHP output</div></div>
    <div class="tools">${S.sites.length ? `<select id="l-site">${opts}</select><button class="btn ghost" id="l-refresh">Refresh</button>` : ''}</div></div>
    <div class="scroll"><div class="body">${S.sites.length ? '<pre class="log" id="log">Loading…</pre>' : '<div class="card"><p>Add a site to see its logs here.</p></div>'}</div></div>`;
}

async function loadLogs() {
  const pre = $('#log'); if (!pre || !S.logsSite) return;
  const sel = $('#l-site'); if (sel) { sel.onchange = (e) => { S.logsSite = e.target.value; loadLogs(); }; $('#l-refresh').onclick = (e) => track(e.currentTarget, loadLogs()); }
  pre.textContent = 'Loading…';
  try { pre.textContent = (await invoke('site_logs', { name: S.logsSite })).trim() || 'No output yet.'; pre.scrollTop = pre.scrollHeight; }
  catch (e) { pre.textContent = String(e); }
}

// ---------- events ----------

function onDocClick(e) {
  const t = e.target;
  const get = (attr) => { const el = t.closest(`[${attr}]`); return el ? el.getAttribute(attr) : null; };

  const nav = get('data-nav');
  if (nav) { S.page = nav; closePanel(); render(); if (nav === 'services') { loadChecks(); loadComponents(); } if (nav === 'apache') loadApache(); if (nav === 'search') loadSearch(); if (nav === 'databases') loadDbs(); if (nav === 'mysql' || nav === 'ports') loadCfg(); if (nav === 'settings') loadSettings(); return; }
  const themePick = get('data-theme-pick');
  if (themePick) return setTheme(themePick);
  const appset = get('data-appset');
  if (appset) return toggleSetting(appset);
  const skipAll = get('data-mampall');
  if (skipAll) return mampSkipAll(get('data-kind'), skipAll === 'skip');
  const skipKind = get('data-mampskip');
  if (skipKind) return mampToggleSkip(skipKind, get('data-key'));
  const mamp = get('data-mamp');
  if (mamp) {
    if (mamp === 'dbfind') return mampDbFind();
    if (mamp === 'dbcopy') return mampDbCopy();
    return mamp === 'folder' ? mampChooseFolder() : mampRun(mamp === 'apply');
  }
  if (t.closest('[data-checkupdate]')) return checkUpdate(true);
  if (t.closest('[data-installupdate]')) return installUpdate();
  if (t.closest('[data-add]')) return openAdd();
  const es = get('data-editsite');
  if (es) return openEdit(es);
  if (t.closest('[data-closepanel]')) return closePanel();

  const site = get('data-site');
  if (site) { e.preventDefault(); return act(`open:${site}`, null, () => invoke('open_site', { name: site })); }
  if (t.closest('[data-startsvc]')) {
    return act('*', 'Starting…', async () => {
      const failed = await invoke('start_services');
      if (failed && failed.length) toast(`${failed.length} site(s) could not start: ${failed[0]}`, true);
      return failed;
    }, (failed) => (failed && failed.length ? null : 'Services are running'));
  }
  if (t.closest('[data-stopsvc]')) return act('*', 'Stopping…', () => invoke('stop_services'), 'All services stopped');
  const cfgDone = (msg) => () => { toast(msg); return loadCfg(); };
  const cfgFail = (x) => { toast(String(x), true); loadCfg(); };
  const portVals = () => ['p-http', 'p-https', 'p-mysql'].map((id) => parseInt($('#' + id).value, 10));
  if (t.closest('[data-applyports]')) {
    const [a, b, c] = portVals();
    if (![a, b, c].every((n) => Number.isInteger(n) && n > 0 && n < 65536)) return toast('Enter whole numbers between 2 and 65535', true);
    return act('*', 'Applying ports…', () => invoke('apply_ports', { http: a, https: b, mysql: c }), (f) => (f && f.length ? `Ports changed, but ${f.length} site(s) did not restart` : 'Ports changed')).then(loadCfg);
  }
  if (t.closest('[data-stdports]')) { $('#p-http').value = 80; $('#p-https').value = 443; $('#p-mysql').value = 3306; return; }
  if (t.closest('[data-detectports]')) return invoke('detect_ports').then(([a, b, c]) => { $('#p-http').value = a; $('#p-https').value = b; $('#p-mysql').value = c; toast('Free ports found. Click Apply to use them'); }).catch((x) => toast(String(x), true));
  if (t.closest('[data-changepw]')) { const pw = $('#newpw').value; if (!pw) return toast('Type the new password first', true); return invoke('change_mysql_password', { password: pw }).then(cfgDone('Password changed. Update DB_PASSWORD in each wp-config.php')).catch(cfgFail); }
  const mv = get('data-mysqlver');
  if (mv) {
    const on = !dbVersion(mv).enabled;
    const done = act(`mysql:${mv}`, on ? 'Setting up…' : 'Stopping…', () => invoke('set_mysql_version', { version: mv, on }), on ? `MySQL ${mv} is on` : `MySQL ${mv} is off. Its databases are kept`);
    render();
    return done.then(loadCfg);
  }
  if (t.closest('[data-copyrosetta]')) return navigator.clipboard.writeText(ROSETTA_COMMAND).then(() => toast('Command copied')).catch(() => toast('Select the command and press Command C', true));
  if (t.closest('[data-rosettacheck]')) return loadCfg().then(() => toast(dbVersion('5.7').rosetta === false ? 'Rosetta is not installed yet' : 'Rosetta is installed', dbVersion('5.7').rosetta === false));
  if (t.matches('[data-mysqlenable]')) return invoke('set_mysql_enabled', { on: t.checked }).then(cfgDone(t.checked ? 'MySQL will start with the services' : 'MySQL is left out of the services')).catch(cfgFail);
  if (t.matches('[data-mysqlnet]')) return invoke('set_mysql_network', { on: t.checked }).then(cfgDone(t.checked ? 'MySQL accepts network connections' : 'MySQL accepts only this Mac')).catch(cfgFail);
  const dbt = get('data-dbtool'); if (dbt) return invoke('open_db_tool', { name: dbt }).catch((x) => toast(String(x), true));
  if (t.closest('[data-choosemysqllog]')) return invoke('choose_mysql_log_file').then((p) => { if (p) $('#mysqllog').value = p; }).catch((x) => toast(String(x), true));
  if (t.closest('[data-savemysqllog]')) return invoke('set_mysql_log', { path: $('#mysqllog').value }).then(cfgDone('Log file saved')).catch(cfgFail);
  if (t.closest('[data-resetmysqllog]')) return invoke('set_mysql_log', { path: null }).then(cfgDone('Log file is back in the DevHost folder')).catch(cfgFail);
  if (t.closest('[data-showmysqllog]')) return invoke('reveal_path', { path: $('#mysqllog').value }).catch((x) => toast(String(x), true));

  const mod = get('data-mod');
  if (mod && t.matches('input[type=checkbox]')) {
    const on = t.checked;
    return invoke('set_apache_module', { name: mod, on })
      .then(() => { S.apache.mods.find((m) => m.short === mod).enabled = on; toast(`${mod}_module is ${on ? 'on' : 'off'}`); render(); })
      .catch((x) => { t.checked = !on; toast(String(x), true); });
  }
  if (t.closest('[data-chooselog]')) return invoke('choose_log_file').then((p) => { if (p) $('#apachelog').value = p; }).catch((x) => toast(String(x), true));
  if (t.closest('[data-savelog]')) return invoke('set_apache_log', { path: $('#apachelog').value })
    .then((p) => { S.apache.log = p; toast('Log file saved'); render(); }).catch((x) => toast(String(x), true));
  if (t.closest('[data-resetlog]')) return invoke('set_apache_log', { path: null })
    .then((p) => { S.apache.log = p; toast('Log file is back in the DevHost folder'); render(); }).catch((x) => toast(String(x), true));
  if (t.closest('[data-showlog]')) return invoke('reveal_path', { path: $('#apachelog').value }).catch((x) => toast(String(x), true));

  if (t.matches('[data-dbsel]')) {
    const n = t.getAttribute('data-dbsel');
    S.dbSel = t.checked ? [...new Set([...S.dbSel, n])] : S.dbSel.filter((x) => x !== n);
    return render();
  }
  if (t.matches('[data-dbselall]')) {
    const shown = dbShown().map(dbKey);
    S.dbSel = t.checked ? [...new Set([...S.dbSel, ...shown])] : S.dbSel.filter((x) => !shown.includes(x));
    return render();
  }
  if (t.closest('[data-dbreload]')) return loadDbs();
  if (t.closest('[data-dbexportsel]')) return act('*', `Exporting ${S.dbSel.length} database(s)…`, () => invoke('export_databases', { names: S.dbSel }), (p) => `Saved in ${tilde(p)}`);
  const dbx = get('data-dbexport');
  if (dbx) return act('*', `Exporting ${dbLabel(dbx)}…`, () => invoke('export_databases', { names: [dbx] }), (p) => `Saved in ${tilde(p)}`);
  const dbi = get('data-dbimport');
  if (dbi) return openImport(dbi);
  const dbd = get('data-dbdrop');
  if (dbd) {
    const d = dbOnKey(dbd);
    return confirmBox(`Delete ${dbLabel(dbd)}?`, `This permanently deletes the database and its ${d ? d.tables : ''} tables${d && d.site ? `. The site ${d.site} uses it and will stop working until you import it again` : ''}. Export it first if you may need it.`, 'Delete', async () => {
      await act('*', `Deleting ${dbLabel(dbd)}…`, () => invoke('drop_database', { name: dbd }), `${dbLabel(dbd)} was deleted`);
      loadDbs();
    });
  }
  const aa = get('data-aliasadd');
  if (aa) {
    const el = $('#p-alias');
    const address = (el && el.value || '').trim();
    if (!address) return toast('Type an address such as kbwfinancial.local', true);
    return act(aa, `Adding ${address.split(/[\s,;]+/).filter(Boolean).length} address(es)… (your password may be needed once)`, () => invoke('add_alias', { name: aa, address }), `Added to ${aa}`);
  }
  const ad = get('data-aliasdel');
  if (ad) {
    const address = t.closest('[data-aliasdel]').getAttribute('data-alias');
    return act(ad, `Removing ${address}…`, () => invoke('remove_alias', { name: ad, address }), `${address} removed`);
  }
  const ss = get('data-sitesearch');
  if (ss) {
    const on = !(t.closest('[data-sitesearch]').classList.contains('on'));
    return act(ss, on ? 'Turning search on…' : 'Turning search off…', () => invoke('set_site_search', { name: ss, on }), on ? `Search is on for ${ss}` : `Search is off for ${ss}`).then(loadSearch);
  }
  const st = get('data-searchtoggle');
  if (st) {
    const [id, dir] = st.split(':');
    const on = dir === 'on', nm = ENGINES[id] || id;
    const busyText = !on ? `Turning ${nm} off…` : id === 'opensearch' ? 'Turning OpenSearch on… (the first time it downloads about 300 MB)' : 'Turning Elasticsearch on… (the first time it downloads about 600 MB)';
    S.engBusy = { ...(S.engBusy || {}), [id]: on ? 'on' : 'off' };
    return act('search', busyText, () => invoke('set_search_enabled', { engine: id, on }), `${nm} is ${on ? 'on' : 'off'}`)
      .then(loadSearch)
      .finally(() => { delete S.engBusy[id]; update(); });
  }
  if (t.closest('[data-searchcheck]')) {
    return act('search', 'Checking for engine updates…', () => invoke('check_search_updates'), (list) => {
      S.engUpd = list;
      if (!list.length) return 'No search engine is downloaded yet';
      const n = list.filter((u) => u.available).length;
      return n ? `${n} update${n > 1 ? 's' : ''} available` : list.some((u) => u.latest == null) ? 'Could not check. Are you online?' : 'Everything is up to date';
    }).then(() => update());
  }
  const su = get('data-searchupdate');
  if (su) {
    const nm = ENGINES[su] || su;
    S.engBusy = { ...(S.engBusy || {}), [su]: 'on' };
    return act('search', `Updating ${nm}…`, () => invoke('update_search_engine', { engine: su }), `${nm} updated`)
      .then(() => { S.engUpd = (S.engUpd || []).filter((u) => u.id !== su); return loadSearch(); })
      .finally(() => { delete S.engBusy[su]; update(); });
  }
  const sv = get('data-searchsave');
  if (sv) {
    const num = (sel) => parseInt($(sel).value, 10) || 0;
    const port = num(`#s-port-${sv}`), heapMb = num(`#s-heap-${sv}`);
    // Keep what was picked on screen while it saves, so the menu does not jump back.
    const cur = engineInfo(sv);
    if (cur) { if (port) cur.port = port; if (heapMb) cur.heap_mb = heapMb; }
    return act('search', `Saving ${ENGINES[sv]} settings…`, () => invoke('set_search_options', { engine: sv, port, heapMb }), `${ENGINES[sv]} settings saved`).then(() => { return loadSearch(); });
  }
  const mt = get('data-mailtoggle');
  if (mt) return act('*', mt === 'on' ? 'Turning mail on…' : 'Turning mail off…', () => invoke('set_mail', { on: mt === 'on' }), mt === 'on' ? 'Mail catcher is on' : 'Mail catcher is off');
  if (t.closest('[data-mail]')) return invoke('open_mail').catch((x) => toast(String(x), true));

  const folder = get('data-folder'); if (folder) return invoke('open_folder', { name: folder }).catch((x) => toast(String(x), true));
  const term = get('data-terminal'); if (term) return invoke('open_terminal', { name: term }).catch((x) => toast(String(x), true));
  const logs = get('data-logs'); if (logs) { S.logsSite = logs; closePanel(); S.page = 'logs'; return render(); }

  const exp = get('data-export');
  if (exp) return act(`db:${exp}`, null, () => invoke('db_export', { name: exp }), (p) => `Saved ${tilde(p)}`);
  const imp = get('data-import');
  if (imp) return act(`db:${imp}`, null, () => invoke('db_import', { name: imp }), (ok) => (ok ? 'Database imported' : 'Import cancelled'));

  const rm = get('data-remove');
  if (rm) return confirmBox(`Remove ${rm}?`, 'The site stops and leaves your list. Your files and database are kept.', 'Remove', async () => {
    closePanel();
    await act(rm, 'Removing…', () => invoke('remove_site', { name: rm }), `${rm} was removed`);
  });

  const fix = get('data-fix');
  if (fix) {
    if (fix === 'recheck') return loadChecks();
    const run = { setup: ['run_setup', 'Everything is downloaded'], hosts: ['sync_hosts', 'Hosts file updated'] }[fix];
    return act('*', fix === 'setup' ? 'Downloading…' : 'Working…', () => invoke(run[0]), run[1]).then(() => { loadChecks(); loadComponents(); });
  }

  const inst = get('data-install');
  if (inst) return act('*', 'Downloading…', () => invoke('install_component', { id: inst }), 'Downloaded').then(loadComponents);

  const row = get('data-open');
  if (row && !t.closest('button,a')) { S.panel = row; panelSig = ''; syncPanel(); }
}
document.addEventListener('click', (e) => {
  const btn = e.target.closest('button.btn');
  lastBtn = btn;
  const work = onDocClick(e);
  if (btn) track(btn, work);
});

document.addEventListener('change', (e) => {
  const sel = e.target && e.target.closest && e.target.closest('[data-siteenginesel]');
  if (sel) {
    const name = sel.getAttribute('data-siteenginesel'), id = sel.value;
    if (siteBusy(name)) return;
    act(name, `Switching ${name} to ${ENGINES[id]}…`, () => invoke('set_site_engine', { name, engine: id }), `${name} now uses ${ENGINES[id]}`).then(loadSearch);
  }
});
document.addEventListener('input', (e) => {
  if (e.target.id === 'modq') { S.apache.q = e.target.value; $('#modrows').innerHTML = apacheRows(); }
  if (e.target.id === 'dbq') { S.dbQ = e.target.value; $('#dbrows').innerHTML = dbRowsHtml(); }
  if (e.target.id === 'q') { S.q = e.target.value; $('#rows').innerHTML = rowsHtml(); }
});
document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') { $('#modal-root').innerHTML = ''; closePanel(); }
});

// ---------- start ----------

(async function init() {
  try { S.php = await invoke('php_versions'); } catch (_) {}
  try { S.ver = await invoke('app_version'); } catch (_) {}
  await loadSettings();
  render();
  await refresh();
  setInterval(() => { if (!Object.keys(S.busy).length && !S.pending) refresh(); }, 4000);
  // Look for a new version a few seconds after launch, then every six hours.
  setTimeout(() => checkUpdate(false), 5000);
  setInterval(() => checkUpdate(false), 6 * 60 * 60 * 1000);
})();
