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
  const view = (s) => ({ ...s, url: `${s.https ? 'https' : 'http'}://${s.domain}`, database: s.name.replace(/-/g, '_') + '_db' });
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
  let dlBytes = 0;
  let mailOn = true;
  let dbs = ['achsedu_db','consteril_db','massagechairstore_db','usd_new','usd-pce','volantetech','wp_bluesnap'].map((n, i) => ({ name: n, tables: 12 + i * 7, mb: 3.5 + i * 11, site: null }));
  const srch = { enabled: false, running: false, installed: false, version: null, major: '8', port: 9200, heap_mb: 512, url: 'http://127.0.0.1:9200', sites: [] };
  const state = { on: !params.get('stopped') };
  if (!state.on) sites.forEach((s) => (s.running = false));
  const handlers = {
    list_sites: async () => sites.map(view),
    app_version: async () => '0.1.0',
    get_app_settings: async () => ({ ...(window.__appset || { launch_at_login: false, auto_update: false }) }),
    set_app_settings: async (a) => { await wait(200); window.__appset = { launch_at_login: a.launchAtLogin, auto_update: a.autoUpdate }; return { ...window.__appset }; },
    check_update: async () => { await wait(700); return { configured: true, current: '0.1.0', available: true, version: '0.2.0', notes: 'Aliases, faster start' }; },
    install_update: async () => { await wait(1500); throw 'Preview only: nothing was installed.'; },
    services: async () => ({ web: state.on && !notReady && sites.length > 0, php: state.on && !notReady && sites.length > 0, db: state.on && !notReady, mail: state.on && !notReady && mailOn, mail_enabled: mailOn, search: !!srch.running, search_enabled: !!srch.enabled, ready: !notReady }),
    components: async () => comps,
    install_component: async ({ id }) => { for (let i = 0; i < 4; i++) { dlBytes += 9e6; await wait(400); } dlBytes = 0; const c = comps.find((x) => x.id === id); c.installed = true; c.version = 'new'; },
    progress: async () => (dlBytes ? { label: 'Database (MySQL 8.4)', bytes: dlBytes } : null),
    doctor: async () => [
      { label: 'Programs are downloaded (web server, PHP, database, mail)', ok: !notReady, hint: 'Still to download: Web server, PHP 8.3. Run `devhost setup`' },
      { label: 'Port 3306 is free for the database', ok: false, hint: "Port 3306 is used by 'mysqld'. Quit it (MAMP, Valet, Herd, Apache or another MySQL) and try again" },
      { label: 'Site domains are in /etc/hosts', ok: true, hint: '' },
      { label: "Browser trusts DevHost's certificates (HTTPS)", ok: true, hint: '' },
    ],
    php_versions: async () => ['8.1', '8.2', '8.3', '8.4', '8.5'],
    choose_folder: async () => '/Users/abdul/Sites/new-client',
    add_site: async ({ args }) => { await wait(1500); sites.push({ name: args.name, domain: args.domain, php: args.php, https: args.https, folder: args.folder, running: true }); return view(get(args.name)); },
    set_php: async ({ name, version }) => { await wait(900); get(name).php = version; return view(get(name)); },
    remove_site: async ({ name }) => { sites.splice(sites.indexOf(get(name)), 1); },
    start_services: async () => { await wait(1200); sites.forEach((s) => (s.running = true)); state.on = true; return []; },
    stop_services: async () => { await wait(1000); sites.forEach((s) => (s.running = false)); state.on = false; },
    run_setup: async () => { for (let i = 0; i < 5; i++) { dlBytes += 20e6; await wait(500); } dlBytes = 0; comps.forEach((c) => (c.installed = true)); }, sync_hosts: async () => wait(300),
    open_site: async () => {}, open_mail: async () => {}, settings: async () => ({ ...cfg }), db_tools: async () => [{ name: 'Sequel Ace', installed: true }, { name: 'TablePlus', installed: false }],
    apply_ports: async ({ http, https, mysql }) => { await wait(500); Object.assign(cfg, { http_port: http, https_port: https, mysql_port: mysql }); return []; }, detect_ports: async () => [8080, 8443, 3307],
    change_mysql_password: async () => { cfg.password_is_default = false; }, set_mysql_network: async ({ on }) => { if (on && cfg.password_is_default) throw 'change the database password first'; cfg.mysql_network = on; },
    set_mysql_log: async ({ path }) => { cfg.mysql_log = path || '/Users/jo/devhost/logs/mysql-error.log'; }, set_mysql_enabled: async ({ on }) => { cfg.mysql_enabled = on; }, open_db_tool: async () => {}, choose_mysql_log_file: async () => '/Users/jo/Sites/mysql_error.log', apache_modules: async () => apacheMods.map((x) => ({ ...x })), set_apache_module: async ({ name, on }) => { await wait(300); apacheMods.find((x) => x.short === name).enabled = on; }, apache_log: async () => apacheLog, set_apache_log: async ({ path }) => { apacheLog = path || '/Users/jo/devhost/logs/apache.log'; return apacheLog; }, choose_log_file: async () => '/Users/jo/Sites/apache_error.log', reveal_path: async () => {}, list_databases: async () => { sites.forEach((s) => { const d = dbs.find((x) => x.name === s.database); if (d) d.site = s.name; }); return dbs.map((d) => ({ ...d })); }, export_databases: async ({ names }) => '/Users/jo/Downloads/devhost-databases-' + names.length, import_database: async () => true, drop_database: async ({ name }) => { await wait(300); dbs = dbs.filter((d) => d.name !== name); }, add_alias: async ({ name, address }) => { await wait(500); const x = sites.find((s) => s.name === name); x.aliases = [...(x.aliases || []), ...address.split(/[\s,;]+/).filter(Boolean)]; return { ...x }; }, remove_alias: async ({ name, address }) => { await wait(400); const x = sites.find((s) => s.name === name); x.aliases = (x.aliases || []).filter((a) => a !== address); return { ...x }; }, set_site_database: async ({ name, database }) => { const x = sites.find((s) => s.name === name); x.database = database; return { ...x }; }, search_view: async () => { srch.sites = sites.map((s) => ({ name: s.name, domain: s.domain, on: !!s.search, prefix: s.name.replace(/-/g, '_') + '_' })); return { ...srch }; }, set_search_enabled: async ({ on }) => { await wait(500); srch.enabled = on; srch.running = on; srch.installed = true; srch.version = '8.19.9-darwin-aarch64'; }, set_search_options: async ({ version, port, heapMb }) => { srch.major = version; srch.port = port; srch.heap_mb = heapMb; srch.url = 'http://127.0.0.1:' + port; }, set_site_search: async ({ name, on }) => { await wait(400); const x = sites.find((s) => s.name === name); if (x) x.search = on; if (on) { srch.enabled = true; srch.running = true; } }, clear_site_indexes: async () => 'Deleted 0 index(es)', set_mail: async ({ on }) => { await wait(400); mailOn = on; }, open_folder: async () => {}, open_terminal: async () => {},
    site_logs: async ({ name }) => `── web ──\n172.18.0.2 - - [17/Dec/2026:18:04:11 +0000] "GET / HTTP/1.1" 200 5123 "-" "Mozilla/5.0"\n172.18.0.2 - - [17/Dec/2026:18:04:12 +0000] "GET /wp-content/themes/${name}/style.css HTTP/1.1" 200 812\n── php ──\n[17-Dec-2026 18:03:58] NOTICE: fpm is running, pid 1\n[17-Dec-2026 18:03:58] NOTICE: ready to handle connections`,
    db_info: async () => '', db_export: async ({ name }) => `/Users/abdul/Downloads/${name}_db.sql`, db_import: async () => true,
  };
  window.__TAURI__ = { core: { invoke: (cmd, args) => (handlers[cmd] ? handlers[cmd](args || {}) : Promise.reject(new Error('unknown command ' + cmd))) } };
})();
