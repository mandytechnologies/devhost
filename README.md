# DevHost

Run local sites at real addresses like `https://avc.local` instead of `localhost:8888`.
No Docker, no Homebrew. DevHost downloads and runs its own PHP, MySQL and Mailpit,
and uses the Apache that macOS already includes, the way MAMP Pro does:

- **Apache** serves each domain on ports 80 and 443. `.htaccess` files work (rewrites, redirects, headers).
  DevHost uses the Apache already on your Mac (macOS `/usr/sbin/httpd`, Homebrew or MAMP; it never changes it)
  and makes trusted HTTPS certificates with its own local authority
- **PHP 8.1 to 8.5** (static builds), one PHP-FPM process per version in use
- **MySQL 8.4**, one shared server, one database per site
- **Mailpit** catches every email your sites send
- **WP-CLI** for WordPress commands

Everything lives in `~/devhost`. The only system file DevHost edits is `/etc/hosts`.

## First run

The first time you start a site DevHost downloads what it needs (about 300 MB, once):
PHP, MySQL and Mailpit. After that it works offline. Extra PHP versions download
when a site first uses them. You can also download everything up front with `devhost setup`
or the "Download now" button in the app.

macOS asks for your password twice at most: once to add the site name to `/etc/hosts`
(each new domain) and once to trust DevHost's certificate authority (first HTTPS site).
Ports 80 and 443 need no special permission on current macOS.

Firefox keeps its own certificate list. In `about:config` set
`security.enterprise_roots.enabled` to `true` so it trusts DevHost too.

## Build

Needs Rust (https://rustup.rs) and Xcode command line tools (`xcode-select --install`).

```sh
source ~/.cargo/env
./scripts/build-app.sh       # universal DevHost.dmg (Intel + Apple Silicon); add --here for this Mac only
cargo build --release        # only the `devhost` command
```

## Use it

```sh
cd ~/Sites/avc
devhost init                 # creates devhost.yaml (domain avc.local, PHP 8.3)
devhost start                # https://avc.local is live
devhost php 8.4              # switch PHP version
devhost wp plugin list       # run WP-CLI
devhost db import dump.sql   # import into this site's database
devhost list                 # all sites and their status
devhost stop                 # stop this site (devhost stop --all stops everything)
devhost doctor               # check that everything works
```

In `wp-config.php` use `DB_HOST` = `localhost`, `DB_USER` = `root`, `DB_PASSWORD` = `root`.
From TablePlus or Sequel Ace: host `127.0.0.1`, port `3306`.

## Layout

```
crates/devhost-core   config, site list, downloads, process control, the engine
crates/devhost-cli    the `devhost` command
crates/devhost-app    the Mac app window (Tauri, plain HTML/JS, no Node needed)
```

Run the tests with `cargo test`. To preview the app screens in a browser, open
`crates/devhost-app/ui/index.html` (sample data; add `?notready=1` for the first-run state).

Advanced switches (environment variables): `DEVHOST_HOME` (data folder),
`DEVHOST_HTTP_PORT` and `DEVHOST_HTTPS_PORT` (other ports), `DEVHOST_NO_DB=1` (skip MySQL).

## Not done yet

- Apple signing and notarization (the app still needs right-click > Open the first time)
- A remote list of component versions, so new PHP or MySQL builds need no app update
- Tested end to end on Linux with real Apache, PHP-FPM, MySQL and Mailpit; the macOS-specific
  parts (Apache from macOS, downloads, certificate trust, MySQL macOS build) are verified on first run

## App updates (GitHub Releases)

DevHost checks for a newer version a few seconds after it opens, every six hours, and when you press
**Check for updates** at the bottom of the sidebar. If one exists, **Update and restart** downloads it,
replaces the app and restarts it. Your sites, databases and settings in `~/devhost` are not touched.

One-time setup (needs a public GitHub repository for the releases):

```
./scripts/setup-updates.sh your-github-name/devhost   # makes the signing key, fills in tauri.conf.json
./scripts/build-app.sh                                # build and install this version once
```

Keep `~/.devhost-updater.key` safe and private. Existing installs only accept updates signed with it.

Each new version:

```
./scripts/release.sh 0.2.0 "What is new"   # builds, signs, writes latest.json, offers to publish with gh
```

The script sets the version in `tauri.conf.json` and `Cargo.toml`, builds the universal app, and
uploads the `.dmg`, the signed update archive and `latest.json` to a GitHub release tagged `v0.2.0`.
Without the GitHub CLI (`gh`) it leaves the files in `./release/` for you to upload by hand.
Until the setup script has run, the button says that updates are not set up yet.

In **Settings** you can switch on **Open DevHost when I log in** (a login item in `~/Library/LaunchAgents`) and
**Install updates automatically** (a new version is downloaded and DevHost restarts at once).

## Apache modules and log file

The **Apache** page in the app lists every module your Apache has, with a checkbox for each, and lets you
choose where the Apache error log is written (default `~/devhost/logs/apache.log`). Changes apply without
dropping sites, and if Apache rejects a change it is rolled back. From the terminal:

```sh
devhost apache modules               # list modules and whether each is on
devhost apache module expires off    # turn a module off (or on)
devhost apache log                   # show the log file
devhost apache log ~/Sites/apache_error.log
devhost apache log --reset           # back to ~/devhost/logs
```

Modules DevHost needs (rewrite, ssl, proxy and a few others) cannot be turned off. Turning off a module
your `.htaccess` uses (for example `headers`) makes that site return a 500 error until it is back on.

## Ports and MySQL options

The **Ports** page sets the Apache (http), Apache SSL (https) and MySQL ports, with buttons for the standard
ports and for finding free ports. The **MySQL** page changes the `root` password, allows network access,
sets the MySQL error log file, and chooses whether MySQL starts with the other services. Settings live in
`~/devhost/settings.json` (readable only by you, since it holds the database password).

```sh
devhost ports                          # show; add --http 8080 --https 8443 --mysql 3307 to change
devhost ports --defaults               # 80, 443 and 3306
devhost ports --detect                 # use ports that are free right now
devhost mysql password                 # change the root password (asks for it)
devhost mysql network on|off           # other computers, or only this Mac
devhost mysql log ~/Sites/mysql.log    # or --reset
devhost mysql enable on|off            # start MySQL with the services
```

Changing ports restarts running services. If another program holds a new port nothing changes. Network
access is refused while the password is still the default. Each site keeps its own copy of the password in
`wp-config.php`, so update it there after changing it.

## Moving from MAMP Pro

```sh
devhost import-mamp            # preview: lists every MAMP Pro host
devhost import-mamp --apply    # adds them to DevHost (nothing is started or changed in MAMP)
devhost up
```
Domains, folders and PHP versions are copied. WordPress sites keep the database name from their
`wp-config.php`. Databases are not copied automatically (see the app's Import/Export buttons).
