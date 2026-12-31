// Sample backend so the screens can be previewed in a normal browser (no Tauri).
(function () {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const sites = [
    { name: 'avc', domain: 'avc.local', aliases: ['avc-shop.local'], php: '8.3', https: true, folder: '/Users/abdul/Sites/avc', running: true },
    { name: 'wp-blog', domain: 'blog.local', php: '8.2', https: true, folder: '/Users/abdul/Sites/wp-blog', running: true },
    { name: 'shop-demo', domain: 'shop.local', php: '8.1', https: true, folder: '/Users/abdul/Sites/shop-demo', running: true },
    { name: 'portfolio', domain: 'portfolio.local', php: '8.3', https: false, folder: '/Users/abdul/Sites/portfolio', running: false },
    { name: 'api-sandbox', domain: 'api.local', php: '8.4', https: true, folder: '/Users/abdul/Sites/api-sandbox', running: true },
  ];
  const view = (s) => ({ mysql: '8.4', ...s, url: `${s.https ? 'https' : 'http'}://${s.domain}`, database: s.name.replace(/-/g, '_') + '_db' });
  const get = (n) => sites.find((s) => s.name === n);
  const params = new URLSearchParams(location.search);
  if (params.get('empty')) sites.length = 0;
  const notReady = !!params.get('notready');
  const comps = [
    { id: 'mysql', label: 'Database (MySQL 8.4)', version: '8.4.5', size: 'about 250 MB' },
    { id: 'mailpit', label: 'Mail catcher (Mailpit)', version: '1.27.0', size: '15 MB' },
    { id: 'wp-cli', label: 'WP-CLI', version: null, size: '7 MB' },
    { id: 'php-8.1', label: 'PHP 8.1', version: '8.1.31', size: '30 MB' },
    { id: 'php-8.2', label: 'PHP 8.2', version: null, size: '30 MB' },
    { id: 'php-8.3', label: 'PHP 8.3', version: '8.3.19', size: '30 MB' },
    { id: 'php-8.4', label: 'PHP 8.4', version: null, size: '30 MB' },
    { id: 'php-8.5', label: 'PHP 8.5', version: null, size: '30 MB' },
  ].map((c) => ({ ...c, installed: !notReady && !!c.version }));
  const modNames = [['access_compat','Group authorizations based on host (name or IP address)',1,0],['actions','Run CGI scripts based on media type or request method',0,0],['alias','Map parts of the filesystem into the document tree and redirect URLs',1,1],['auth_basic','Basic authentication',1,0],['authz_host','Group authorizations based on host (name or IP address)',1,0],['deflate','Compress content (gzip) before sending it',1,0],['expires','Set Expires and Cache-Control headers',1,0],['headers','Customize HTTP request and response headers (Header set ...)',1,0],['http2','HTTP/2 support',0,0],['proxy_fcgi','FastCGI support for the proxy (how PHP is reached)',1,1],['rewrite','Rewrite rules for URLs (.htaccess permalinks)',1,1],['ssl','HTTPS (TLS) support',1,1],['status','Server status page',0,0]];
  const apacheMods = modNames.map(([s, d, e, l]) => ({ name: s + '_module', short: s, description: d, enabled: !!e, locked: !!l }));
  let apacheLog = '/Users/jo/devhost/logs/apache.log';
  let cfg = { http_port: 80, https_port: 443, mysql_port: 3306, mysql_network: false, mysql_enabled: true, mysql_log: '/Users/jo/devhost/logs/mysql-error.log', password_is_default: true, mysql_running: true };
  const dbOn = { '8.4': true, '8.0': false, '5.7': true };
  sites[2].mysql = '5.7';
  const versions = () => [['8.4', cfg.mysql_port], ['8.0', 3310], ['5.7', 3309]].map(([id, port]) => {
    const used = sites.filter((s) => (s.mysql || '8.4') === id).map((s) => s.name);
    return { id, port, rosetta: params.get('rosetta') && id === '5.7' ? params.get('rosetta') === 'yes' : null, enabled: dbOn[id], installed: id !== '8.0', running: dbOn[id] && state.on && (id === '8.4' || used.length > 0), sites: used };
  });
  let dlBytes = 0;
  let mockDl = null;
  let mailOn = true;
  let dbs = ['achsedu_db','consteril_db','massagechairstore_db','usd_new','usd-pce','volantetech','wp_bluesnap'].map((n, i) => ({ name: n, tables: 12 + i * 7, mb: 3.5 + i * 11, site: null }));
  const engs = {
    elasticsearch: { id: 'elasticsearch', name: 'Elasticsearch 8', enabled: true, running: true, installed: true, version: '8.19.21', port: 9200, heap_mb: 512 },
    elasticsearch7: { id: 'elasticsearch7', name: 'Elasticsearch 7', enabled: false, running: false, installed: false, version: null, port: 9202, heap_mb: 512 },
    opensearch: { id: 'opensearch', name: 'OpenSearch 2.19', enabled: false, running: false, installed: false, version: null, port: 9201, heap_mb: 512 },
    opensearch3: { id: 'opensearch3', name: 'OpenSearch 3', enabled: false, running: false, installed: false, version: null, port: 9203, heap_mb: 512 },
  };
  sites.forEach((x, i) => { if (i === 0) { x.search = true; } if (i === 1) { x.search = true; x.search_engine = 'opensearch'; engs.opensearch.enabled = true; engs.opensearch.running = true; engs.opensearch.installed = true; engs.opensearch.version = '2.19.1'; engs.opensearch.fresh = true; } });
  const state = { on: !params.get('stopped') };
  if (!state.on) sites.forEach((s) => (s.running = false));
  const handlers = {
    list_sites: async () => sites.map(view),
    app_version: async () => '0.1.0',
    get_app_settings: async () => ({ ...(window.__appset || { launch_at_login: false, auto_update: false }) }),
    set_app_settings: async (a) => { await wait(200); window.__appset = { launch_at_login: a.launchAtLogin, auto_update: a.autoUpdate }; return { ...window.__appset }; },
    check_update: async () => { await wait(700); return { configured: true, current: '0.1.0', available: true, version: '0.2.0', notes: 'Aliases, faster start' }; },
    install_update: async () => { await wait(1500); throw 'Preview only: nothing was installed.'; },
    services: async () => ({ web: state.on && !notReady && sites.length > 0, php: state.on && !notReady && sites.length > 0, db: state.on && !notReady, mail: state.on && !notReady && mailOn, mail_enabled: mailOn, search: engs.elasticsearch.running, search_enabled: engs.elasticsearch.enabled, opensearch: engs.opensearch.running, opensearch_enabled: engs.opensearch.enabled, engines: Object.fromEntries(Object.values(engs).map((e) => [e.id, e.running])), ready: !notReady }),
    components: async () => comps,
    install_component: async ({ id }) => { for (let i = 0; i < 4; i++) { dlBytes += 9e6; await wait(400); } dlBytes = 0; const c = comps.find((x) => x.id === id); c.installed = true; c.version = 'new'; },
    progress: async () => mockDl || (dlBytes ? { label: 'Database (MySQL 8.4)', bytes: dlBytes } : null),
    doctor: async () => [
      { label: 'Programs are downloaded (web server, PHP, database, mail)', ok: !notReady, hint: 'Still to download: Web server, PHP 8.3. Run `devhost setup`' },
      { label: 'Port 3306 is free for the database', ok: false, hint: "Port 3306 is used by 'mysqld'. Quit it (MAMP, Valet, Herd, Apache or another MySQL) and try again" },
      { label: 'Site domains are in /etc/hosts', ok: true, hint: '' },
      { label: "Browser trusts DevHost's certificates (HTTPS)", ok: true, hint: '' },
    ],
    php_versions: async () => ['8.1', '8.2', '8.3', '8.4', '8.5'],
    choose_folder: async () => '/Users/abdul/Sites/new-client',
    choose_mamp_conf: async () => null,
    mamp_databases: async () => { await wait(700); return [
      { name: 'achs', tables: 24, mb: 48.2, status: 'ready to copy', ok: true, changes: true, have: {}, site: 'avc', version: '8.4' },
      { name: 'bankw', tables: 61, mb: 215.4, status: 'ready to copy', ok: true, changes: true, have: {}, site: 'shop-demo', version: '5.7' },
      { name: 'blog', tables: 12, mb: 3.1, status: 'already in DevHost (12 tables), left as it is', ok: true, changes: false, have: { '8.4': 12 }, site: null, version: '8.4' },
    ]; },
    copy_mamp_database: async ({ name }) => { await wait(900); return { name, tables: name === 'achs' ? 24 : 61, mb: name === 'achs' ? 48.2 : 215.4, status: 'copied', ok: true, changes: true }; },
    import_mamp: async ({ apply, skip }) => { await wait(900); return [
      { domain: 'achsedu.local', folder: '/Users/abdul/Sites/achsedu', php: '8.2', database: 'achs', status: apply ? 'added' : 'ready', ok: true, changes: true },
      { domain: 'bankw.local', folder: '/Users/abdul/Sites/bankw', php: '8.1', database: 'bankw', status: apply ? 'added, PHP 7.4.33 is not offered, using 8.1' : 'PHP 7.4.33 is not offered, using 8.1', ok: true, changes: true },
      { domain: 'old.local', folder: '/Users/abdul/Sites/old', php: '8.3', database: null, status: 'skipped: folder not found', ok: false, changes: false },
      { domain: 'shop.local', folder: '/Users/abdul/Sites/shop', php: '8.2', database: null, status: 'already in DevHost', ok: true, changes: false },
    ].map((l) => (skip.includes(l.domain) ? { ...l, status: 'skipped by you', changes: false } : l)); },
    add_site: async ({ args }) => { await wait(1500); sites.push({ name: args.name, domain: args.domain, php: args.php, https: args.https, folder: args.folder, running: true }); return view(get(args.name)); },
    update_site: async ({ name, folder, domain }) => { await wait(600); const x = get(name); if (folder) x.folder = folder; if (domain) x.domain = domain; return view(x); },
    set_php: async ({ name, version }) => { await wait(900); get(name).php = version; return view(get(name)); },
    remove_site: async ({ name }) => { sites.splice(sites.indexOf(get(name)), 1); },
    start_services: async () => { await wait(1200); sites.forEach((s) => (s.running = true)); state.on = true; return []; },
    stop_services: async () => { await wait(1000); sites.forEach((s) => (s.running = false)); state.on = false; },
    run_setup: async () => { for (let i = 0; i < 5; i++) { dlBytes += 20e6; await wait(500); } dlBytes = 0; comps.forEach((c) => (c.installed = true)); }, sync_hosts: async () => wait(300),
    open_site: async () => {}, open_mail: async () => {}, settings: async () => ({ ...cfg, mysql_versions: versions() }), set_mysql_version: async ({ version, on }) => { await wait(900); dbOn[version] = on; }, set_site_mysql: async ({ name, version }) => { await wait(900); get(name).mysql = version; return `${name} now uses MySQL ${version}`; }, db_tools: async () => [{ name: 'Sequel Ace', installed: true }, { name: 'TablePlus', installed: false }],
    apply_ports: async ({ http, https, mysql }) => { await wait(500); Object.assign(cfg, { http_port: http, https_port: https, mysql_port: mysql }); return []; }, detect_ports: async () => [8080, 8443, 3307],
    change_mysql_password: async () => { cfg.password_is_default = false; }, set_mysql_network: async ({ on }) => { if (on && cfg.password_is_default) throw 'change the database password first'; cfg.mysql_network = on; },
    set_mysql_log: async ({ path }) => { cfg.mysql_log = path || '/Users/jo/devhost/logs/mysql-error.log'; }, set_mysql_enabled: async ({ on }) => { cfg.mysql_enabled = on; }, open_db_tool: async () => {}, choose_mysql_log_file: async () => '/Users/jo/Sites/mysql_error.log', apache_modules: async () => apacheMods.map((x) => ({ ...x })), set_apache_module: async ({ name, on }) => { await wait(300); apacheMods.find((x) => x.short === name).enabled = on; }, apache_log: async () => apacheLog, set_apache_log: async ({ path }) => { apacheLog = path || '/Users/jo/devhost/logs/apache.log'; return apacheLog; }, choose_log_file: async () => '/Users/jo/Sites/apache_error.log', reveal_path: async () => {}, list_databases: async () => { sites.forEach((s) => { const d = dbs.find((x) => x.name === s.database); if (d) d.site = s.name; }); return [...dbs.map((d) => ({ mysql: '8.4', ...d })), { name: 'shop_demo_db', tables: 31, mb: 22.4, site: 'shop-demo', mysql: '5.7' }]; }, export_databases: async ({ names }) => { for (let i = 1; i <= 9; i++) { mockDl = { label: 'database', bytes: 0, total: 0, percent: i * 10, stage: names.length > 1 ? `2 of ${names.length}: Exporting from MySQL 8.4` : 'Exporting from MySQL 8.4' }; await wait(700); } mockDl = null; return '/Users/jo/Downloads/devhost-databases-' + names.length; }, import_database: async () => { for (let i = 1; i <= 9; i++) { mockDl = { label: 'database', bytes: 0, total: 0, percent: i * 10, stage: 'Importing into MySQL 8.4' }; await wait(700); } mockDl = null; return true; }, copy_databases: async ({ names, version }) => { for (let i = 1; i <= 9; i++) { mockDl = { label: 'database', bytes: 0, total: 0, percent: i * 10, stage: `1 of ${names.length}: Importing into MySQL ${version}` }; await wait(700); } mockDl = null; return `${names.length} copied to MySQL ${version}`; }, drop_database: async ({ name }) => { await wait(300); dbs = dbs.filter((d) => d.name !== name); }, add_alias: async ({ name, address }) => { await wait(500); const x = sites.find((s) => s.name === name); x.aliases = [...(x.aliases || []), ...address.split(/[\s,;]+/).filter(Boolean)]; return { ...x }; }, remove_alias: async ({ name, address }) => { await wait(400); const x = sites.find((s) => s.name === name); x.aliases = (x.aliases || []).filter((a) => a !== address); return { ...x }; }, set_site_database: async ({ name, database }) => { const x = sites.find((s) => s.name === name); x.database = database; return { ...x }; }, search_view: async () => ({ engines: Object.values(engs).map((e) => ({ ...e, url: 'http://127.0.0.1:' + e.port })), sites: sites.map((x) => ({ name: x.name, domain: x.domain, on: !!x.search, prefix: x.name.replace(/-/g, '_') + '_', engine: x.search_engine || 'elasticsearch' })) }), set_search_enabled: async ({ engine, on }) => { const e = engs[engine]; if (on && e.fresh) { e.fresh = false; for (let i = 0; i <= 10; i++) { mockDl = { label: e.name, bytes: i * 20e6, total: 200e6, percent: i * 10, stage: 'Downloading ' + e.name }; await wait(1500); } mockDl = null; } await wait(300); e.enabled = on; e.running = on; if (on) { e.installed = true; e.version = e.version || '2.19.1'; } }, check_search_updates: async () => { await wait(900); return Object.values(engs).filter((e) => e.installed).map((e) => ({ id: e.id, name: e.name, installed: e.version || '', latest: e.id === 'elasticsearch' ? '8.19.24' : e.version, available: e.id === 'elasticsearch' })); }, update_search_engine: async ({ engine }) => { const e = engs[engine]; for (let i = 0; i <= 10; i++) { mockDl = { label: e.name, bytes: i * 60e6, total: 600e6, percent: i * 10, stage: 'Downloading ' + e.name }; await wait(400); } mockDl = null; e.version = '8.19.24'; }, set_search_options: async ({ engine, port, heapMb }) => { const e = engs[engine]; e.port = port; e.heap_mb = heapMb; }, set_site_engine: async ({ name, engine }) => { await wait(400); const x = sites.find((q) => q.name === name); if (x) x.search_engine = engine; if (x && x.search) { engs[engine].enabled = true; engs[engine].running = true; } }, set_site_search: async ({ name, on }) => { await wait(400); const x = sites.find((q) => q.name === name); if (x) x.search = on; if (on) { const e = engs[(x && x.search_engine) || 'elasticsearch']; e.enabled = true; e.running = true; } }, clear_site_indexes: async () => 'Deleted 0 index(es)', set_mail: async ({ on }) => { await wait(400); mailOn = on; }, open_folder: async () => {}, open_terminal: async () => {},
    site_logs: async ({ name }) => `── web ──\n172.18.0.2 - - [17/Dec/2026:18:04:11 +0000] "GET / HTTP/1.1" 200 5123 "-" "Mozilla/5.0"\n172.18.0.2 - - [17/Dec/2026:18:04:12 +0000] "GET /wp-content/themes/${name}/style.css HTTP/1.1" 200 812\n── php ──\n[17-Dec-2026 18:03:58] NOTICE: fpm is running, pid 1\n[17-Dec-2026 18:03:58] NOTICE: ready to handle connections`,
    db_info: async () => '', db_export: async ({ name }) => `/Users/abdul/Downloads/${name}_db.sql`, db_import: async () => true,
  };
  window.__TAURI__ = { core: { invoke: (cmd, args) => (handlers[cmd] ? handlers[cmd](args || {}) : Promise.reject(new Error('unknown command ' + cmd))) } };
})();
