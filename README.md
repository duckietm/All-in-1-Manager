# All-in-1 Manager

A desktop installer, written in Rust, that sets up a **full hotel server** on an **Ubuntu Server or Debian**
machine over SSH. Its home is <https://github.com/Octane-Emulator/All-in-1-Manager>: the
[releases](https://github.com/Octane-Emulator/All-in-1-Manager/releases) to download, and the
[issues](https://github.com/Octane-Emulator/All-in-1-Manager/issues) to report a problem.
The window's footer shows the same on every page: **All-in-1 Manager <version>**, **GitHub**, **Releases** and
**Report a problem**. They stay visible and clickable while a pop-up covers the window (the login, a question, the
update, the migration, an editor); the About page has them too.

| Component | Repository |
|-----------|------------|
| Octane-Emulator (Rust game server + MariaDB) | <https://github.com/Octane-Emulator/Octane-Emulator> |
| Octane (browser client) | <https://github.com/Octane-Emulator/Octane-UI> |
| Octane Renderer | <https://github.com/Octane-Emulator/Octane-Renderer> |
| AtomCMS (addon, optional) | <https://github.com/ObjectRetros/atomcms> |

The GUI looks like a Habbo hotel: hotel-blue sidebar, the yellow of the hotel logo, green "go" buttons, panels with a
dark edge and a hard shadow like the hotel's windows, a hotel view on the dashboard (blue sky with outlined clouds by day, stars at night, and a hotel
scene), Ubuntu for text (as habbo.com and the client use) and Pixelify Sans for titles in the spirit of
the hotel's pixel font. Both fonts are free (Ubuntu Font Licence, SIL Open Font License) and ship in
`source/crates/app/assets/fonts` with their licences. The whole hotel view is drawn by the installer itself (sky, clouds,
stars and an isometric hotel), so no picture of the game is shipped. The layout (sidebar, cards, status pill, console
log) comes from the [All-in-1 Converter](https://github.com/duckietm/all-in-1-converter).

The window speaks **English, Italiano, Français, Deutsch, Nederlands, Español, Português, Türkçe and Suomi**
(the **flag at the top right**, next to the day / night switch, or **Settings → Language**; the first start follows
the system language). A choice applies at once and is remembered. The logs of the steps stay in English: they
are what the server prints, and what you paste into a question.

> This is the Rust version of the installer (2.x). It grew out of the C# installer 1.0.x, which it replaced command
> for command, as one program without .NET: one `.exe` for Windows and one file for Linux. `configuration/`
> (settings, SSH keys, database passwords) and the encrypted settings backups are the same files, so a configuration
> from the C# installer keeps working. The commands themselves have moved on since; what the installer sends today is
> held byte for byte by [the golden files](#the-golden-files).

**Settings → Look** switches between this **Hotel** look and the **Professional** look of the All-in-1 Converter
(indigo, soft cards). It is stored in `configuration/settings.json` and applies at the next start; **Restart
now** starts the installer again right away (it waits while a step runs). Both looks come in day and night: the
switch at the top right (a sun with a cloud, or a moon with stars) changes it at once, and **Settings → Day or night**
also has **Follow the system**, the default.

![Dashboard](public/docs/screenshots/dashboard.png)

| Professional look | Dark |
|---|---|
| ![Professional look](public/docs/screenshots/professional.png) | ![Dark](public/docs/screenshots/dashboard-dark.png) |

Under that card the dashboard shows this program's own version (**All-in-1 Manager 2.0.41**), with **UP TO DATE** or
**VERSION x AVAILABLE** and a link to the download page once the startup check has asked GitHub
(`Octane-Emulator/All-in-1-Manager`); without an answer it shows only the version.

Once you are logged in, the dashboard's **Full server installation** card shows what is on the server: per component
the build version (the emulator's JAR, Octane's and the renderer's `package.json`), the branch, commit and date of
its clone, and whether GitHub has something new. That comes from the same `git fetch` as **Tools → Check for
updates** (right after logging in, and again after every update; **Check again** fetches once more), counted
against the branches chosen in **Settings → Repository branches**. A component that is behind gets
**N NEW COMMITS** and an **Update** button, which opens Tools and runs that update (Update emulator, Update Octane UI,
Update AtomCMS or Update Octane CMS) with its question and progress there. Octane and Octane-Renderer are updated and built together,
so both rows run Update Octane UI. AtomCMS and Octane CMS get a row of their own once they are installed.

The last row, **Operating system**, shows the server's distribution and kernel and whether its packages are up to date:
**UP TO DATE**, or **N UPDATES (M SECURITY)** with an **Update** button that runs **Tools → Update system** (hover the
chip for the package list, security ones first). **REBOOT NEEDED** shows when `/var/run/reboot-required` exists,
with the packages that asked for it. The check is a simulation (`apt-get -s dist-upgrade`, what Update system would
install) that runs together with the git check; it refreshes the package lists first when they are older than 6 hours,
and skips that when apt is busy (unattended-upgrades). Nothing is installed. A server without apt shows **NOT CHECKED**.

**Refresh client cache** (on the same card) sets `gamedata.version` in Octane's configuration (`config/server.jsonc`)
to the current Unix time. Octane asks for the gamedata (FurnitureData, texts, figure map ...) with that version and
`cache: 'no-cache'`, so a browser keeps its copy and gets a quick "not modified" while nothing changed; a new version
makes every client load the gamedata again at its next start. The tool does this by itself after the steps that change
gamedata or the client: Deploy assets, the Octane UI step, **Update Octane UI**, **Update emulator** (new images from its
`Assets/`), the default catalogue, Import custom furniture, Fix offer IDs and Furniture language. The value is written
in `public/configuration` (a new build keeps it) and in `dist/configuration` (what the hotel serves, live at once), in
the file that has the key, else next to `socket.url`; its comments and layout stay.

## At a glance

- **One program, nothing to install**: one `.exe` for Windows and one file for Linux, with fonts, translations and
  the client images inside. It updates itself when a new release is out.
- **The whole server in one wizard**: SSH key, NGINX, PHP 8.5, MariaDB 12.3, Node.js, the Octane clones,
  Octane-Emulator as a service (its release, or the dev branch built on the server), Traefik with Let's Encrypt (and Cloudflare), the Octane client, hardening and SSH keys
  only. Every step says what it will do first, and can be run again.
- **Addons**: AtomCMS, Octane CMS or your own CMS, Gitea, Fail2Ban, CrowdSec, the default catalogue and a SQL Editor over the SSH
  tunnel.
- **Assets** (its own section in the sidebar): Habbo assets (Habbo's own furniture, clothes, effects, badges and
  game data as .hab and JSON), Nitro retro (a retro's custom furniture and clothes), Asset tools (decompile and
  compile .hab, SWF / NITRO to HAB), Deploy Assets and an Asset Explorer.
- **Housekeeping**: the hotel's staff panel outside the hotel: dashboard, who is online, rooms, hotel alerts,
  maintenance and lockdown, word filter, permissions, bans, support tickets and the soundboard, next to **Players**
  (kick, trade lock, password reset, temporary rank, furni, Habbo Club, notes, clones and sanctions).
- **Running the hotel**: restarts, updates of the emulator, Octane, AtomCMS and the containers, database backup and
  import (also PlusEMU), live server status, the emulator's wired CPU, an SSH terminal in the window, a **Health
  check** with a fix for each problem, and a **History** of every run with its log.
- **Safe to try**: `--dry-run` shows every command a step would send, without a server. The commands are the C#
  installer's own, checked byte for byte.

## Quick start

1. Download `all-in-1-manager-windows-x64.exe`, `all-in-1-manager-linux-x64` or, for a Mac,
   `all-in-1-manager-macos.zip` from the [releases](https://github.com/Octane-Emulator/All-in-1-Manager/releases) and start
   it (on Linux: `chmod +x` first; on a Mac see [macOS](#macos) the first time).
2. Log in to your server: its address, `root` (or a user with sudo) and the password or an SSH key.
   The login remembers the last server and the user of each server. With a password, **Remember the password on
   this computer** fills it in next time: it is kept encrypted (AES-256-GCM, with a random key next to it) in the
   configuration folder, readable by your account only; untick it and log in to forget it. SSH key logins never store
   a password.
3. **Install New Server** and follow the steps. Each one explains what it does; **Skip** leaves it out.
4. Optional: a CMS, Gitea, Fail2Ban, CrowdSec or the default catalogue under **Addons**, then **Habbo assets** and
   **Deploy Assets** (sidebar → ASSETS) for the game's files.
5. Afterwards **Tools** runs the hotel: **Health check** first when something seems wrong.

To look around first: `all-in-1-manager --dry-run` logs in to nothing and only shows the commands.

**Does not open (a Windows VM)?** On Windows the window is drawn with DirectX 12 (wgpu), which works without a GPU
too (VMware SVGA 3D, Hyper-V, Microsoft's software renderer). If that fails, the installer starts itself again with
OpenGL; if neither works it says so in a message box, and the reason is in `configuration/start-error.log` next to the
program. Choose one by hand with `--renderer=wgpu` or `--renderer=glow`.

### macOS

`all-in-1-manager-macos.zip` holds **All-in-1 Manager.app**, one app for Apple silicon (M1 and newer) and Intel
Macs, macOS 11 or newer. Unzip it (double-click) and drag the app to **Applications**. It is signed ad hoc, not by
an Apple developer account, so the first start is blocked with *"All-in-1 Manager" cannot be opened* (or *Apple
could not verify ...*):

- **macOS 15 and newer**: click **Done**, open **System Settings → Privacy & Security**, scroll down to *"All-in-1
  Manager" was blocked* and click **Open Anyway**, then confirm with your password.
- **macOS 14 and older**: right-click (Control-click) the app → **Open** → **Open**.
- Or in Terminal: `xattr -dr com.apple.quarantine "/Applications/All-in-1 Manager.app"`.

macOS remembers the choice: later starts and the program's own updates open straight away. The window is drawn with
Metal (`--renderer=glow` for OpenGL). The configuration folder and the default `Habbo_Assets` folder are in
`~/Library/Application Support/All-in-1 Manager/` (Finder: **Go → Go to Folder...**), not inside the app, so
replacing the app keeps them; **Settings** can put `Habbo_Assets` anywhere else.

## Contents

- [Requirements](#requirements)
- [Install New Server, step by step](#install-new-server-step-by-step)
- [Addons](#addons): [CMS](#cms), [Gitea](#gitea), [Fail2Ban](#fail2ban), [CrowdSec](#crowdsec),
  [Habbo assets](#habbo-assets), [Nitro retro](#nitro-retro-custom-assets), [Asset tools](#asset-tools), [Deploy Assets](#deploy-assets), [Asset Explorer](#asset-explorer), [SQL Editor](#sql-editor)
- [Catalogue ripper](#catalogue-ripper) · [Room ripper](#room-ripper)
- [Settings](#settings) · [Debug](#debug) · [Tools](#tools) · [Health check and History](#health-check-and-history)
- [macOS](#macos) · [Updating the installer itself](#updating-the-installer-itself) · [Building](#building) ·
  [Project layout](#project-layout) · [Credits](#credits)

## Requirements

**On your computer** (Windows 10/11 x64, Linux x64 or macOS 11+ on Apple silicon or Intel): nothing. The installer
is one file (on a Mac one app), with everything it needs inside (fonts, the client images for Deploy Assets).
Download `all-in-1-manager-windows-x64.exe`, `all-in-1-manager-linux-x64` or `all-in-1-manager-macos.zip` from the
[releases](https://github.com/Octane-Emulator/All-in-1-Manager/releases), or [build it](#building). On Linux it needs a
desktop (X11 or Wayland) and OpenGL. On a Mac see [macOS](#macos) for the first start.

**The server**: a fresh Ubuntu Server (22.04 or newer) or Debian (12 or newer) machine you can reach over SSH as
root or as a user with sudo rights. Everything else (NGINX, PHP, MariaDB, Java, Node.js, Docker ...) is installed
by the wizard.

## Install New Server, step by step

**Skip what is installed** (next to the buttons, on by default): every step first looks at the server. A step that is
installed already is skipped by itself, and the wizard stops at each step that is missing, so after deleting a part
(such as `/var/www/Octane-UI`, `/var/www/Octane-Renderer`, the Polaris clone in `/var/www/emulator`, or `/opt/traefik`) a
run of Install New Server only stops at what has to come back. You still press its install button (its settings are
shown first); after a step that ran well the next one opens. Without the box, every step waits for **Skip** or
install. Octane is only rebuilt when something it is built from changed: Octane, Octane-Renderer (their commits and
local changes), the configuration, `package.json`, Node.js or the client path, or when `dist/` is gone.

### Logging in (before the steps)

When the program starts, it asks for the server first. **One login is used for everything**: Install New Server,
the addons and the tools. It stays open until you close the program or the server drops the connection.

1. **Server IP / hostname**: e.g. `192.168.1.10` or `hotel.example.com`. Add `:2222` for a different SSH port
   (`[::1]:2222` for IPv6).
2. **User**: `root`, or a user with sudo rights.
3. **Log in with**:
   - **Password**: also used for sudo when the account is not root, or
   - **SSH key**: a private key from `configuration/keys` (the default key from Settings, or else one in a folder
     named after the server, is selected), **Browse** for another file, or **Import key ...**: copies your private
     key (OpenSSH, PEM or PuTTY `.ppk`) to `configuration/keys/<server>/` with its public key next to it. Without any
     key in the configuration, the login says so and Import key is the highlighted button. The key and its password
     are checked on this computer before connecting; the key never leaves it. The user of a cloud image (`ubuntu`,
     `debian` ...) needs sudo without a password.

With your servers and a default key in **Settings**, the default server is filled in and the others are in the
server list to choose from (or type another one). **Not now** opens the program without a server:
the pages that need one show a **Log in** button, and so does the status at the top right (**Not connected · Log in**).
**Disconnect** (next to the status at the top right) closes the login, for example to log in to another server; it
waits while a step or tool is running.

![Login](public/docs/screenshots/login.png)

Logging in:

- logs in over SSH (password, keyboard-interactive / PAM, or the SSH key),
- reads `/etc/os-release` and refuses anything that is not Ubuntu or Debian,
- reads the processor's flags (`uname -m`, `/proc/cpuinfo`, no root needed) and warns, without stopping, when an x86-64
  server lacks x86-64-v2. What breaks there is the Octane CMS build: Node.js only has WebAssembly SIMD with SSSE3 and
  SSE4.1, and without them `npm run build` stops with `Wasm SIMD unsupported`. The emulator, the Octane client, the
  AtomCMS theme and the database run fine. A VPS that shows its virtual CPU as a generic model ("Common KVM processor",
  kvm64, qemu64) has this; the host can set the CPU type to `host`. The Octane CMS step checks it too, before `npm
  install`, and stops with that advice instead of failing halfway,
- switches to root when the user is not root:
  - passwordless sudo (`NOPASSWD`) is detected and used,
  - otherwise the password is sent to `sudo -S` over **stdin**, so it never shows up in `ps`,
  - a user that is not in the `sudo` group gets a clear error with the fix
    (`usermod -aG sudo <user>`),
- confirms root access by running `id -un` as root.

A failed login shows the reason in the login window, which stays open to try again. When the server drops the
connection (a reboot, a network problem), the installer notices within a few seconds and opens the login again,
filled in with the same server, user and key (never the passwords), as soon as no step is running.

Pages leave with **Back**, which returns to the dashboard and keeps the login open; a wizard continues where it was
the next time you open it. Logging in again (after a lost connection) starts the wizards over.

Every step uses `Server::run_as_root` (`source/crates/remote/src/server.rs`), which always runs as root: directly when logged in as root,
or through sudo. Files copied over SFTP into folders only root can open (the database backups) go through a private
staging folder in `/tmp` when the login is not root.

### Step 1 – SSH key for root

**Install New Server** starts with the SSH key step, which puts a key in `/root/.ssh/authorized_keys`, so the next
login can be root with that key. Choose one:

- **Generate a new key pair**: Ed25519 (recommended) or RSA 4096, in the standard OpenSSH format
  (works with `ssh`, the installer itself, and PuTTYgen via *Conversions → Import key*). You must set a
  **key password** (at least 8 characters, typed twice). The private key is encrypted with it exactly
  like `ssh-keygen -N` does (aes256-ctr, bcrypt KDF with 16 rounds). The password is never stored and
  is cleared from the form after each run. The keys are saved in the **configuration directory** on
  this computer *before* anything changes on the server: `id_ed25519` (OpenSSH), `id_ed25519.pub`, and
  `id_ed25519.ppk`, the same key for PuTTY tools (plink in HeidiSQL, Pageant, WinSCP), encrypted with the same
  password. It is PPK version 2 (aes256-cbc, HMAC-SHA-1), which every PuTTY since 0.52 loads; version 3 would need
  Argon2. A key made before the `.ppk` existed can be converted with PuTTYgen (*Conversions → Import key*, then
  *Save private key*).
- **Use my own public key**: paste it or load a `.pub` file. The OpenSSH one-line format and the
  PuTTYgen `---- BEGIN SSH2 PUBLIC KEY ----` format both work. A pasted private key is refused.
  A copy of the public key is kept in the configuration directory.

![SSH key options](public/docs/screenshots/ssh-key-options.png)

If the server already has keys, the installer lists them (comment, type, fingerprint, and whether your
key is already one of them) and asks:

- **Clean all keys and place this one**: only the new key remains.
- **Add my key to it**: keeps the existing keys, so the server has several (no duplicates).
- **Abort installation**: changes nothing on the server. A key pair generated for this run is deleted again.

After an abort you choose **Abort** (leave the installation and go back to the dashboard; it starts over the next
time) or **Start over** (the SSH key step again). The login stays open either way.

Before every change, the old file is backed up on the server as
`/root/.ssh/authorized_keys.bak-<date>-<random>`. The installer writes `/root/.ssh` with mode 700
and `authorized_keys` with mode 600, both owned by root, and checks that the key ended up in the file.
For a generated key it then opens a second SSH session **as root with the new key** to prove it works.
If that fails, it reports why (for example `PermitRootLogin no` in sshd). The second session only
trusts the host key seen during the first login.

#### The configuration directory

`configuration/` is created next to the installer (falling back to
`%LOCALAPPDATA%\All-in-1 Manager\configuration` or `~/.local/share/All-in-1 Manager/configuration`
when that folder is read-only). The Mac app always uses `~/Library/Application Support/All-in-1 Manager/configuration`. Keys are stored per server:

```
configuration/
  keys/
    <server>/
      id_ed25519              private key, encrypted with your key password (owner-only on Linux/macOS)
      id_ed25519.pub          public key
      provided_ed25519.pub    copy of a public key you provided
  database/
    <server>/
      mariadb.txt             MariaDB root, cms and emulator passwords (owner-only)
```

Existing files are never overwritten: a second key gets a timestamp, e.g. `id_ed25519_20261024-101500`.
**Keep this folder safe: it holds private keys and database passwords.** It is in `.gitignore`.

Log in later with the generated key (ssh asks for the key password):

```bash
ssh -i "configuration/keys/<server>/id_ed25519" root@<server>
```

### Step 2 – NGINX mainline

After the SSH key, **Next: NGINX** installs the web server:

1. **Check the server**: distribution, any installed NGINX, and what listens on port 80. If another
   program (Apache, ...) holds port 80, it stops here and nothing is changed.
2. **Add the nginx.org mainline repository**: `https://nginx.org/packages/mainline/<ubuntu|debian>`.
   The downloaded signing key must contain nginx.org's published key `573BFD6B3D8FBC641079A6ABABF5BD827BD9BF62`,
   and any key outside nginx.org's known set is refused. The repository is pinned (priority 900), so
   apt always takes NGINX from nginx.org.
3. **Install NGINX mainline** and check that the installed version really comes from nginx.org.
4. **Debian layout**: `nginx-common` itself can't be installed, because nginx.org's package declares
   `Conflicts/Replaces: nginx-common`, and the old repository that combined both (Ondřej Surý's) no
   longer exists. So the installer creates the same layout: `/etc/nginx/sites-available`,
   `sites-enabled` (included from `nginx.conf`), `snippets` and `proxy_params`. The nginx.org default site
   moves to `sites-available/default` and is enabled. On a server without IPv6 the `[::]:80` listen is
   disabled, because otherwise NGINX would not start.
5. **Start and test**: `nginx -t`, enable and start at boot, open 80/443 when `ufw` is active, and require
   HTTP 200 from `http://127.0.0.1/`.

![NGINX](public/docs/screenshots/nginx-intro.png)

If Ubuntu/Debian's own NGINX is installed, you choose **Replace it with NGINX mainline** (`/etc/nginx` is
saved to `/root/nginx-backup-<date>.tar.gz`, the old packages are purged, and the configuration starts fresh)
or **Abort installation**. If nginx.org's NGINX is already there, the step upgrades it and keeps your
`nginx.conf` changes. Running the step again is safe.

Long commands stream their output live into the log (`Server::run_as_root_streaming`).
**Copy log** in the top right corner of the log puts it on the clipboard, so a failure can be pasted into a
message instead of screenshotted. Select lines first to copy only those; Ctrl+C does the same. The button is
on every log in the program: the install steps, the connect page and the Tools.

Before every `apt-get update` the installer checks the **server clock** against the `Date` header of
`deb.debian.org`. A clock that is more than 2 minutes off is corrected and automatic time sync (NTP) is switched
on, because apt refuses repository files that seem to come from the future
(`Release file ... is not valid yet`).

Every `apt-get` (and `dpkg -i`) also **waits while another apt runs**, instead of stopping with
`Could not get lock /var/lib/dpkg/lock-frontend`: on a fresh Ubuntu, `unattended-upgrades` installs updates for a
while after the first boot. The log says it is waiting (a line every minute); after 30 minutes the step stops and
asks to wait or reboot. The locks are read from `/proc/locks`, so a quiet server never waits.

### Step 3 – PHP 8.5 with PHP-FPM

After NGINX, **Next: PHP** installs:

```
php8.5-fpm php8.5 php8.5-common php8.5-mysql php8.5-xml php8.5-xmlrpc php8.5-curl php8.5-gd
php8.5-imagick php8.5-cli php8.5-mbstring php8.5-soap php8.5-zip php8.5-intl php8.5-bcmath unzip
```

PHP **8.5.12 or newer** is required because older releases have security problems. The installer refuses
to finish with an older version.

1. **Check the server**: installed PHP version, missing packages, other PHP versions (those are left alone).
2. **Add the repository** as in `packages.sury.org/php/README.txt`, which works for Debian (bookworm, trixie)
   and Ubuntu (jammy, noble, resolute). Before `dpkg -i`, the downloaded `debsuryorg-archive-keyring.deb`
   is unpacked and must hold Sury's key `15058500A0235D97F5D10063B188E2B695BD4743`. `php8.5*` is pinned to
   packages.sury.org, so an older distro 8.5 can never win.
3. **Install** the packages and require `PHP_VERSION` ≥ 8.5.12; `php` on the command line points to 8.5.
4. **Check** that all extensions load (`php8.5 -m`) and that `php-fpm8.5 -t` passes.
5. **Start PHP-FPM** at boot. When NGINX is installed: user `nginx` joins group `www-data` (owner of
   `/run/php/php8.5-fpm.sock`), `snippets/fastcgi-php.conf` is created (as in Debian's nginx-common), and a
   temporary site on `127.0.0.1:8085` must serve a PHP page through NGINX. The test site is removed afterwards.

![PHP](public/docs/screenshots/php-intro.png)

In an NGINX site:

```nginx
location ~ \.php$ {
    include snippets/fastcgi-php.conf;
    fastcgi_pass unix:/run/php/php8.5-fpm.sock;
}
```

### Step 4 – MariaDB 12.3

After PHP, **Next: MariaDB** installs the database:

1. **Check the server**: an installed MariaDB (Ubuntu/Debian's or another mariadb.org version) is upgraded
   after you agree, and **all databases are first saved to `/root/mariadb-backup-<date>.sql.gz`**. If MySQL
   is installed, the step stops: MariaDB can't be installed next to it.
2. **Add the repository** `https://dlm.mariadb.com/repo/mariadb-server/12.3/repo/<ubuntu|debian>` (Ubuntu
   22.04/24.04/26.04, Debian 11/12/13). The signing key from `mariadb.org/mariadb_release_signing_key.pgp`
   must be `177F4010FE56CA3336300305F1656F24C74CD1D8`; the repository is pinned.
3. **Install MariaDB 12.3** and check that the *running* server is 12.3. A server still running the replaced
   old program (when package scripts may not restart services) is shut down cleanly first. Then
   `mariadb-upgrade` runs.
4. **Secure it**, with the same answers as your `mariadb-secure-installation`: unix_socket switch **n**, change
   root password **n**, remove anonymous users **Y**, disallow remote root **n**, remove test database **Y**,
   reload privileges **Y**. Then `bind-address = 0.0.0.0` in `/etc/mysql/mariadb.conf.d/50-server.cnf` (a backup
   of the file is kept). Port 3306 is **never** opened in the firewall: connect through an SSH tunnel (see Harden).
   `root@localhost` keeps its socket login and also accepts the root password, because a tunnel arrives from
   127.0.0.1, which MariaDB counts as `localhost`.
5. **Create the users and database** with **generated passwords** (32 letters and digits):
   ```sql
   root@'%'  -- ALL PRIVILEGES ON *.* WITH GRANT OPTION
   cms@'%'   -- EXECUTE, SELECT, SHOW VIEW, ALTER, ALTER ROUTINE, CREATE, CREATE ROUTINE, CREATE TEMPORARY TABLES,
             -- CREATE VIEW, DELETE, DROP, EVENT, INDEX, INSERT, REFERENCES, TRIGGER, UPDATE, LOCK TABLES ON habbo.*
   CREATE SCHEMA habbo;
   ```
   `root@localhost` keeps its socket login (no password) for administering MariaDB on the server itself.
   The SQL goes to the server over stdin, so the passwords never appear in a command line (`ps`), and
   password hashes are masked in the log.
6. **Test the logins**: root with its password over the network address (that is `root@'%'`), root locally
   over the socket, and cms remotely, over 127.0.0.1 and over the socket, including creating a table in `habbo`.

![MariaDB](public/docs/screenshots/mariadb-intro.png)

The passwords are saved **before** anything changes on the server, in
`configuration/database/<server>/mariadb.txt` (owner-only):

```
host=192.168.0.155
port=3306
database=habbo
root_user=root
root_password=...
cms_user=cms
cms_password=...
```

Running the step again reuses these passwords. If the users exist on the server but there is no saved file
(e.g. from another PC), new passwords are set and saved. The step says so before you install.

### Step 5 – Node.js 26, Composer and Yarn

After MariaDB, **Next: Node.js** installs the build tools, following your commands:

1. **Check the server**: Composer needs PHP, so without PHP the step stops before changing anything.
2. **Add NodeSource** `https://deb.nodesource.com/node_26.x nodistro main` with the key in
   `/etc/apt/keyrings/nodesource.gpg`. The key must be `6F71F525282841EEDAF851B42F59B5F99B1BE0B4` (NSolid), and
   `nodejs` is pinned to NodeSource.
3. **Install Node.js 26** (`apt-get install nodejs`, which includes npm) and check the major version.
4. **Install Composer**: the latest stable `composer.phar` from `getcomposer.org/download`, checked against its
   published SHA-256, to `/usr/bin/composer`. Not `composer-setup.php`: it downloads the phar itself without a
   timeout and can hang forever on a broken IPv6 route. All installer downloads use curl with timeouts and retry
   over IPv4.
5. **Install Yarn**: `npm install -g corepack`, `corepack enable`, and Yarn stable as the default outside
   projects. Each project uses the Yarn in its `package.json` (Octane: `yarn@4.18.0`).
6. **Check the versions**: `node`, `npm`, `yarn` and `composer --version`.

![Node.js](public/docs/screenshots/node-intro.png)

The step uses and tests the tools it installs in `/usr/bin`, also when an older `node`, `npm` or `composer`
(e.g. a hand-installed one in `/usr/local/bin`) comes first in root's `PATH`. Those older copies are reported
as a warning with their paths, so typing `node` really runs Node.js 26 after you remove them; the installer
does not delete them itself.

### Steps 6–7 – Clone Octane and Octane-Renderer

| Step | Repository | Folder on the server |
|------|------------|----------------------|
| Octane | https://github.com/Octane-Emulator/Octane-UI | `/var/www/Octane-UI` |
| Renderer | https://github.com/Octane-Emulator/Octane-Renderer | `/var/www/Octane-Renderer` |

Each step clones the full history (so `git pull` can update it later) and installs git first when needed. The
log keeps only the readable progress lines.

Octane and the Renderer moved from `duckietm/Octane` and `duckietm/Octane-Renderer` to `Octane-Emulator/Octane-UI` and
`Octane-Emulator/Octane-Renderer`. A clone of the old address counts as the same repository: the next update (the
step again, **Update Octane UI**) points its `origin` at the new address first, and a branch saved in Settings under the
old name is kept. The old repositories called the branch `Dev`, the new ones `dev`: a clone on `Dev` switches to `dev`.
Their `main` ended in a merge commit the new `main` does not have (it changes no file); a clone there moves to the new
`main` (`git reset --hard`, the old commit kept as `refs/all-in-1/before-move`). That only happens when the clone's own
commits beyond the new branch change no file, or came from the old repository just now: a commit made on the server
stops the update with git's message, as before.

The client's folder is `/var/www/Octane-UI` (it was `/var/www/Octane`). A server that still has the old folder, an
Octane clone, and no new one gets it moved at the next login: the folder (and the development server's
`/var/www/develop/Octane`) is renamed, and the NGINX sites, systemd units, cron files, scripts in `/usr/local` and
`build.sh` that name the old path are changed with it, their old versions kept in `/root/octane-ui-move-<time>`.
NGINX is tested and reloaded (the site keeps running); when it does not accept the result, everything is put back.
A folder chosen by hand in **Settings → Server layout** is never moved, and a layout that still says `/var/www/Octane`
reads as `/var/www/Octane-UI`.

Every step has a **Branch** choice: **main** (stable, the version the hotel runs on) or **dev** (the newest
changes, not always stable). The choice is remembered per repository in `configuration/settings.json`, so the
next installation starts with it, and **Settings → Repository branches** sets the same thing for all three
without logging in to a server. The name is matched without case against the branches the repository really
has, because Octane and the Renderer write it as `Dev`. The emulator is no clone any more: the next step downloads
its release.

- **Folder missing or empty**: `git clone --branch <the branch you picked>`.
- **Folder already holds that repository** (`origin` matches, also as `git@github.com:...`): the step shows the
  branch, commit, locally changed files and new commits, and offers **Skip** or **Update (git pull)**. The update
  is `git pull --ff-only`, and it is refused when files tracked by git were changed, so local work is never lost.
  Is the clone on another branch than the one you picked? Then the step says so and switches to it
  (`git fetch` + `git checkout`) before pulling.
- **Folder holds something else** (other files, or a clone of another repository): **Move it aside and clone**
  renames it to `<folder>.bak-<date>` (nothing is deleted), or **Abort installation**.

![Clone](public/docs/screenshots/clone-intro.png)

### Step 8 – Install and run Octane-Emulator

The hotel runs on [Octane-Emulator](https://github.com/Octane-Emulator/Octane-Emulator), the Rust rewrite of Polaris: the
same protocol and the **same database**, so a hotel's tables, users, rooms and CMS stay as they are. **Next: Emulator**
puts it in `/var/www/emulator/Emulator` and runs it as a service. On the intro page you choose:

- **Where the emulator comes from**:
  - **The newest release (recommended)**: `octane-emulator-linux-x64` from the repository's newest
    [release](https://github.com/Octane-Emulator/Octane-Emulator/releases), checked against its `.sha256`, with the
    release's `config.example.ini`. Nothing is compiled on the server.
  - **The dev branch, built on the server**: the `dev` branch is cloned to `/var/www/emulator-source` and built with
    `cargo build --release` (Rust from rustup in `/opt/rust`, plus `build-essential` and `pkg-config`; the first build
    takes 10 minutes or more). The build needs a few GB of memory: a server with less than 6 GB of RAM and swap
    together gets a swap file `/swapfile-all-in-1` for the difference (when the disk has room; kept, and switched on
    at boot through `/etc/fstab`, so later builds have it too) and builds with fewer jobs at a time. A server that
    allows no swap (some containers) builds without it and may run out of memory.
    The step names what runs as "the dev build of `abc1234` (date · title)": the commit it was built from, kept in
    `octane-emulator.source`, with that commit's date and title from the source folder. The dashboard's emulator row
    shows the same: `dev @ abc1234 · date`, with the title when you hover it (without that commit in the source folder,
    the date the program was built). **Server status** shows it as well: Version `dev build`, the commit, and that date,
    whose tip says which of the two it is. On **Tools**, after **Check for updates**, the Update emulator tile reads
    `dev build abc1234 of 2026-12-01 10:20, 2 new commit(s)`, and the line under the tiles `since abc1234 of …`.

  The choice is the same as **Settings → Repository branches → Octane-Emulator**: **main** takes the release, **dev**
  builds on the server. **Tools → Update emulator** follows it.
- **Timezone** (`timezone` in `db.params`, read by the manager's own tools and the CMS), as before.
- **Websocket whitelist** (`ws.whitelist` in `emulator_settings`): hosts the client may connect from.

What it does:

1. **Account**: system user `emulator` (no login shell), member of `www-data`. It owns `/var/www/emulator` and the log
   folder `/var/log/emu` (`2750 emulator:www-data`).
2. **The program**: `Emulator/octane-emulator`, and `Emulator/octane-emulator.source` saying where it came from
   (`release v1.05` or `dev <commit>`). Nothing is downloaded or built when that version is there already.
3. **Database account, config.ini, service**:
   - MariaDB account `emulator@localhost` with `ALL PRIVILEGES ON habbo.*` and a generated password, saved as
     `emulator_user` / `emulator_password` in `configuration/database/<server>/mariadb.txt` (sent over stdin).
   - `Emulator/config.ini` (`640 emulator:www-data`) from `config.example.ini`, with the database filled in:
     `db.hostname=127.0.0.1`, `db.port=3306`, `db.database=habbo`, `db.username` and `db.password` of the emulator
     account, and **`db.ssl.mode=disable`** (the database is on the same machine). Generated secrets for
     `nitro.secure.master_key`, `login.remember.jwt.secret` and `rcon.secret` (what every RCON request has to come
     with; Octane CMS gets the same as `RCON_SECRET`, also when it was set up before, and the manager's own RCON
     requests send it). With Atom CMS on the server no `rcon.secret` is made: its RCON service sends none, so the
     emulator would refuse it; RCON stays reachable from 127.0.0.1 only. Its step warns when the emulator has one. The example's commented-out lines (`#db.ssl.mode=auto`)
     are replaced where they are. On a re-run only the database settings change; the rest of your `config.ini` stays
     (with a `.bak-<date>` copy).
   - `mariadb-dump` (`mariadb-client`): the emulator copies the database with it before it migrates it.
   - Start script `Emulator/emulator`: runs `octane-emulator`, logs to `/var/log/emu/emulator.log`, keeps the previous
     log as `emulator.log.<time>` (30 days).
   - `/etc/systemd/system/emulator.service`: `User=emulator`, `SupplementaryGroups=www-data`, after and requiring
     `mariadb.service`, `Restart=on-failure`, enabled at boot.
4. **Start**: on its first start the emulator copies the database to `Emulator/backups/database`, then brings it up to
   date with the same migrations as Polaris (a new, empty database gets all its tables). Then `ws.whitelist` is set in
   `emulator_settings`, and it restarts when that changed. It waits for `the hotel is open` (30 minutes at most) and
   checks that the websocket port (`ws.port`, 2096) listens.

```sh
systemctl status emulator          # running?
systemctl restart emulator         # after changing config.ini
tail -f /var/log/emu/emulator.log  # follow the log
```

#### Migrating from Polaris

A server that still runs Polaris (its start script runs a `*-jar-with-dependencies.jar`) is found as soon as you log in:
a window **Migrate the emulator** opens, and the rest of the program waits until the migration has been done (or you
disconnect). Choose the release or the dev branch, then **Migrate emulator**:

1. Polaris is stopped. Its start script, `emulator.service` and `config.ini` are kept as `emulator.polaris`,
   `emulator.service.polaris` and `config.ini.polaris` in `/var/www/emulator/Emulator`; the jar stays in `target/`.
2. Octane-Emulator is installed and configured as above. The `config.ini` keeps its settings; the database ones are
   set from the saved passwords (without them, from a server set up elsewhere, they stay as they are and only empty
   ones are filled), with `db.ssl.mode=disable`.
3. It starts: it copies the database, brings it up to date and opens the hotel. The whitelist the hotel had stays.

The database and the CMS are not touched otherwise. The Emulator step of **Install New Server** does the same when it
finds Polaris. To go back by hand: `systemctl stop emulator`, put the `*.polaris` files back, `systemctl daemon-reload`
and start it (the database has been migrated by then: restore the copy in `backups/database` if Polaris refuses it).
The **Development server** addon needs the migration too: it runs Octane-Emulator as well.

### Step 9 – Web access: Docker and Traefik

The step asks three questions:

1. **Do you use Cloudflare?** yes / no
2. **http or https?**
3. **The hotel's address**: a domain name (`example.com`) or an IP address. Typing `https://example.com/`
   also works: the scheme is taken from it.

https and Cloudflare need a domain name (Let's Encrypt gives no certificates for IP addresses).

What it sets up, for example for `https://example.com`:

```
https://example.com/...      Traefik (80/443) -> NGINX      http://127.0.0.1:85
https://example.com/ws       Traefik          -> Polaris    http://127.0.0.1:2096  (game websocket)
https://example.com/api/...  Traefik          -> Polaris    http://127.0.0.1:2096  (login, CMS API ...)
```

1. **Docker Engine** as on [docs.docker.com/engine/install/ubuntu](https://docs.docker.com/engine/install/ubuntu/)
   (and `/debian`): conflicting packages (`docker.io`, `podman-docker`, `containerd`, `runc` ...) are removed after
   you agree, the key `9DC858229FC7DD38854AE2D88D81803C0EBFCD88` is checked, `docker.sources` is added, and
   `docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin` are installed.
2. **NGINX** gets the site `/etc/nginx/sites-available/hotel` (`source/crates/remote/src/hotel_site.rs`; the Octane UI step writes the same
   file with its own root), modelled on a production Octane site:
   - `listen 127.0.0.1:85` only (so it is reachable through Traefik only), `server_name` with and without `www.`,
     `real_ip` from Traefik, `server_tokens off`, `autoindex off`, security headers (`X-Content-Type-Options`,
     `Referrer-Policy`, `Permissions-Policy`, and HSTS with https), logs in `/var/log/nginx/hotel/`;
   - `/configuration/` and `/.vite/manifest.json` never cached, hashed build files in `assets/` cached for a year;
   - `/gamedata/` from `/var/www/gamedata` (camera photos in `/gamedata/camera/`) and `/custom/` from
     `/var/www/gamedata/custom`, with CORS (and `OPTIONS` preflight) only for the hotel's own origin
     (`map $http_origin`), and images / `.nitro` / `.hab` cached for 30 days. `nginx` is added to the `www-data`
     group, so it can read the photos the emulator writes (mode 640, group `www-data`).

   The default site is disabled; another site that still listens on 80/443 stops the step with its file name.
3. **Traefik v3** in Docker (`/opt/traefik`): `compose.yaml` (host network, `restart: unless-stopped`),
   `traefik.yml`, `dynamic/hotel.yml` (the routes above) and `hotel.env` (your answers). With https, http
   redirects to https and the Let's Encrypt certificate (HTTP challenge) is renewed automatically. With
   Cloudflare, `X-Forwarded-For` is only trusted from Cloudflare's published IP ranges; without it, Traefik
   writes the header itself, so it cannot be faked. Ports 80 and 443 are opened in ufw when it is active.

   **www**: a hotel on a domain of its own also answers on its second name, `example.com` on `www.example.com`
   and `www.example.com` on `example.com` (also for two-part endings such as `example.co.uk`). A subdomain
   (`test.example.com`), `localhost` and an IP address are the only name. The second name **redirects** (301) to
   the address you entered, keeping the path, so cookies, Polaris' websocket whitelist and the CMS' own URL keep
   one name; it has a router and certificate of its own in `dynamic/hotel-www.yml`, so it can never cost the
   address its certificate. That file is only written when the second name has a DNS record that points where the
   address points (any record with Cloudflare); otherwise the log says which record to add (an A record, or a
   CNAME to the address for `www`), and running the step again adds the redirect.
4. **Polaris**: the address is added to `ws.whitelist` (websocket origins and CORS for `/api`), and
   `ws.ip.header = X-Forwarded-For`, so bans and rate limits see the visitor's IP; with Cloudflare also
   `ws.ip.header.trusted` = Cloudflare's ranges (see **The players' real IP behind Cloudflare** below). The emulator
   restarts when that changed. With Cloudflare the weekly refresh of Cloudflare's ranges is set up too.
5. **Test** on the server through Traefik: the site, `/api/health` and a websocket upgrade on `/ws` (101), and
   with https it waits up to 2 minutes for the certificate. Without a certificate the step ends with a warning
   that shows Let's Encrypt's error (usually: the domain does not point to this server yet, or port 80 is closed).

![Web access](public/docs/screenshots/web-access-intro.png)

With Cloudflare: keep the DNS record **proxied** (orange cloud) and set SSL/TLS to **Full (strict)** for https.

```sh
cd /opt/traefik && docker compose logs -f traefik        # Traefik log (certificates, routing errors)
cd /opt/traefik && docker compose pull && docker compose up -d   # update Traefik
```

### Step 10 – Octane client

Uses the address from the web access step; nothing to fill in. For `https://example.com`:

1. `yarn install` in `/var/www/Octane-Renderer`, then in `/var/www/Octane-UI` (Node.js 26 and Yarn 4 from `/usr/bin`).
2. In `/var/www/Octane-UI/public/configuration`, `client-mode`, `hotlooks`, `infostand_backgrounds`, `news`,
   `renderer-config` and `ui-config` `.json` are created from the `.example` files (existing files are kept), and
   the URL keys are set (an existing file that changes is saved as `.bak-<time>` first).
   `renderer-config`, `ui-config` and `client-mode` **follow their `.example`** on every run (also after
   **Update Octane UI** pulls a newer one): a key the `.example` has and the `.json` lacks is added with the example's
   value, also inside nested settings, and the keys are put in the example's order; keys only your `.json` has stay,
   after them. A value already in the `.json` is never changed (lists neither) apart from the URL keys below. The
   data files (`news`, `hotlooks`, `infostand_backgrounds`) are left as they are.

   | File | Keys |
   |---|---|
   | `renderer-config.json` | `socket.url` = `wss://example.com/ws` (`ws://` with http), `api.url` = `https://example.com`, `asset.url` = `https://example.com/gamedata`, `image.library.url` = `…/gamedata/c_images/`, `hof.furni.url`, `furni.asset.icon.url` = `…/gamedata/icons/…`, `badge.asset.group.url` = `…/gamedata/c_images/groupbadge/badge/%badgedata%`, `badge.asset.grouparts.url` = `…/gamedata/c_images/groupbadge/badgeparts/badgepart_%part%.png`, `group.badge.url` = `%imagerdata%`, `habbicons.asset.root` = `/habbicons` (`/client/habbicons` with AtomCMS: the icons are in Octane's own build) |
   | `ui-config.json` | `camera.url` = `https://example.com/gamedata/camera`, `thumbnails.url` = `…/gamedata/camera/thumb/%thumbnail%.png`, `camera.render.mode` = `upload` |
   | `client-mode.json` | `apiBaseUrl` = `https://example.com`, `plainConfigBaseUrl` = `…/configuration/`, `plainGamedataBaseUrl` = `…/gamedata/` |

   A new file also gets `timezone.settings` from the emulator's
   timezone, and in `client-mode.json` obfuscation, secure assets and secure API off.

   **Newer Octane (`config.jsonc` + `config/`).** An Octane that ships `config.example.jsonc` no longer reads
   `renderer-config.json` and `ui-config.json`: `config.jsonc` lists `config/server.jsonc`, `config/hotel.jsonc`,
   `config/features.jsonc` and `config/data.jsonc`, loaded in that order (a key in a later file wins). The step (and
   **Update Octane UI**) then:
   - **moves an existing hotel over** once, with Octane's own `yarn config:split` (`scripts/config-split.mjs`): every
     key the hotel set goes to its section, old key names are renamed, keys no code reads go to the last section of
     `config/hotel.jsonc`. A new hotel gets `config.example.jsonc` and `config.example/` copied instead;
   - checks that every file `config.jsonc` lists is there (a missing one is copied from `config.example/`; with no
     example the step stops, as the client would not load);
   - sets the URL keys of the table above in the file that holds each one (the last listed file that has it, else
     its section's file from `configuration-keys.json`), **in place**: comments, sections and layout stay. The keys
     this client does not read (`hof.furni.url`, `badge.asset.group.url`, `timezone.settings`) are left alone. A file
     that changes is saved as `.bak-<time>` first;
   - **follows Polaris' websocket encryption** (in `config/server.jsonc`): `crypto.ws.enabled` and
     `crypto.ws.signing.enabled` are set as `emulator_settings` has them (the client waits for an encrypted hello the
     server only sends when it has encryption on, so the two must match; signing is only on with encryption on), and
     `crypto.ws.signing.public_key` gets the emulator's `crypto.ws.signing.public_key`, so the client checks the signed
     hello against that key instead of fetching it from `login.server_key.endpoint`. Polaris makes the key pair the
     first time it is asked for it: while the setting is empty, the step asks the running emulator once
     (`/api/auth/server-key` on its websocket port) and reads it again. Without a key (the emulator stopped) the
     client's key is left as it is. Browsers only encrypt on an https page: with encryption on and the hotel on http
     the step warns. The Octane step of Install New Server first sets Polaris itself as **Settings → Game connection**
     has it (on by default): see there;
   - renames the old `renderer-config.json` and `ui-config.json` (also `.jsonc`), which no longer load, to
     `renderer-config.json.old` and `ui-config.json.old` as a backup (when a `.old` is already there:
     `.old-<time>`). This happens last, only when everything before it went well; the next build drops them from
     `dist/` too;
   - **moves the settings a newer Octane renamed**: Octane's `configuration-keys.json` says which name replaced
     which (`hc.disabled` became `hc.enabled`, `chat.styles.disabled` became `chat.styles.excluded` ...). Your value
     moves to the new name where it stands, with the example's comment, and a switch that changed sense is turned over
     with it, so the setting goes on meaning what you chose. This happens **before** the settings below are added:
     without it, the new name would come in with the example's default beside the older one, and the client, which
     reads the new name when both are there, would quietly drop your choice. Where you set both names and they say
     the same (`hc.disabled: false` next to `hc.enabled: true`), the older one, which the client no longer reads, is
     taken out. Three cases are reported instead of changed: both names set but saying different things (the new one
     is what the client uses; keep the one you mean and delete the other), a name that became one field of an object,
     and a switch whose value is not `true` or `false`;
   - **adds the settings a newer Octane brought**: every setting `config.example/<file>.jsonc` has and your
     `config/<file>.jsonc` lacks comes in with its comment and the example's value, right after the setting it follows in
     the example (your values, comments and own settings stay; the file is kept as `.bak-<time>`). A file
     `config.example.jsonc` lists that your `config.jsonc` lacks is added to it, and made from its example.
     **Tools → Sync Octane configuration** does this at any time with the newest examples of the branch;
   - prints Octane's `yarn config:sync` report (missing install addresses, keys set to the default anyway, old
     names, keys no code reads). It only reports; the full list: `cd /var/www/Octane-UI && yarn config:sync`.

   A hotel already on the new layout is only checked: a second run changes nothing. The test at the end of the step
   loads `config.jsonc` and each file it lists through the hotel's address and looks for `socket.url` in them.
3. **`/var/www/gamedata`**: every folder those URLs point to is created (`config`, `furniture`, `clothes`,
   `effect`, `pets`, `room`, `icons`, `c_images/album1584`, `c_images/catalogue`, … 26 in all), owned by
   `www-data` with the group sticky (`2775`). **The assets themselves are not copied**: put them there with the
   All-in-1 download tool. The emulator writes into it as well (custom badges into `c_images/album1584`,
   `users_custom_badge_settings.badge_path`; furni editor changes into `config/*.json`), so
   `/usr/local/sbin/gamedata-permissions` gives the `www-data` group read/write access with **default ACLs**: files
   copied in later as root or another user stay writable for the emulator and readable for NGINX. Run it again if
   an upload tool reset the permissions. `news/news.json` (the login screen's news, `login.news.url`) gets a "Welcome to <address>!"
   message when it does not exist yet; your own news is never overwritten.
4. `yarn build` (and `/var/www/Octane-UI/build.sh`, which runs both `yarn install`s and the build again: use it after
   changing the configuration or after a `git pull`).
5. The hotel site is written again with `root /var/www/Octane-UI/dist` (also when it came from an older version of
   the web access step), and the step checks through Traefik that
   `index.html` and `configuration/renderer-config.json` are served.

6. **Camera, badge imager and clothing**: in the emulator's `emulator_settings` (the emulator is stopped while they are
   written, then started again; nothing happens when they are already set; a row keeps its comment):

   | Key | Value |
   |---|---|
   | `camera.url` | `https://example.com/gamedata/camera/` |
   | `imager.location.output.camera` | `/var/www/gamedata/camera` |
   | `imager.location.output.thumbnail` | `/var/www/gamedata/camera/thumb/` |
   | `camera.render.mode` | `auto` |
   | `imager.location.output.badges` | `/var/www/gamedata/c_images/album1584/` |
   | `imager.location.badgeparts` | `/var/www/gamedata/c_images/groupbadge/badgeparts/` |
   | `items.figuredata.path` | `/var/www/gamedata/config/FigureData.json` |

   `items.figuredata.path` is where the emulator finds the client's FigureData.json: a set with sellable off there is
   free to wear, also when a clothing furni unlocks it. It follows **Settings → Server layout → Gamedata layout**
   (`figuredata`), so a hotel whose config lives elsewhere gets that file. An `http(s)://` address you set there
   yourself stays. **Tools → Update emulator** sets it too (the emulator reads it at the restart that follows).

   The folders (`camera`, `camera/thumb`, `c_images/album1584`, `c_images/groupbadge/badge` and `badgeparts`) are
   created for the `www-data` group.

```sh
nano /var/www/Octane-UI/public/configuration/ui-config.json   # e.g. hotel.name
/var/www/Octane-UI/build.sh                                   # rebuild dist/ with it
```

### Step 11 – Harden the server

Nothing to fill in.

1. **Polaris** (the emulator is stopped while they are written, then started again):
   `ws.whitelist` = only the hotel's address (`example.com`; Polaris drops `www.` itself), the old
   `websockets.whitelist` the same, and `ws.ip.header` = `X-Forwarded-For`.
   That header is right **with Cloudflare too**, with `ws.ip.header.trusted` = Cloudflare's ranges and the same
   ranges for NGINX (see **The players' real IP behind Cloudflare** below).

   **The players' real IP behind Cloudflare.** Cloudflare sends `X-Forwarded-For: <player>`; Traefik trusts that
   only from Cloudflare's ranges and appends the Cloudflare address it saw: `<player>, <Cloudflare>`. Polaris and
   NGINX read the header **from the right** and skip only the proxies they trust (a visitor can write anything on
   the left, so that is the only safe way), so both must trust Cloudflare's ranges, or every player shows up as a
   Cloudflare address (`logged in from IP 172.71.x.x using proxyserver 127.0.0.1`). The installer gives Polaris
   `ws.ip.header.trusted` = Cloudflare's ranges, and NGINX `/etc/nginx/hotel-real-ip.conf` (`set_real_ip_from`
   127.0.0.1 and Cloudflare's ranges, with `real_ip_header X-Forwarded-For` and `real_ip_recursive on` in the hotel
   site). `CF-Connecting-IP` is not used on purpose: Traefik passes it through unchanged, so anyone reaching the
   server without Cloudflare could write their own. Cloudflare changes its ranges now and then, so
   `/var/scripts/CF_Refresh.sh` runs every Sunday at 04:00 from `/etc/cron.d/cf-refresh` (output in
   `/var/log/cf-refresh.log`): it rewrites NGINX's list (a graceful reload), and Traefik's and Polaris' only when the
   ranges really changed (Traefik is restarted, the emulator stopped and started, because it writes its settings
   back when it stops). When the firewall lets only Cloudflare reach 80/443, it also makes those ufw rules equal to the
   current ranges (new ranges added, dropped ones removed), so a new Cloudflare range is not blocked. On an existing
   server, **Tools → Fix visitor IPs** does all of this at once; **Tools → Firewall rules → Sync Cloudflare IPs** does
   only the firewall part, without restarting anything.
2. **MariaDB over an SSH tunnel**: 3306 stays closed; HeidiSQL and the like use your SSH key. A tunnel arrives
   from 127.0.0.1, which MariaDB counts as `root@localhost` (socket login only), so that account also gets the
   saved root password (`IDENTIFIED VIA unix_socket OR mysql_native_password`). In HeidiSQL: network type
   **MariaDB or MySQL (SSH tunnel)**; on the *SSH tunnel* tab `plink.exe`, the server, port, user and the **`.ppk`**
   (plink only reads PuTTY keys; it cannot ask for the key password inside HeidiSQL, so load the `.ppk` in
   **Pageant** first, and log in once with PuTTY to accept the host key), SSH timeout about 10 seconds; on the
   *Settings* tab host `127.0.0.1`, user `root` or `cms` with the password from
   `configuration/database/<server>/mariadb.txt`.
3. **TCP stack** in `/etc/sysctl.conf` (a `.bak-<time>` copy first; existing lines for these keys are replaced) and
   applied right away: `net.ipv4.tcp_syncookies=1`, `net.ipv4.tcp_max_syn_backlog=2048`,
   `net.ipv4.tcp_synack_retries=3`.
   **AppArmor and `who`** (Ubuntu 26.04): its new profile for `who` may not read `/etc/passwd` and
   `/etc/nsswitch.conf`, so every `who` (Tools → Server status runs it for the logged-in users) adds
   `apparmor="DENIED" ... profile="who"` lines to the kernel log. The step adds `include <abstractions/nameservice>`
   to `/etc/apparmor.d/local/who` (the profile's own place for local additions; the shipped profile is not changed)
   and reloads the profile. A profile without that include, or one that does not load with it, is switched off
   instead (`/etc/apparmor.d/disable/who`); every other profile stays. Servers without that profile are not touched,
   and the step shows as not done on a server where `who` is still blocked, so running it again fixes an existing
   server.
4. **Firewall (ufw)**, from a clean rule set (ufw keeps the old rules as `/etc/ufw/*.rules.<date>`):
   ```
   ufw default deny incoming
   ufw default allow outgoing
   ufw limit <ssh port>/tcp comment 'Rate limit for openssh server'   # every port sshd uses + the one you are on
   ufw allow 80/tcp, 443/tcp                                          # or, with Cloudflare, only from its IP ranges
   ufw --force enable
   ```
   MariaDB (3306) and the emulator's websocket port (2096) stay closed: the game runs through Traefik on `/ws`. Traefik runs in Docker
   with the host network, so Docker publishes no ports past ufw. Without IPv6 only Cloudflare's IPv4 ranges are
   used. `/etc/ufw/all-in-1-hardened` marks the firewall as managed: the NGINX, MariaDB and Emulator steps then no
   longer open ports themselves. The Web access step does keep ports 80 and 443 in line with its Cloudflare choice:
   switching to Cloudflare later adds Cloudflare's ranges first and then removes the rules that let everyone in (also
   an `Nginx Full` profile), and switching back does the reverse; the websocket proxy's port 2096 rules and every other
   rule stay. The Harden step is not shown as done while 80/443 do not match that choice, or while 2096 is open to
   everyone, and the **Health check**'s Firewall line says so too.
   **Firewall log**: `ufw logging` is switched on (low) when it was off, and in `/etc/rsyslog.d/20-ufw.conf` the last
   line `#& stop` becomes `& stop` (added when missing), so the firewall's messages go only to `/var/log/ufw.log`
   instead of also filling `kern.log` and `syslog`; then rsyslog is restarted. Without rsyslog (Debian 12 keeps only
   the journal) the messages stay in the journal. **Debug → Firewall** shows the log live. A server hardened before
   this counts as not done yet, so the step offers **Apply again**.
5. **Log in again**: a new SSH login through the firewall proves you are not locked out (the current session stays
   open; if it fails, the step says so and `ufw disable` undoes it).

### Step 12 – SSH login: keys only (optional)

After Harden. You choose: **Keep password login** (changes nothing, or allows passwords again), or **Turn password
login off: only SSH keys can log in**. A warning says what that means: lose your key and the only way in is the
console of your hosting provider (KVM / VNC / rescue). You have to tick that you understand it. With keys only, the
step:

1. checks that one of your keys on this computer is in root's `authorized_keys` (the SSH key step puts it there),
2. logs in as root with the key in a separate session (the key password goes in the field): when that fails, nothing changes,
3. writes `/etc/ssh/sshd_config.d/00-all-in-1-keys-only.conf` (`PasswordAuthentication no`, `KbdInteractiveAuthentication no`,
   `PermitRootLogin prohibit-password`); it makes sure `sshd_config` includes `sshd_config.d`, checks with `sshd -t`, reloads sshd
   (open sessions stay connected) and checks the effective values with `sshd -T`,
4. logs in with the key again; when that fails, password login is put back automatically. A password login is tried
   as well, and should now be refused.

To allow passwords again: run the step with **Keep password login**, or delete that file on the server console and
reload ssh.

![SSH login step](public/docs/screenshots/ssh-login-step.png)

### Completed – upload the assets

After the last step (done or skipped) the wizard shows **Successfully completed** (or *Completed, with steps to look
at* when a step was skipped or failed), with what every step did, and then:

1. Download all assets with **Assets → Habbo assets** and send them with **Assets → Deploy Assets**.
2. Or upload them yourself with **WinSCP**: SFTP, the server and SSH port, user `root`, the `.ppk` key from the configuration
   folder (*Advanced… → SSH → Authentication*), into `/var/www/gamedata/`.
3. Where everything goes:

   | Folder in `/var/www/gamedata` | Contents |
   |---|---|
   | `config/` | FurnitureData.json, ProductData.json, FigureData.json, FigureMap.json, EffectMap.json, HabboAvatarActions.json, ExternalTexts.json, UITexts.jsonc |
   | `furniture/` | furniture bundles (&lt;name&gt;.hab) |
   | `clothes/` | clothing bundles (&lt;name&gt;.hab) |
   | `effect/` | avatar effect bundles (&lt;name&gt;.hab) |
   | `pets/` | pet bundles (&lt;name&gt;.hab) |
   | `bundled/generic/` | generic bundles (&lt;name&gt;.hab) |
   | `room/` | room bundles (room/&lt;name&gt;/&lt;name&gt;.json) |
   | `icons/` | furniture icons (&lt;name&gt;_icon.png) |
   | `images/` | loading_icon.png, clear_icon.png, big_arrow.png, reception/ (hotel view), wallet/ (currency icons) |
   | `sounds/` | sounds (&lt;sample&gt;.mp3, sound_machine_sample_&lt;n&gt;.mp3) |
   | `c_images/album1584/` | badges (&lt;code&gt;.gif); custom badges are added here by the emulator |
   | `c_images/catalogue/` | catalogue headers and icons |
   | `c_images/reception/` | login screen images |
   | `c_images/notifications/, Quests/, fx_icons/, habboway/, web_promo_small/, album1358/` | notification, achievement, effect and promo images |
   | `c_images/groupbadge/badgeparts/` | group badge parts (badgepart_&lt;part&gt;.png) |
   | `habbopages/` | the hotel's help/info pages |
   | `custom/` | your own extra files (served as /custom/) |
   | `news/news.json` | login screen news (the welcome message is already there) |
   | `camera/, c_images/groupbadge/badge/` | filled by the emulator: do not upload |

4. After uploading: `sudo /usr/local/sbin/gamedata-permissions` (write access for the emulator), open the hotel
   (**Open &lt;url&gt;** button), register the first account, log out and make it administrator:
   ``UPDATE users SET `rank` = 7 WHERE username = 'YourName';`` (HeidiSQL over the SSH tunnel).

### Running the installer again

Every install step first checks the server and shows what it found:

| Step | Counts as already installed when | Buttons |
|------|----------------------------------|---------|
| SSH key | a public key saved in `configuration/keys/<server>/` is in `/root/.ssh/authorized_keys` | **Skip (already installed)** · Install another key |
| NGINX | NGINX from nginx.org is installed and `nginx.conf` includes `sites-enabled` | **Skip (already installed)** · Reinstall / upgrade |
| PHP | all packages installed, PHP ≥ 8.5.12 and PHP-FPM running | **Skip (already installed)** · Reinstall / upgrade |
| MariaDB | 12.3 from mariadb.org running on 0.0.0.0, users and `habbo` exist, and the saved cms password works | **Skip (already installed)** · Reinstall / upgrade |
| Node.js | Node.js 26 from NodeSource, Yarn and Composer in `/usr/bin` | **Skip (already installed)** · Reinstall / upgrade |
| Octane / Renderer | the folder is a clone of that repository, on the branch picked under **Branch** | **Skip (already installed)** · Update (git pull) |
| Emulator | the `emulator` account, `octane-emulator`, `config.ini`, and the emulator running (a server still on Polaris is migrated) | **Skip (already installed)** · Install again and restart |
| Web access | Docker from download.docker.com running, the Traefik container running, the hotel site on 127.0.0.1:85 | **Skip (already installed)** · Set up again |
| Harden | ufw active with deny incoming and no 3306 rule, the TCP settings in `/etc/sysctl.conf`, `ws.whitelist` = the hotel's address and `ws.ip.header` = `X-Forwarded-For`; with Cloudflare also `ws.ip.header.trusted` and NGINX's real-IP file with Cloudflare's ranges | **Skip (already installed)** · Apply again |
| SSH login | sshd -T says no password and no keyboard-interactive login | **Skip (already installed)** · Apply again |
| Octane | `dist/` built and served, `/var/www/gamedata` exists, `socket.url` matches the web access address, the camera URLs are set (ui-config and emulator) and `plainConfigBaseUrl` matches the layout (`/configuration/`, or `/client/configuration/` with AtomCMS) | **Skip (already installed)** · Configure and rebuild |
| AtomCMS (addon) | `vendor/` and the atom theme are built, AtomCMS' tables exist, the hotel site's root is `/var/www/atomcms/public` and `hotel.env` has `CMS=atom` | **Skip (already installed)** · Update and rebuild |

When a step is not done yet, the install button is the highlighted one and **Skip** is next to it
(for example, to keep using the password instead of a key). Skipping changes nothing on the server.
Skipping a step moves on to the next one, and a failed step can be skipped too.

A new step implements `InstallStep` (`source/crates/app/src/gui/step.rs`) and is added to `views::server_steps()`. An addon is a
`Wizard` with its own step list and finish page (and `key_step: false`, see `views/gitea.rs`), plus a sidebar entry in `gui/mod.rs`.

## Addons

**Addons** (in the sidebar under SERVER) opens a menu with one button per addon, for things that go on top of a
finished server installation. In the Hotel look every button (the addons, the dashboard and Tools) is filled with its
own colour (a soft gradient with a few light bubbles), with white text on it; every colour is dark enough for white
text, which a test checks. The Professional look keeps the plain tiles.
The addons and Tools use the login from the start of the program: there is no separate login per page. **Back**
returns to the dashboard and keeps the login (and the SQL Editor's database connection) open.

### CMS

**Addons → CMS** first asks **Would you like another CMS?**: **Octane CMS** (our own CMS, set up completely and
recommended, see [Octane CMS](#octane-cms)), **AtomCMS** (set up completely, below), **My own CMS** (from a GitHub link or a ZIP file, see
[Your own CMS](#your-own-cms)) or **Remove the CMS** (see [Removing the CMS](#removing-the-cms)). They work the same
way for the hotel: the CMS is the website and Octane moves to **/client**, and all need a finished server installation. One CMS is the
website at a time; switching keeps the other one's files.

**Ports.** Every CMS gets its own NGINX site (`/etc/nginx/sites-available/cms-<name>`) on 127.0.0.1, on the first
free port from **85 to 95** (85 is the hotel site, so usually 86); a CMS keeps its port when the addon runs again.
Traefik sends `/ws` and Polaris' own `/api` paths to Polaris, `/client`, `/gamedata` and `/custom` to the hotel site
on port 85, and the rest of the address to the CMS. `/opt/traefik/hotel.env` remembers the CMS (`CMS`, `CMS_NAME`,
`CMS_PORT`), so the Web access and Octane steps keep this layout when they run again. The CMS' log lines go to the
hotel site's logs, so **Debug → NGINX** shows them. An AtomCMS set up before CMSes had their own port keeps working
as it was (served by the hotel site); running the AtomCMS addon again moves it to its own port.

### AtomCMS

[AtomCMS](https://github.com/ObjectRetros/atomcms) becomes the hotel's website: visitors register and
log in on the CMS, and the CMS opens Octane on **/client** with an SSO ticket. This automates
[NGINX_Atom_setup.md](https://github.com/duckietm/Complete-Retro-on-Ubuntu/blob/main/NGINX_Atom_setup.md),
adapted to this installer's layout. Run the full server installation first, from the same computer
(the database login comes from `configuration/database/<server>/mariadb.txt`).

![AtomCMS addon](public/docs/screenshots/atomcms-step.png)

It asks for the hotel's name, then:

1. **Clone or update** `https://github.com/ObjectRetros/atomcms` in `/var/www/atomcms` (git pull on a re-run).
2. **.env** from `.env.example` (the old one is kept as `.env.bak-<time>`): `APP_NAME`, `APP_ENV=production`,
   `APP_DEBUG=false`, `APP_URL`, MariaDB on 127.0.0.1 with the `cms` account, `FORCE_HTTPS` and
   `SESSION_SECURE_COOKIE` for https, `RCON_PORT` from the emulator's `config.ini` (`rcon.port`, else Octane-Emulator's 30001).
3. **composer install** (with the dev packages: AtomCMS' seeder uses Faker on an empty `users` table).
4. **Database**: `php artisan key:generate` (once), `storage:link`, `migrate --seed` on the first install
   (only `migrate` later). AtomCMS handles the emulator's own `password_resets` table itself, and only adds
   columns with defaults to `users` and `camera_web`. On the first install the website settings are set for
   this server:

   | Setting | Value |
   |---|---|
   | `theme` | `atom` |
   | `nitro_path` | `/client` |
   | `nitro_external_texts_file` | `/var/www/gamedata/config/ExternalTexts.json` |
   | `badges_path` / `badge_path_filesystem` | `/gamedata/c_images/album1584` / `/var/www/gamedata/c_images/album1584` |
   | `group_badge_path` | `/gamedata/c_images/groupbadge/badge` |
   | `furniture_icons_path` | `/gamedata/icons` |
   | `ads_picture_path` / `ads_path_filesystem` | `/gamedata/custom` / `/var/www/gamedata/custom` |
   | `rcon_ip` / `rcon_port` | `127.0.0.1` / the emulator's `rcon.port`, else 30001 (Octane-Emulator's default) |

5. **Theme**: `npm ci` and `npm run build:atom` (the atom theme and the housekeeping).
6. **Octane on /client**: in `package.json` (the change from the guide)

   ```json
   "start": "vite --base=/client/ --host",
   "build": "vite --base=/client/ build && node scripts/minify-dist.mjs",
   ```

   `client-mode.json` gets `plainConfigBaseUrl` = `<url>/client/configuration/` (`plainGamedataBaseUrl` stays
   `<url>/gamedata/`, `apiBaseUrl` stays `<url>`, through Traefik), `renderer-config.json` gets
   `"login.screen.enabled": false` and `"habbicons.asset.root": "/client/habbicons"`, and Octane is rebuilt. `build.sh` puts the `--base` back after a git pull,
   and the Octane clone step undoes only that change before it pulls.
7. **NGINX and Traefik**: AtomCMS' own NGINX site serves `/var/www/atomcms/public` (PHP 8.5 through PHP-FPM) on a
   free port (see Ports above); the hotel site keeps Octane's `dist/` on `/client/` and `/gamedata/`. AtomCMS has an
   `/api` of its own, so Traefik sends only Polaris' paths to the emulator: `/ws`, `/nitro-sec` and
   `/api/{auth,authx,badges,cms,emustats,health,housekeeping,maintenance,public,wired}`.
   `/opt/traefik/hotel.env` gets `CMS=atom` and the port.
8. **Test** through Traefik: the CMS, `/client/`, AtomCMS' `/api/online-count` and Polaris' `/api/health`.
9. **Installation key**: AtomCMS makes the key for its web installer on the first visit, so the step opens
   `/installation` and reads the key from `website_installation` (adding one itself if there is none). The key
   is printed in the log, and shown under the result with a **Copy** button.

The last page shows the installation key with a **Copy** button, to paste in **AtomCMS' web installer**, and the
settings above, which the installer already has filled in. Register your account on the CMS and make it
administrator (``UPDATE users SET `rank` = 7 WHERE username = 'YourName';``); the housekeeping is on `/housekeeping`.
Captcha keys (Turnstile / reCAPTCHA) go in `/var/www/atomcms/.env`. To update AtomCMS later, run the addon again.

### Octane CMS

**Addons → CMS → Octane CMS** makes [Octane CMS](https://github.com/duckietm/Octane-CMS) (SvelteKit on Node.js, no
PHP) the hotel's website, like AtomCMS. It runs on the server itself as a **systemd service**, **not in Docker**. It
asks for the hotel's name and the branch: **main** (stable) or **dev** (the newest changes), the same choice as
**Settings → Repository branches**; a change in the step is saved back there, so the dashboard and **Tools → Update
Octane CMS** follow it. Then:

![Octane CMS](public/docs/screenshots/octane-cms-step.png)

1. **Get or update** Octane CMS in `/var/www/octane-cms` (Settings → Server layout) on the chosen branch; a clone on
   the other branch is switched over. A folder there that is not a clone of Octane CMS is moved aside after you
   agree (`.bak-<date>`), never deleted.
2. **EpicNext CMS of an earlier version** is taken away, if it is there: the `epicnext-cms` service is stopped and its
   unit deleted, its NGINX site `cms-epicnext` and its git checkout `/var/www/epicnext-src` deleted. Its folder
   `/var/www/epicnext` (with its `.env` and uploads) stays; delete it yourself when you no longer need it.
3. **Node.js 22 or newer and npm** (from the Dev tools step).
4. **.env** from `.env.example` (the old one is kept as `.env.bak-<time>`), with this server's standard values:
   `ORIGIN` (the site's address), `HOST=127.0.0.1`, `PORT=3003`, `ADDRESS_HEADER=X-Forwarded-For` and `XFF_DEPTH=1`
   (behind Traefik, so the visitors' own IPs are seen), `BODY_SIZE_LIMIT=6M`, `SHUTDOWN_TIMEOUT=5`, the hotel
   database (`DB_HOST`, `DB_PORT`, `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`) with the first login that works: the
   `cms` login saved on this computer, the one already in `.env`, AtomCMS' login, or else a MariaDB account of its own,
   `octanecms` (made with root, with rights on the hotel database only); `APP_KEY` (kept when set, else AtomCMS', else
   a new random one, so logins stay valid), `RCON_SECRET` from the emulator's `config.ini`, and the gamedata paths:
   `DRAWN_BADGES_DIR` (the badges folder), `NITRO_EXTERNAL_TEXTS_FILE` (`ExternalTexts.json`) and `ROOM_ADS_DIR`
   (`<gamedata>/custom`), and `CLIENT_PRELOAD` (while a visitor is on the site, the client and its gamedata are fetched
   in the background, so entering the hotel is faster): `1`, or `0` when **Settings → Octane CMS → Preload the client**
   is off. That setting is written on every install and update; changed while logged in, it is written to the server
   at once and Octane CMS is restarted. Settings of a newer Octane CMS get this server's paths as soon as its `.env.example` has
   them, such as the avatar generation's `AVATAR_FIGUREDATA` (`FigureData.json`), `AVATAR_FIGUREMAP`
   (`FigureMap.json`), `AVATAR_ACTIONS` (`HabboAvatarActions.json`), `AVATAR_CLOTHES` (the clothes folder), `AVATAR_EFFECTMAP`
   (`EffectMap.json`) and `AVATAR_EFFECTS` (the effects folder, `/var/www/gamedata/effect`), all
   from Settings → Server layout. Every setting of `.env.example` that `.env` lacks is added with the example's
   value and comment. Then `.env` is checked: `ORIGIN`, `HOST`, `PORT`, `DB_*` and `APP_KEY` must be set (else the
   step stops), and every path above must exist, the folders it writes to writable for `www-data` (else a warning).
5. **Build**: `npm install` and `npm run build` (about a minute). A re-run with the same commit, `.env` and Node.js skips it.
   `npm install`, not `npm ci`: a branch without `package-lock.json` builds too. The lock file it writes is put back
   (or deleted when the repository has none) before the next `git pull`, so it never blocks an update.
6. **Octane on /client**, as for AtomCMS.
7. **Service, NGINX and Traefik**: the systemd service `octane-cms` runs `node --env-file=.env build` as `www-data`
   on `127.0.0.1:3003` and starts at boot. Like the emulator it never hangs a stop or shutdown: `KillMode=mixed`,
   `TimeoutStopSec=20` and `SuccessExitStatus=143`. Octane CMS makes its own `website_*` tables on its first start;
   the step then fills its website settings: the hotel name, `nitro_path` `/client`, the same gamedata paths as
   AtomCMS and the RCON port. Its NGINX site (see Ports above) passes the site to it and serves the built files
   (`/_app/immutable/`, cached for a year) itself. Traefik sends `/client` and `/client/` to the hotel site.
   `hotel.env` gets `CMS=octanecms`.
8. **No PHP**: Octane CMS runs on Node.js, so PHP is not needed. With **Remove PHP from the server (recommended)**
   ticked (the default), PHP-FPM is stopped and every PHP package and Composer is purged: less memory in use, and
   nothing on the server that can run a PHP script someone manages to upload. PHP stays while another enabled NGINX
   site still passes requests to it (the log names it). Choosing AtomCMS or a PHP CMS of your own later: run the PHP
   step again first. Whether ticked or not, NGINX refuses (404) every request for a PHP script (`.php`, `.php7`,
   `.phtml`, `.phar`, also `/x.php/...`) on the hotel site and the Octane CMS site, before any location, so a script
   in gamedata or an upload folder is neither run nor handed out. Only a PHP CMS's own site keeps PHP.
9. **Test** through Traefik: Octane CMS on `/`, Octane on `/client/` and Polaris' `/api/health`.

Deleted `/var/www/octane-cms` (or it is broken)? Run the addon again: it clones and builds Octane CMS again, keeps
Octane's build when nothing changed for it, and stops the Octane CMS that still runs from the deleted folder before it
starts the new one. Only another program on port 3003 stops the step.

Then register on `/register` (or log in with an account the hotel already has), make it admin in the SQL Editor
(`UPDATE users SET rank = 7 WHERE username = 'yourname';`), log in again and open `/housekeeping` (rank 7 or higher).
More settings (mail, PayPal, Turnstile) go in `/var/www/octane-cms/.env`, followed by `systemctl restart octane-cms`;
its log is `journalctl -u octane-cms`. Once installed it has a row on the dashboard with its branch, commit and
version, and **N NEW COMMITS** with an **Update** button when its branch has something new; **Tools → Update Octane UI
CMS** does `git pull`, then brings `.env` in line with the new push: settings the new `.env.example` has and `.env`
lacks are added, this server's settings (the paths above, `AVATAR_*` included) are filled in where they are empty
(values you changed stay), and `.env` is checked as in step 4; a required setting that is empty stops the update
before the build, so the site keeps running. A changed `.env` is kept as `.env.bak-<time>`. Then `npm install`, the
build and a restart (the website is away for a few seconds). Choosing another CMS
later stops and disables `octane-cms`; its files stay.

### Your own CMS

**Addons → CMS → My own CMS** makes your own CMS (or any website) the hotel's website, the same way as AtomCMS: the
CMS on the site, Octane on **/client** (with `--base=/client/`, `/client/configuration/` and its login screen off,
because the CMS logs in), and only Polaris' own `/api` paths to the emulator. It asks:

- **Where it comes from**: a **GitHub link** (`https://github.com/owner/cms.git`; the server clones it, and a later
  run updates it with `git pull`) or a **ZIP file** from this computer. A private repository cannot be cloned: the
  step says so instead of waiting for a password; download it as a ZIP then. A ZIP with one folder at the top (like
  GitHub's **Download ZIP**) is unpacked without that extra folder.
- **Folder name**: the CMS goes to `/var/www/<name>`. Lower case letters and digits only, at most 12 (from a GitHub
  link it is filled in with the repository's name). Names of the hotel's own folders are refused.
- **PHP or static**: PHP gets PHP 8.5 through PHP-FPM, like AtomCMS; a static website (HTML, CSS, JavaScript) is
  served as files.
- **Root folder**: the folder inside the CMS with the start page (`index.php` / `index.html`), which visitors'
  browsers get; everything outside it (such as the settings with passwords) stays hidden. Laravel-based CMSes use
  `/public`; when the start page is in the top folder, enter `/`. A root that does not exist is refused, with the
  folders that are there.

A folder that already has other content is moved aside (`<folder>.bak-<date>`, nothing is deleted) when you choose to.
The folder belongs to `www-data`. Then Octane is rebuilt for `/client`, the CMS gets its own NGINX site (see Ports
above) and Traefik its route, and the CMS, `/client/` and Polaris' `/api/health` are tested through Traefik (an error
page of the CMS is fine at this point: its database is not set yet).

**The database is yours to set up**: the installer cannot know the settings of a CMS it does not know. The last page
shows the login to use: the **cms** account the server installation made (host 127.0.0.1, port 3306, the hotel
database, the user and its password, from `configuration/database/<server>/mariadb.txt`), never root. Packages your
CMS needs (`composer install`, `npm run build`) run in **Tools → SSH terminal**, in the CMS folder.

![Your own CMS](public/docs/screenshots/custom-cms-step.png)

### Removing the CMS

**Addons → CMS → Remove the CMS** sets the hotel back to how the server installation left it:

1. **Octane on /** again: `vite` without `--base`, `client-mode.json` with `<url>/configuration/`,
   `habbicons.asset.root` back to `/habbicons`, Octane's own **login screen on** again (with a CMS the CMS logs
   players in, so it was off), and a rebuild. The hotel is unavailable for about a minute while it builds.
2. **NGINX**: the hotel site on 127.0.0.1:85 serves Octane on `/` again, and every CMS site (`cms-*`) is disabled.
   For Octane CMS the `octane-cms` service is stopped and disabled too.
3. **Traefik**: `/ws` and all of `/api` go to Polaris again, the rest to the hotel site; `hotel.env` gets `CMS=none`.
4. **Test** through Traefik: the site, Polaris' `/api/health` and the websocket.

The CMS' files stay, unless you tick **Also delete the CMS' folder and its NGINX site file** (for Octane CMS also its
service file). Its database tables
(such as AtomCMS' `website_*` tables) and the users stay in the hotel database. A CMS again: **Addons → CMS**.

### Gitea

**Addons → Gitea** installs [Gitea](https://gitea.com), a light and easy Git server of your own (repositories,
issues, pull requests: a small GitHub), in Docker behind the hotel's Traefik, following Gitea's
[reverse proxy guide](https://docs.gitea.com/administration/reverse-proxies/). Run the Web access step first.

It asks for:

- **The domain**, a name of its own: for a hotel on `example.com`, `git.example.com` (filled in for you).
- **Cloudflare** yes or no (filled in with the hotel's choice).
- **The admin account**: a name (Gitea keeps `admin` for itself, so `gitadmin` is filled in) and an e-mail address.

> **First add the domain to your DNS as an A record** pointing to the server, and with Cloudflare turn its **proxy on**
> (the orange cloud). Without it Let's Encrypt cannot give Gitea its certificate. The step checks the DNS first: no
> address stops it; Cloudflare chosen but the proxy off (or the other way round) gives a warning.

What it sets up:

- **Docker** in `/opt/gitea` (`compose.yaml`, `.env`, `data/`), image `gitea/gitea:latest`, with SQLite: no database to set up.
  (Not `gitea/gitea:1`: after 1.27 Gitea numbers its releases 28.x, so that tag stopped at 1.27.3.)
  Gitea has a Docker network of its own (the image always starts an SSH server inside, which must not meet the
  server's SSH), and only its web port is published, on **127.0.0.1**, on the first free port from 85 to 95 (the
  same check as for a CMS, which also recognises Gitea's own port on a later run).
- **Gitea's SSH is off**: clone and push over https, with your password or an access token. Cloudflare's proxy does
  not pass SSH anyway.
- **Traefik**: `/opt/traefik/dynamic/gitea.yml` routes the domain to Gitea, with a Let's Encrypt certificate when
  the hotel uses https. Behind Cloudflare it drops `X-Real-Ip` (Cloudflare's edge) so Gitea takes the visitor
  from `X-Forwarded-For`; Gitea trusts proxy headers only from 127.0.0.1 and its Docker network.
- **The admin**, once, with a random password (`gitea admin user create --random-password`), shown at the end with a
  **Copy** button and saved on this computer in `configuration/database/<server>/gitea.txt`.
- **No sign-ups**: registration is off and the Register button hidden (`DISABLE_REGISTRATION`,
  `SHOW_REGISTRATION_BUTTON=false`); the admin makes the accounts. The start page is the repository list
  (`LANDING_PAGE=/explore/repos`).
- **Test** through Traefik: waits for the certificate (up to 2 minutes) and checks Gitea's `/api/healthz`.

Running the addon again updates Gitea (`docker compose pull`, `up -d`); the repositories, accounts and the port stay.
Back up `/opt/gitea/data`.

![Gitea addon](public/docs/screenshots/gitea-step.png)

**Removing Gitea**: **Addons → Gitea** asks first: **Install or update Gitea** or **Remove Gitea**. Removing stops
and removes the container and its Docker network (`docker compose down`) and Traefik's route file, so the domain no
longer reaches Gitea and its port is free again; the hotel, Traefik and NGINX keep running. The repositories, accounts
and settings stay in `/opt/gitea` (installing again brings them back, with the same admin), unless you tick **Also
delete the repositories, accounts and settings**: then `/opt/gitea`, the image and the saved admin password
(`gitea.txt`) are deleted too. Remove the domain's A record yourself when you no longer need it.

### Websocket proxy

**Addons → Websocket proxy** lets the game connection go through a proxy server of your own instead of Traefik. The
website and gamedata stay with Traefik on the hotel's address (`example.com`); only the websocket and Polaris' API go
to a name of their own, such as `ws.example.com`, which your proxy serves with its own TLS certificate and passes to
Polaris on this server's port **2096** over plain http (the proxy does the WSS). Fill in that name and your proxy's
IP addresses (IPv4/IPv6 addresses or ranges); then:

1. **hotel.env** gets `WS_HOST` and `WS_PROXY`, so Web access, Octane and the weekly Cloudflare refresh keep them.
2. **Firewall**: port 2096 is opened only for your proxy's addresses (ufw rules with the comment `Websocket proxy`;
   applying again replaces them). The Harden step puts them back after it rebuilds the firewall. Without ufw the port
   is reachable for everyone (the step says so).
3. **The emulator**: `ws.ip.header.trusted` gets your proxy's addresses (and Cloudflare's ranges when the site uses
   Cloudflare), so the emulator reads the visitor's real address in `X-Forwarded-For`; the hotel's own address stays in
   `ws.whitelist`, so the client on `example.com` may connect (and call the API: CORS).
4. **Octane**: `socket.url` becomes `wss://ws.example.com` and `api.url` (and `apiBaseUrl`) `https://ws.example.com`,
   copied to `dist/configuration` at once (no build); players get it when they reload the hotel.
5. **Test**: a websocket upgrade on `127.0.0.1:2096` (what your proxy reaches), and, best effort, `wss://ws.example.com`
   through your proxy. When the proxy is not set up yet, the step says so; the finish page has an NGINX example:

```nginx
server {
    listen 443 ssl http2;
    server_name ws.example.com;
    location / {
        proxy_pass http://<this server>:2096;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_read_timeout 3600s;
    }
}
```

**Through Traefik again** (the other choice on the page) removes the firewall rules and the settings: the client
connects to `wss://example.com/ws` again.

### Development server

**Addons → Development server** sets up a second hotel next to the live one, on a name of its own (such as
`dev.example.com`, with a DNS record that points at this server), to try out emulator, client and catalogue changes
without touching the live hotel. Everything lives in **`/var/www/develop`**:

| Part | Development server | Live hotel |
|------|--------------------|------------|
| Emulator | `/var/www/develop/emulator/Emulator/octane-emulator` (its own Octane-Emulator), service `emulator-dev` | `/var/www/emulator/Emulator`, service `emulator` |
| Ports | RCON 3011, websocket/API **2097** | 30001, 2096 |
| Database | `<database>_dev`, a copy of the hotel's | `<database>` |
| Octane | `/var/www/develop/Octane` and `Octane-Renderer` (own clones and build) | `/var/www/Octane-UI`, `/var/www/Octane-Renderer` |
| Logs | `/var/www/develop/logs/emulator.log` | `/var/log/emu/emulator.log` |
| Website | NGINX site `hotel-develop` on 127.0.0.1 (85-95), Traefik `dynamic/develop.yml` | `hotel`, `dynamic/hotel.yml` |

- **Gamedata is shared** to save space: the dev site serves `/var/www/develop/gamedata` first and the hotel's
  `/var/www/gamedata` for everything not there. Everything the dev emulator **writes** goes to
  `/var/www/develop/gamedata`: camera photos and thumbnails, badges (`imager.location.output.*`, custom badges'
  `badge_path`), profile images, and the furniture editor's furnidata (`items.furnidata.path`, a copy of the hotel's
  `FurnitureData.json`; `furni.editor.renderer.config.path` points at the dev Octane). The live hotel's files are never
  changed.
- **The dev database's settings** point at the dev name: every `emulator_settings` value with the hotel's URL gets the
  dev URL (`camera.url`, ...), `ws.whitelist` is the dev name, and `ws.port` is 2097.
- **The dev client** starts from the hotel's configuration (copied once, with the dev name instead of the hotel's
  address), with Octane's own login screen (no CMS) and `socket.url` `wss://dev.example.com/ws`.
- Applying again keeps the clones, the database and the configuration and restarts `emulator-dev`. Tick **Copy the
  hotel's database and furnidata again** for a fresh copy (the dev database is replaced).
- **Its emulator** is chosen on the addon's page: **the newest release** of Octane-Emulator, or **the dev branch, built on
  the server** (in `/var/www/emulator-source`, as for the hotel). It starts with the setting of **Settings → Repository
  branches**, but the choice only changes the development server: the hotel keeps its own program, so you can try the
  dev branch on the dev hotel while the live one runs the release. Applying again fetches a newer release or dev commit.
  Its `config.ini` is the hotel's, with the dev database, `db.ssl.mode=disable`, `rcon.port=3011` and `ws.port=2097`; a
  `config.ini` left from a Polaris development server is kept as `config.ini.polaris`. On its first start it copies and
  migrates the dev database, like the hotel's emulator. The hotel must run Octane-Emulator itself first (migrate it).
- Working on it: `cd /var/www/develop/Octane && ./build.sh` for the client, and `systemctl restart emulator-dev` after
  changing the dev `config.ini`. The dev clones have the hotel's `origin`, so `git pull` and your own branches work as
  usual.
- **Remove the development server** stops and removes `emulator-dev`, the NGINX site and the Traefik route; tick
  **Also delete** to remove `/var/www/develop` and the dev database too.
- **With Octane CMS** (when the hotel runs Octane CMS; on by default for a new development server): a copy of the
  hotel's CMS in `/var/www/develop/octane-cms` (its `.env` copied once, with `ORIGIN` the dev name, `PORT=3013`,
  `DB_DATABASE` the dev database, `RCON_PORT` 3011, and `DRAWN_BADGES_DIR`/`ROOM_ADS_DIR` in the dev gamedata), its own
  build and service `octane-cms-dev`. Its database login gets the same rights on the dev database, and the dev
  database's `website_settings` get the dev name, gamedata and RCON port. The dev site then serves the CMS on `/` and
  Octane on `/client/` (built with `--base=/client/`, without its own login screen), and only Polaris' `/api` paths go
  to the dev emulator, as on the hotel. Untick it to go back to Octane on `/` (the service `octane-cms-dev` is removed,
  its files stay). Rebuild: `cd /var/www/develop/octane-cms && npm install && npm run build && systemctl restart octane-cms-dev`.

### Fail2Ban

**Addons → Fail2Ban** installs [fail2ban](https://github.com/fail2ban/fail2ban) to protect SSH against password
guessing: after too many failed logins an address is banned in the firewall for a while. It asks first: **Install or
change Fail2Ban** or **Remove Fail2Ban**.

- **Settings**: failed logins before a ban (5), counted within (10 minutes), ban time (60 minutes), and whether repeat
  offenders are banned longer each time (`bantime.increment`, up to a week).
- **Whitelist** (`ignoreip`): addresses and networks that are never banned, one per line (IPv4, IPv6 or a network such
  as `192.168.1.0/24`; text after `#` is a comment). The address this computer reaches the server from is filled in,
  so a wrong password cannot lock you out. The server itself (`127.0.0.1/8`, `::1`) is always on it.
- **Install**: `apt-get install fail2ban python3-systemd`; the settings go to `/etc/fail2ban/jail.d/all-in-1.local`
  (the distribution's own files stay untouched). The `sshd` jail watches every port sshd listens on and reads the
  systemd journal (Ubuntu 24.04+ and Debian 12+ have no `auth.log` by default); without systemd it reads
  `/var/log/auth.log` (rsyslog is installed for it). `fail2ban-client -t` checks the configuration first: one it
  refuses is not used, the previous one stays. Then fail2ban is enabled at boot, restarted and the jail checked.
- Running the addon again saves new settings; bans stay.
- **Remove Fail2Ban** stops it (every ban is lifted), takes it off at boot, deletes `all-in-1.local` and removes the
  package.

Later, **Tools → Fail2Ban → Whitelist and bans** edits the whitelist (with **Add my IP**) and shows the banned
addresses: tick one to let it in again. Saving restarts fail2ban with the new whitelist; whitelisted addresses that
were banned are let in at once. **Debug → Fail2Ban** shows its log live (failed logins, bans, unbans). Locked out anyway? Log in from another address (or the provider's web console) and run
`fail2ban-client set sshd unbanip <your IP>`.

### CrowdSec

**Addons → CrowdSec** adds [CrowdSec](https://www.crowdsec.net) to the hotel's Traefik: it watches every request and
blocks addresses that attack the site (vulnerability scans, probing, known exploits, brute force). Attacks seen by all
CrowdSec users are shared, so addresses that attacked others are blocked before they reach you. It asks first:
**Install or update CrowdSec** or **Remove CrowdSec**. Run the Web access step first (Docker and Traefik).

What you need: **a free CrowdSec account and its enrollment key**. The step walks you through it:

1. **Make a free CrowdSec account**: **Open app.crowdsec.net** opens the console; sign up (the free Community plan is
   enough) or log in.
2. **Copy your enrollment key**: in the console, **Security Engines → Engines → Add Security Engine** (a new account
   shows it on the welcome page) shows a command like `sudo cscli console enroll -e context cm1abc...`. Paste it in
   the step: the whole command is fine, the installer takes the key out (and says when it found one).
3. **Name of this server in the console** (the hotel's address is filled in), and the **whitelist** (never banned;
   this computer's IP is filled in).
4. After the install: **accept the server in the console** (the finish page's **Open https://app.crowdsec.net**
   button; on the welcome page or under Security Engines, **Accept enroll**).

**Cloudflare** is checked first, because it decides which address is the visitor's:

- The step reads how Web access was set up and looks up the domain: is its address one of Cloudflare's (proxy on)?
- Behind Cloudflare, CrowdSec and the bouncer take the visitor's real address from `X-Forwarded-For`, trusted only from
  Cloudflare's IP ranges (the weekly `CF_Refresh.sh` keeps the bouncer's list current too). Someone who reaches the
  server around Cloudflare cannot fake an address that way.
- When the domain points to Cloudflare but Web access was set up **without** Cloudflare, the step stops: every visitor
  would look like Cloudflare, and a ban would block everyone. Run Web access again with Cloudflare on **Yes** first.
- Without Cloudflare (or on an IP address) visitors connect straight to the server and CrowdSec sees their own address.

What it sets up:

- **The security engine** in Docker (`/opt/crowdsec`, `crowdsecurity/crowdsec:latest`) with the collections
  `crowdsecurity/traefik`, `crowdsecurity/http-cve` and `crowdsecurity/whitelist-good-actors`. It reads Traefik's access
  log (`/var/log/traefik/access.log`, rotated daily, a week kept). Its API listens only on `127.0.0.1` (the first free
  port from 8080). The whitelist becomes CrowdSec's allowlist `all-in-1`.
- **The hotel's own files are never counted**: requests for `/gamedata/`, `/client/`, `/custom/`, `/swf/`,
  `/nitro-assets/`, `/assets/` and `/_next/static/` are skipped (a room loads hundreds of furniture files at once, which
  would otherwise look like a crawler).
- **The console**: `cscli console enroll` with your key and name. A key the console does not take is reported, with
  CrowdSec's own error; nothing is marked as enrolled then. On a rerun the key may stay empty: the enrollment is kept.
- **The bouncer**: Traefik's [CrowdSec plugin](https://github.com/maxlerebourg/crowdsec-bouncer-traefik-plugin)
  (v1.8.1), on both entry points, so on every route (the hotel, the CMS, Polaris, Gitea). A banned address gets
  `403 Forbidden`. It keeps the ban list in memory and fetches it once a minute (no question to CrowdSec per request).
  If CrowdSec stops, the hotel stays reachable (nobody is blocked until it runs again). Its settings are in
  `/opt/traefik/dynamic/crowdsec.yml`.
- **Safely**: Traefik restarts once (players are disconnected for a moment). The step compares the hotel's answer
  through Traefik before and after (status and server), and checks Traefik's log for plugin errors. If anything
  differs, for example because the server cannot reach `plugins.traefik.io` to download the plugin, the previous
  Traefik configuration comes back by itself and the hotel runs as before.
- **Test**: waits until the bouncer has fetched the ban list, and shows how many lines of the access log CrowdSec read.

Running the Web access step again keeps CrowdSec in Traefik's configuration. Your own additions to either Docker
service go in `compose.override.yaml` next to its `compose.yaml` (`/opt/crowdsec`, `/opt/traefik`): the installer uses
it and never overwrites it.

Updating: **Tools → Update CrowdSec** (or **Update** on the dashboard, which checks its image like Traefik's and
Gitea's) downloads the newest image and detection rules; the bans, whitelist and enrollment stay. Running the addon
again also updates Traefik's plugin to the version this installer knows.

Later: **Tools → CrowdSec whitelist and bans** edits the whitelist (Traefik reads it without a restart) and lifts bans;
**Debug → CrowdSec** shows its log live. On the server: `docker exec crowdsec cscli decisions list`,
`cscli decisions delete -i <IP>`, `cscli alerts list`, `cscli metrics`.

**Removing CrowdSec** takes the bouncer out of Traefik first (and restarts it), then stops CrowdSec. `/opt/crowdsec`
(its data and enrollment) stays, so installing again needs no new key, unless you tick **Also delete CrowdSec's data
and enrollment**. Remove the engine from your console yourself when you no longer need it.

### Default catalogue

**Addons → Default catalogue** installs the catalogue that comes with the installer, for a new hotel: the catalogue
pages and items, the furniture list (`items_base`) and the client's `FurnitureData.json`, which belong together. The
step shows the catalogue's export date and what the hotel has now. Run Install New Server first (MariaDB, the
emulator and Octane); the furniture files and catalogue icons come from [Deploy Assets](#deploy-assets).

1. **Check**: the hotel database exists with the emulator's tables, and gamedata exists. When the hotel already has a
   catalogue, a box confirms that it may be replaced.
2. **Upload** `Catalog_Export.sql` and `FurnitureData.json` (packed into the program, about 1.7 MB) to the backup
   folder.
3. **Stop the emulator**, once, for everything below (players are disconnected). Another furniture language is
   downloaded before this, while the hotel still runs, so a failed download changes nothing.
4. **Backup and import**: a safety backup of the database (`<db>-before-catalog-<time>.sql.gz`), then the catalogue
   (the catalogue tables and `items_base`, and the catalogue's item ids in `emulator_settings`) and
   `FurnitureData.json` to `gamedata/config` (an existing one is kept as `.bak-<time>`). The SQL is loaded into a
   staging database (`<db>_aio_catalog`, removed afterwards) and only its rows go into the hotel's own tables, so their
   layout stays the emulator's: a column the emulator's migrations added since (such as `recycler_prizes.chat_style_id`)
   stays with its default, a column of the catalogue the emulator lacks is left out, and a table the hotel lacks is made
   as in the catalogue; the log lists them. (Recreating the tables as the SQL has them made Polaris refuse to start:
   "missing column ...".) Only the tables the export recreates (`DROP TABLE`) are replaced. A table it only adds rows
   to, `emulator_settings`, is merged: its catalogue settings are added or updated, and every other setting (with its
   comment) stays as it is. A failed import puts the database back; SQL that cannot be read changes nothing.
5. **Furniture language** (see below).
6. **Start the emulator**, once, and wait until it has loaded. It also starts when a step above failed. When it does
   not load with the new catalogue, the database (from the backup of step 4) and the old `FurnitureData.json` go back
   and it starts on them.

**Furniture language**: the catalogue's own `FurnitureData.json` is Dutch. Choose another language with its flag
(English, Español, Português, Deutsch, Français, Italiano, Nederlands, Suomi, Türkçe) and, after the import, the
installer does what the [All-in-1 Converter](https://github.com/duckietm/all-in-1-converter) does:

- downloads that hotel's furnidata on this computer (`https://www.<hotel>/gamedata/furnidata_xml/1`) and converts it to
  `FurnitureData.json` (`Furnidata.cs`, `FurnitureDataModel.cs`);
- keeps the hotel's own furni that the official furnidata does not have, with their own names (so they still show);
- brings the database in line with it (`FixSpriteIDSettings.cs`): `items_base.sprite_id` = the furnidata's id per
  classname, and `catalog_items.item_ids` for the `*_single` wallpapers, floors and landscapes and by public name; a
  bundle that sells several furni (`1;2`) keeps them;
- sets the offer ids (`SetOfferID.cs`): `catalog_items.offer_id` = the furnidata's `offerid` per classname, and a new
  unique one above 60000 (in the furnidata too) where it is `-1`;
- puts `FurnitureData.json` in `gamedata/config` (the old one kept as `.bak-<time>`) and runs the updates in batches of
  100, after a safety backup; when something fails, both go back. In the addon this happens while the emulator is
  stopped for the import (one stop and one start for the whole step); Tools → Furniture language stops and starts it
  itself.

**ExternalTexts.json** (optional): tick **Also ExternalTexts.json (the client's texts)** in the step, or answer
**Furniture and texts** in the tool, and the same hotel's `external_flash_texts` (`https://<hotel>/gamedata/external_flash_texts/1`)
is downloaded and converted like the converter's `Flash_Texts.cs` (`key=value` lines; blank lines and `#` comments
skipped; split at the first `=`). Texts the hotel has but the official file does not stay (the emulator writes the
names of custom badges there, hotels add their own). It goes to `gamedata/config/ExternalTexts.json` while the
emulator is stopped (the old file kept as `.bak-<time>`), and comes back when the emulator does not load afterwards.

**Catalogue page texts**: the captions and texts of the catalogue pages (`caption`, `page_text1`, `page_text2`,
`page_text_details`, `page_text_teaser` of `catalog_pages` and `catalog_pages_bc`) follow the furniture language too.
The translations are dictionaries in `source/crates/app/assets/catalog/texts/<lang>.json`, from the Dutch text as it
is in the catalogue to the text in that language. A text in the database is recognised in any of the languages, so
English → German works as well; a text that is in no dictionary (a page you wrote yourself) is never touched, and a
text without a translation stays as it is. The changes go in one transaction while the emulator is stopped.

Keeping them up to date after a new catalogue export:

```bash
python source/tools/catalog_texts.py --missing   # replace Full_Catalog.zip first; writes texts/<lang>.missing.json
#   fill in the values of the .missing.json files (keep HTML tags, line breaks and %placeholders%)
python source/tools/catalog_texts.py --merge     # into texts/<lang>.json
cargo test -p aio-app                            # checks every translation against its original
```

Switching later, without importing the catalogue again: **Tools → Furniture language** (download first, then one stop
of the emulator, the database, `FurnitureData.json` and optionally `ExternalTexts.json`, and one start).

A marker in `gamedata/config/.all-in-1-catalog` remembers the installed version, so the step shows **Skip (already
installed)** for the same catalogue. Meant for a new hotel: furniture players already own keeps its `items_base`
number, so on a hotel with a different furniture list it would turn into other furniture.

### Habbo assets

**Habbo assets** (sidebar → ASSETS) downloads Habbo's own assets on this computer, the first part of the
[All-in-1 converter](https://github.com/duckietm/all-in-1-converter) moved into the installer. No server connection is
needed. Everything goes into `Habbo_Assets/gamedata` next to the configuration folder (or a folder you choose), laid
out exactly like `/var/www/gamedata`, so **Deploy Assets** copies it as it is. Only `.hab` bundles, JSON and images
are kept: what Habbo still serves as XML or text is converted to the JSON Octane loads, and no `.swf` or XML is
saved. A file that is already there is not downloaded again, and an error page from Habbo's CDN is never saved as an
asset.

Pick the hotel (its language goes into the furnidata, productdata and texts), tick what you want and press
**Download the selected**, or **Download all**. The switch **Download only .hab** / **Download .hab and .swf** (off,
only .hab, by default; remembered) also fetches the .swf of furniture, clothes, effects and pets, into the asset
tools' `Assets_tools/Original_SWF_Files/<type>`, never into gamedata, so never to the server:

| Download | Into `gamedata/` |
|---|---|
| Badges (from all nine hotels) | `c_images/album1584` |
| Clothes | `clothes/*.hab`, `config/FigureData.json`, `config/FigureMap.json` |
| Effects | `effect/*.hab`, `config/EffectMap.json`, `config/HabboAvatarActions.json` |
| Furnidata | `config/FurnitureData.json` |
| Furniture | `furniture/*.hab`, `icons/*_icon.png` |
| Catalogue icons | `c_images/catalogue` |
| MP3 | `sounds` |
| Productdata | `config/ProductData.json` |
| Quest images | `c_images/Quests` |
| Reception images | `c_images/reception`, `c_images/web_promo_small`, ... |
| Texts | `config/ExternalTexts.json` |
| Variables | `downloads/ExternalVariables.json` (stays on this computer) |
| Pets | `pets/*.hab` |
| Effect icons | `hotelview-daynight` (`stretch`, `hours`, `common`) | `hotelview-daynight` | Octane's day and night hotel view, once `hotelview.daynight.enabled` is on; `hotelview.daynight.assets.url` must point at `${asset.url}/hotelview-daynight` |
| `c_images/fx_icons` |

**Reception images** are every hotel view and promo image Habbo's external_variables names below `c_images`: written as
`${image.library.url}reception/...`, and also as a full address (`https://images.habbo.com/c_images/...` or
`//images.habbo.com/c_images/...`, as the current hotel view backgrounds are), with a slash too many or with a query
after the name. Octane's own standard pictures (`stretch_blue`, `sun`, `drape`, the country sides) are not at Habbo:
they come with the Manager and go to the server with **Deploy Assets**.

Habbo has no download link for the effect icons (`fx_icon_<type>` for the avatar editor): they are inside the Habbo
Classic app, in `habbo-inventory-com.hab` inside its `resources/app.asar`. Choose that `app.asar` (choosing it ticks
**Effect icons**); **Download all** takes them along when it is set. **Clothes: make every clothing set wearable** turns off `sellable` in
FigureData.json, the converter's "disable all sellable" question. The `.hab` files are saved as Habbo serves them
(the converter's optional WebP repacking of their sheets is not part of this yet).

### Nitro retro (custom assets)

**Nitro retro** (sidebar → ASSETS) downloads a Nitro hotel's own furniture and clothes. Fill in the six values from its
`renderer-config.json` (`furnidata.url`, `furni.asset.url`, `furni.asset.icon.url`, `avatar.asset.url`,
`avatar.figuredata.url`, `avatar.figuremap.url`; a folder or the full `.../%libname%.nitro` pattern), give it a
name and **Save**. The three JSON fields also take a file on this computer (**Choose ...**: a FurnitureData.json,
FigureData.json or FigureMap.json saved from the browser, for example); the bundles then still come from the folder
links. Every retro is a **profile**: switch between them with one click, **+ New profile** starts an
empty one, **Delete profile** removes one (its downloaded folder stays). Profiles are kept in Settings, so they are
there next time (also saved when you press **Download**).

- **Custom furniture**: the retro's FurnitureData.json, every furniture bundle and the icon of every colour. An old
  Flash retro's (or Habbo's) furnidata XML works too: it is saved as FurnitureData.json, and its revision per furni
  is used for hof_furni-style folders (`<folder>/<revision>/<name>.swf`, then `<folder>/<name>.swf`).
- **Custom clothes**: FigureData.json, FigureMap.json and every clothing bundle (not hh_human_fx and hh_pets);
  figuredata and figuremap XML are converted to JSON.

Each profile downloads into `Habbo_Assets/custom/<name>/gamedata` (laid out like gamedata; characters a folder name
cannot have become `_`), which Deploy Assets does **not** copy: upload
what you want by hand with the Asset Explorer. A retro serves `.hab`, `.nitro` or `.swf`: choose it per profile (**Format**), or leave it on **Auto**, which finds
out per bundle (trying the one that worked last first) and saves every bundle as `.hab`: a `.nitro` is repacked
with the same files, a `.swf` is converted (furniture, clothes, pets and effects: the All-in-1 converter's SWF
compilers ported to Rust, the JSON and sprite sheet as it makes them; the sheet stays PNG). A `.swf` that cannot be
converted is kept in `custom/<name>/source/`; **Convert the kept .swf files** tries those again without downloading. The bundle formats and conversions live in their own crate, `aio-assets`, so other parts of the
installer can use them too.

**Also rip the catalogue (needs G-Earth with the hotel open)** (off by default, remembered) makes **Download** also
start the [Catalogue ripper](#catalogue-ripper) with its own options, for the same hotel: the profile's
FurnitureData.json matches the products by class name, and the optional **Client configuration** (the retro's
`renderer-config.json` or its site, saved with the profile) gives the catalogue image URLs. The rip goes into
`custom/<name>/catalogue/<hotel>_<time>/`, next to `custom/<name>/gamedata/`. The download never waits for it:
without G-Earth the rip says what to do and waits, and the page shows its G-Earth state, progress and **Cancel**.
When both are done, the page lists the furni the ripped catalogue sells that the download did not get (no `.hab` or
`.nitro` in `gamedata/furniture/`), and **Merge into my catalogue** opens the Catalogue manager's **Merge a rip**
with that rip (preview, then Apply, then Undo, as always).

### Asset tools

**Asset tools** (sidebar → ASSETS) works on files on this computer, in `Habbo_Assets/Assets_tools`, the All-in-1
converter's Hotel Tools for bundles with one clear folder layout (the folders are made for you):

```text
Assets_tools/
  Original_SWF_Files/<type>/       put .swf files here (type: furni, clothes, pets, effects)
  Original_NITRO_Files/<type>/     put .nitro files here
  converted/<type>/                the .hab files SWF / NITRO to HAB makes
  Decompiled_SWF_Files/<type>/<name>/   debugging: images/, binaryData/ (the XML), symbolClass/symbols.csv
  Decompiled_HAB_Files/<type>/<name>/   each .hab as its .json and image, to edit
  Compiled_HAB_Files/<type>/       the edited folders packed as .hab again
```

- **Decompile SWF files**: Original_SWF_Files → Decompiled_SWF_Files, for debugging (images, XML and symbols, like
  FFDEC's export; no ActionScript or sounds).
- **Decompile HAB files**: converted → Decompiled_HAB_Files; **Compile HAB files**: Decompiled_HAB_Files →
  Compiled_HAB_Files (every file in the folder goes in, as edited).
- **SWF / NITRO furniture, clothes, pets, effects to HAB**: Original_SWF_Files/<type> or Original_NITRO_Files/<type>
  → converted/<type>. The .swf can also come from a Nitro retro profile (**Custom: <name>**: the .swf it kept in
  `custom/<name>/source/`). A .hab already in converted is skipped unless **Replace** is ticked. The work runs on
  all CPU cores but one; one broken file fails alone.

### Deploy Assets

**Deploy Assets** (sidebar → ASSETS) copies what **Habbo assets** downloaded to `/var/www/gamedata` on the server, where Octane loads it,
folder for folder (`gamedata/furniture` to `/var/www/gamedata/furniture`, and so on): the download already has the
server's layout.

![Deploy Assets](public/docs/screenshots/deploy-assets.png)

The step compares every folder with the server (name, size and date) and lists what is new or changed; untick a folder
to leave it out. Only those files are sent, per folder as one tar stream over the SSH connection (no FTP, no temporary
files), and they keep their dates, so the next sync sends only what was downloaded since. Nothing on the server is
deleted: your own furniture, badges and the emulator's files stay. Before uploading it checks the free disk space;
afterwards `gamedata-permissions` gives the emulator and NGINX access again.

The config JSON files are only added when they are missing: hotels and the emulator edit them (custom furniture,
badge texts). Tick **Also replace config JSON files** to overwrite them with the downloaded ones. One exception:
`EffectMap.json`, `FigureMap.json` and `FigureData.json` get the effects and clothes a newer Habbo added: the effects
whose id EffectMap.json does not have yet (such as `TestFX246`, `EnchantedBroomstick` and `Spin`), the clothing
libraries FigureMap.json does not list, and in FigureData.json the palettes, colours, set types and sets (by id) it does
not have. They are added after the file's own entries, which stay as they are (the old file is kept as
`<name>.bak-<time>`). Without that the new `.hab` files would reach `effect/` and `figure/` but the client, which only
loads what these files list, would never know them. In `FurnitureData.json` nothing is added, but Habbo's
placeholders are blanked: a name that is only `<class name> name` and a description that is only `<class name> desc`
(`wf_act_move_furni_towards desc`; Habbo has about 500 such names and 8,500 such descriptions, most Wired boxes among
them) become empty, so the game shows nothing instead of that text. Real names and descriptions, your own texts and
every other field stay; a file on one line stays on one line. The Habbo download
blanks them too, for a new server or **Also replace config JSON files**. New furniture also
needs its rows in `items_base` and `catalog_items`: **Import Assets** adds them (**Import custom furniture** for a
retro's own furni). It reads each furni's `.hab`, or its `.nitro` when there is no `.hab`, and sets
`interaction_type` from the bundle's logic type (dice, trophy, clothing, ...). Guild furni and badge displays can
only be bought from a catalogue page with the matching layout (guild_custom_furni / badge_display): move them there.

#### UI texts

The second step of Deploy Assets installs the client's own interface texts (buttons, windows, messages). Octane's
`renderer-config.json` loads them from `${gamedata.url}/config/UITexts.jsonc`, and Octane ships them per language in
[public/configuration](https://github.com/Octane-Emulator/Octane-UI/tree/main/public/configuration) as
`UITexts_<language>.jsonc.example` (ar, de, en, es, fr, it, nl).

Choose the language; the step copies `UITexts_<language>.jsonc.example` from the Octane clone on the server
(`/var/www/Octane-UI/public/configuration`), or downloads it from GitHub when there is no clone, to
`/var/www/gamedata/config/UITexts.jsonc` (owner www-data). It shows which language is installed now. A
`UITexts.jsonc` that matches none of Octane's languages (your own edits) is kept as `UITexts.jsonc.bak-<time>` first.
Skip either step to run only the other one.

![Deploy Assets: UI texts](public/docs/screenshots/deploy-ui-texts.png)

#### Images (emulator assets)

The third step puts the client images and group badge parts that the Habbo downloads do not have into gamedata.
Octane-Emulator ships them in `Assets/` of its repository: installing or updating it keeps that version's `Assets/` in
`/var/www/emulator/Emulator/Assets` (from the release's source on GitHub, or from `/var/www/emulator-source` for a dev
build; a version without `Assets/` leaves it out). The installer has a copy in `Assets/` next to its executable (from
`source/Assets/` in this repository; put extra images of your own there too):

| `Assets/...` | Server (`/var/www/gamedata/...`) | Used by |
|---|---|---|
| `images` | `images` | Octane: the preload images `loading_icon.png`, `clear_icon.png`, `big_arrow.png`, the wallet icons, navigator room models, the rules (Habbo Way) pages, room additions (idle and pet bubbles), events and catalogue extras (love locks) |
| `images/reception/*.png` | `c_images/reception` | Octane's hotel view (`stretch_blue`, `sun`, `drape`, `ts`, `US_right`, `US_top_right` in ui-config) |
| `badgeparts/badgepart_*.png` | `c_images/groupbadge/badgeparts` | group badges: Octane (`badge.asset.grouparts.url`) and the emulator's badge imager (`imager.location.badgeparts`) |
| `c_images/album1584` | `c_images/album1584` (or the badges folder of the gamedata layout) | the badges (`<code>.gif`): Octane and the emulator, which adds the hotel's own badges there; only missing badges are added, so those stay |
| `c_images/fx_icons` | `c_images/fx_icons` | Octane's image library (`image.library.url`): the avatar effect icons |
| `c_images/Habbo-Stories` | `c_images/Habbo-Stories` | the frames, stickers and filters of the camera's photo editor |
| `c_images/habboway`, `c_images/snowstorm_client`, `c_images/talent` | the same | Habbo Way, SnowStorm, talent track |
| any other folder `X` in the installer's `Assets/` | `X` | added to the installer's `Assets/` = uploaded to the same path, no code change needed |

Each subfolder of `c_images` (and of any other folder you add) is a row of its own in the step, with how many of its
files the server misses; files beside those subfolders, and subfolders only the emulator's copy has, are counted in
**Other game images**, which shows only when there is something in it.

Files the emulator's copy has are copied on the server itself; the rest is uploaded from the installer. Only missing files
are added, so images you changed stay. Without the preload images Octane does not start: it drops the SSO ticket it got
from the CMS and logs in with an empty one, and the emulator logs `Client is trying to connect with an invalid SSO
ticket!` for every login (the browser console shows the file: `Initialization failed — falling back to login`). The
Octane step of Install New Server does this too, and Tools → Update emulator after every pull; run this step for a
server installed before that.

![Deploy Assets: emulator images](public/docs/screenshots/deploy-emulator-assets.png)

### Sync clothing

**Sync clothing** (sidebar → ASSETS) brings `catalog_clothing` in line with the clothing furni. A clothing furni
(`interaction_type` `clothing`) gives its owner figure sets when it is redeemed: Polaris looks its name up in
`catalog_clothing` and adds the sets of its `setid` (a comma list) to the player's `users_clothing`. Which sets a furni
gives is the `customparams` of its entry in the server's `FurnitureData.json`; only sets that are `sellable` in
`FigureData.json` need a furni, the others every player can wear.

The page reads `items_base`, `catalog_clothing`, `FigureData.json` and `FurnitureData.json` (nothing changes yet) and
lists:

- **Changes**: a row added for every clothing furni that has none; a `setid` corrected when it differs from
  `customparams` or when Polaris cannot read it (Polaris parses every part as a number, so `3331, 3334` with a space
  fails); extra rows of the same furni removed (the lowest id stays). The order of the ids does not count.
- **Sellable sets nobody can get**: sellable sets that no clothing furni gives.
- **To check** (only reported): set ids `FigureData.json` does not have, clothing furni without `customparams` and
  without a row, rows of furni the hotel does not have, `clothing_*` furni whose `interaction_type` is not `clothing`,
  and a `setid` longer than the column (75).
- **Not sellable**: sets furni give that everyone has anyway (the rows stay).

Only `catalog_clothing` is changed, in one transaction, after a backup of the database (optional), and the emulator
restarts afterwards (optional) because it reads the table when it starts. Rows are never emptied and refilled: the ids
stay, because `users_clothing.clothing_id` points at them, and a new id would give players other clothing. The SQL is
kept in `<assets folder>/Import_SQL/catalog_clothing_<time>.sql`. Running it again changes nothing that is right.

### Asset Explorer

A two-pane file manager in the style of Norton Commander, for everything in `/var/www/gamedata`. It uses the login from the
start of the program; the page shows **this computer** on the left (the drives C:, D: … on
Windows, `/` and your home folder on Linux) and the **server** on the right, **locked to `/var/www/gamedata`** and the
folders in it: there is no way above it.

![Asset Explorer](public/docs/screenshots/asset-explorer.png)

| Key | |
|---|---|
| **Tab** | switch between the panes (the active one has a coloured border) |
| **Enter** / double-click | open a folder (`..` goes up) |
| **Backspace** | up one folder (on the server not above gamedata) |
| **F5** | copy the selection to the other pane: **Upload →** from the left, **← Download** from the right; folders with everything in them |
| **F6** / F2 | rename |
| **F7** | new folder |
| **F8** / Delete | delete (asks first) |
| **Ctrl+R** | refresh both panes |
| Ctrl/Shift+click, Ctrl+A | select more files |
| **Drag and drop** | drag files or folders to the other pane (upload or download); drop on a folder row to copy into that folder. Files and folders from Windows Explorer / your desktop can be dropped on the server pane to upload them, and files from the left pane can be dragged out to Explorer or the desktop |

- **Rights:** everything that is uploaded or created on the server gets owner `www-data:www-data`, folders `2775`
  and files `664`, so NGINX serves it and the emulator (group www-data) can change it.
- **Already there:** when a file or folder exists on the other side, it asks: replace, keep the existing files (copy
  only what is missing), or cancel.
- **Preview:** selecting an image (png, gif, jpg …) on either side shows it with its size in pixels.
- **Locked to gamedata:** every server action checks the path twice: the installer refuses `..` and separators in
  names, and the script on the server resolves the real path (`realpath`, which follows symlinks) and stops when it
  is not in `/var/www/gamedata`, so a symlink in gamedata that points elsewhere cannot be opened, written or deleted
  through it. gamedata itself cannot be renamed or deleted.
- Uploads go as one tar stream over the SSH connection (like Deploy Assets), downloads over SFTP; the progress and
  speed are shown under the panes.
- Large selections are fine: dropping 10 000 files into `c_images` takes seconds, and so do deleting them or reading
  them for a download. The rights are set in batches from `tar`'s own list, and long selections are split into
  scripts under Linux's 128 KB limit per command argument.

### SQL Editor

A database client in the style of HeidiSQL, inside the installer. It uses the login from the start of the program and
reaches MariaDB through that SSH session: a tunnel from a free port on `127.0.0.1` of this computer
to `127.0.0.1:3306` on the server, so the MariaDB port does not have to be open (the Harden step closes it).

It logs in to MariaDB with the root account from `configuration/database/<server>/mariadb.txt` (written when this
computer installed MariaDB). Without that file, or when MariaDB refuses the password, it asks for a user, password and
port; **Log in to MariaDB** asks again.

- **Left:** the databases; open one to see its tables and views with their size. The hotel database is opened first.
- **Data:** the rows of the selected table, 1000 at a time (**Previous** / **Next**). Type a `WHERE` condition in the
  filter (`id > 100 AND username LIKE 'a%'`) and press Enter. Clicking a column header sorts the whole table on the
  server. In a table with a primary key, **double-click a cell** to change it (Enter saves at once, Esc cancels);
  right-click for **Set to NULL**, copy the value or the rows, and **Delete selected rows** (asks first). Tables
  without a primary key and views are read-only.
- **Structure:** the columns (`SHOW FULL COLUMNS`) and the `CREATE TABLE` statement.
- **Query:** an editor for SQL. **F9** or **Ctrl+Enter** runs the selected text, or everything when nothing is
  selected. Statements run one by one in the database chosen above the editor (`USE` changes it), like the mariadb
  client: `DELIMITER` works for procedures and triggers, and the first error stops the script and selects its line.
  Every result set gets its own tab (at most 10,000 rows; add a `LIMIT` for others), and **Messages** shows how many
  statements ran and how many rows they changed. **Stop** cancels a running query on the server (`KILL QUERY`).
  **Open .sql** / **Save .sql** load and save the editor; **Export CSV** saves a result (or the table data) as UTF-8 CSV.

`NULL` is shown as `(NULL)`, binary values as hex. Changes are made at once (autocommit), so make a backup first with
**Tools → Create full database backup** before bigger changes. Big dumps go through **Tools → Import full database**.

### Catalogue

**HOTEL → Catalogue** edits the hotel catalogue in the **Hotel database** of the server's profile (Settings → Server
layout); when MariaDB has no database of that name, the one the emulator uses (`db.database` in its `config.ini`). It
goes through the same SSH tunnel and MariaDB login as the SQL Editor.

The pages and their offers are edited in the **Catalogue explorer** (below; **Pages and offers →** goes there). This
page has the rest:

- **Front page** (the first tab) shows the catalogue front page (`catalog_featured_pages`) as the hotel draws it
  (Octane's frontpage4 layout): the front page's header with its headline image, the first slot as the tall 184 × 460
  picture, the other slots in the scrolling list beside it (356 × 126 each), and the voucher box with the page's
  text 1. The images come from `c_images` on this computer (Habbo assets and the retro profiles), else from the
  server's `gamedata/c_images` over SSH. **Click a tile** to edit it next to the picture: caption, image (**Choose
  ...** shows the images of `c_images/catalogue`, `web_promo_small` and `web_promo` of this computer and the server as
  thumbnails), what it opens (a page by internal name or id, with **Pick a page**, or an offer by product name) and
  when it stops showing (`YYYY-MM-DD HH:MM` in this computer's time zone; empty never). **Drag a tile onto another**,
  or use **◀ Earlier** / **Later ▶**, to swap their slots; **Add tile** and **Remove tile** add and take away one.
  A tile whose end date passed is marked *Ended*: the emulator no longer sends it (an emulator before that fix kept
  showing it for good), so clear the date to show it again, or remove it. **Save front page** replaces the whole set at once. The table is MyISAM, so a save that fails
  halfway is not rolled back: save again.
- **Page order** lists every heading of the catalogue or the Builders Club warehouse: each page with two or more pages
  under it, and the top level (the tabs). **Sort ...** on a heading puts the pages directly under it in a new order on
  up to 3 keys (page name, internal name, page id, layout, icon number, minimum rank, shown or hidden, on or off, the
  order now), in one transaction; **History** undoes it and **Publish** shows it in the hotel.
  Below the headings, **Furni on a page**: find a page by name or id and **Sort furni ...** puts its offers in a new
  order on up to 3 keys, the same keys as the Catalogue explorer (name, class name, catalogue name, furni type, price,
  currency, HC, limited; the Builders Club the first four; a club gift page the days of HC needed and the VIP mark), numbered 1, 2, 3 ... in one transaction.
- **Everything a search finds at once**: in **Club gifts**, **Add all found (N)** above the search results adds every
  furni found that is not a gift yet (and **Tick all found (N)** in **Choose HC furni ...**); in a bundle's **Add furni
  ...** and **Add an offer ...**, **Add all found (N)** puts every result in it (one already in it counts once more).
- **Sorting on up to 3 keys** (the same window as the Catalogue explorer's: *Sort by*, *Then by*, *Then by*, each
  with its direction): **Sort ...** in **Club gifts** (name from furnidata, furni class name, catalogue name, HC days
  needed, VIP mark; numbers the gifts in the new order, **Save the changes** keeps it), in a bundle's **What is in it**
  (name, class name, furni or offer, how many, id; **Save** keeps it), in **Limited** (catalogue name, page, sold,
  series size, left to sell, offer id) and above **Offers that sell the same furni** in **Checks** (catalogue name,
  page, price, currency, HC, LTD, offer id: the offers in each group, then the groups by their first offer) and above
  the **health check** in **Checks** (catalogue or Builders Club, page or offer id, name, the wrong value, **Club gifts**
  first or last, **HC days needed**: inside each kind of problem). The last three only change how the list is shown
  (**As loaded** goes back); nothing is written.
- **Club gifts in the health check**: besides what the emulator's own check finds, the health check reports club gift
  pages the emulator does not use (hidden, disabled or staff only: `MANAGER_CLUB_GIFT_PAGE_IGNORED`), gifts whose HC
  days (extradata) are not a whole number of 0 or more, which the emulator reads as 0 (`MANAGER_CLUB_GIFT_DAYS_INVALID`),
  gifts that are not one furni (`MANAGER_CLUB_GIFT_NOT_ONE_FURNI`) and gifts with a price, which members never pay
  (`MANAGER_CLUB_GIFT_PRICED`). Every problem on a club gift page or one of its gifts, the emulator's own and the
  missing furni files too, carries a **Club gift** mark, and sorting on **Club gifts** and **HC days needed** puts them
  together in the order of the days a member needs. The Builders Club has no club gifts.
  **Fix the club gifts (N) ...** above the list fixes them after asking, in one transaction with one History row
  (History undoes it): a club gift page the emulator does not use becomes visible, enabled and open to every rank, but
  only the first and only when no club gift page is in use (a second would show the gifts twice); HC days that are not
  a number become 0, which the emulator reads already; a gift of several furni, or of more than one, becomes its first
  furni, one of it (an `@` reference: the first furni of the offer it names); a gift's price becomes 0. What it cannot
  fix (a second page, an `@` to an offer without furni) stays in the list. **Publish** shows it in the hotel.
- **Club gifts** (the second tab): the free gifts Habbo Club members choose in the catalogue. A member gets one gift
  for every started 31 days of HC (all their HC time, earlier memberships too) minus the gifts already taken
  (`users_settings.hc_gifts_claimed`). The gifts are the offers of the page with the layout `club_gift`: the emulator
  uses one such page, and only when it is visible, enabled and open to every rank. With no such page, **Make the Club
  gifts page** makes one (at the top of the catalogue; move it in the Catalogue explorer); a page the emulator does
  not use says why, with **Show it to every member**. Every gift shows its furni (name, class name and icon, from this
  computer's gamedata), **Can be chosen** (Straight away, after 1, 3 or 6 months, 1 or 2 years of HC, or any number of
  days: the offer's `extradata`), the **VIP mark** (`club_only`) and ↑ ↓ for its place in the list (`order_number`);
  **Save the changes** writes what changed, and **Remove** takes a gift away after asking (who chose it keeps it).
  **Add a gift**: find a furni by name, class name or `items_base` id and press **Add**; it becomes a free offer named
  `club_gift_<class name>` (unique on the page, as the game sends that name back), straight away, with the VIP mark.
  **Choose HC furni ...** opens a window with every furni whose class name starts with `hc` (`hc_chr`, `hc2_...`, ...), as pictures with their
  names and a filter: click to tick (or **Tick all found (N)**) and **Add N gifts** adds them all at once, in that order.
  Furni that already is a gift is greyed out.
  Every change is in the History tab. Publish afterwards; to try it, give a player Habbo Club on the Players page.
- **Bundles** (the third tab): bundles (several furni for one price; room bundles too) on pages with the
  `single_bundle` layout, without SQL. On the left the bundle pages (hidden ones greyed out) and **Make the bundle
  page** (a name and under which page; it starts hidden). On the right the chosen bundle **as the game shows it**
  (Octane's single bundle layout: the header picture, the description, the big picture with the price, the special
  text over a grid of what is in it with the counts, and the bottom text), and its settings:
  - **What is in it**: furni (**Add furni ...**: by name, class name or id) and **catalogue offers** the bundle
    follows (**Add an offer ...**: the `@1234` entries of Polaris' bundle references), each with how many (×),
    ↑ ↓ and ✕. Under it **The buyer gets ...**, worked out as the emulator does (the same furni adds up, a lone furni
    counts the offer's amount, offers naming offers up to 5 deep, at most 1000 of one furni), and which offers the
    emulator would leave out (missing, or naming itself).
  - **Price**: credits, points and their type, HC only, and the offer's name.
  - **Pictures and texts**: the big picture and the header picture (`c_images/catalogue/<name>.gif`; **Choose ...**
    shows the pictures of this computer and the server), and the description, special text, bottom text and header
    text (simple HTML; the rest is taken out on Save).

  **Save** writes the page, its texts and the bundle's offer (made on the first save), all in the History tab;
  publish afterwards. The `@` entries need an emulator with bundle references (Polaris-Emulator, November 2026); the
  Catalogue explorer and the health check accept them too, and the health check reports an `@` entry whose offer does
  not exist.
- **Limited** (the fourth tab) lists every limited series: its offer and page, and how many are sold of how many,
  with a search. **Grow** makes a series bigger (the emulator makes the new numbers, after the last one, when it loads
  the catalogue); a series never gets smaller, as its numbers already exist. **No longer limited** ends a series of
  which nothing is sold; **Remove with its sales** ends one that sold, after asking, and deletes its numbers and the
  record of who has which one for good (the furni players have keeps its number).
- **Vouchers** (the fifth tab): the codes players type in the catalogue, with what each gives (credits, points of a
  type, an offer), how often it was used of how many uses (0: without end) and how often one player may use it (-1:
  without end), and a search. **New voucher**, **Save voucher**, **Delete voucher** (with the record of its uses, after
  asking); a code is 1 to 10 letters, digits, `-` or `_` and is never used twice, as the emulator matches it exactly.
  **Make codes** adds up to 500 vouchers with random codes (an optional prefix, then at least 4 easy-to-read letters and
  digits) that each give what the form shows. A voucher's **Used by** lists who used it and when.
- **Checks** (the sixth tab) finds **pages with the same internal name** (a `catalog/open/<name>` link reaches only one
  of them) and **offers that sell the same furni** (the same furni ids in any order, with the same extra data; for `wallpaper_single`, `floor_single` and
  `landscape_single` offers also the same pattern number in the name, as the emulator reads it from there). Tick
  copies (or **Tick all but the first of each**) and **Delete ticked** removes
  them after asking. Offers with sold limited numbers are never ticked or deleted.
- **Checks** also runs the **health check** of the emulator's Catalog Studio over the catalogue and the Builders Club
  warehouse: offers on a page that does not exist, furni ids that are wrong or not in `items_base`, negative prices or
  no amount, points in a currency the hotel does not use (`users_currency`, `emulator_settings`), song offers without
  their song, limited series smaller than what is sold, pages under a missing page, loops in the tree, layouts the
  emulator does not know (it skips those pages), sibling pages with the same order number, wrong `includes`, and
  visible pages under a hidden one (players never reach them). Fix them in the explorers (right-click, Edit).
- **History** (the seventh tab): every change to pages and offers, by Octane's Catalog Studio and by the Manager (the
  explorers, Checks, Limited, imports), newest first: the same history Octane shows (`catalog_manager_history`).
  **Undo ...** puts what one operation changed back, in one go, when nothing changed those pages and offers since
  (otherwise it says which one did); the undo is recorded too. The Manager writes its changes there as the emulator
  does, raises `catalog_manager_state.revision` so Octane sees the catalogue changed, and takes the ids of new pages
  and offers from `catalog_id_sequences`, so Octane never makes a page or offer at an id that is already used. An
  emulator older than Catalog Studio has none of these tables: then nothing is recorded.
- **Backups** (the eighth tab) starts with **Export and import**: the pages and offers of both catalogues as one SQL
  file in the format of Octane's Catalog Studio, so a file exported there can be imported here and the other way
  round. **Import a file ...** never runs the file as SQL: only `INSERT`, `UPDATE` and `DELETE` of `catalog_pages` and
  `catalog_items` with plain values are read (anything else is refused), and you first see what would be new,
  changed, moved or deleted; **Apply N changes** writes them in one transaction, when the catalogue is still as it was
  at the preview, and records them in the history.
  Under it, **Backups**: copies of the catalogue on the server, in `<backups>/catalogue` (Settings → server
  folders). **Make backup** dumps `catalog_pages`, `catalog_items`, `catalog_featured_pages`, `vouchers` and the
  Builders Club `catalog_pages_bc` / `catalog_items_bc` (those that exist) with `mariadb-dump` to a `.sql.gz`, with an
  optional name. **Roll back** first makes a `before-rollback` backup of the catalogue as it is, then puts the chosen
  one back; publish afterwards. Sold limited numbers (`catalog_items_limited`) and voucher uses (`voucher_history`) are
  never in a backup, so a rollback never takes back what players own or used. **Delete** removes a backup file.
- **Merge a rip** (the ninth tab) fits a catalogue copied with the [Catalogue ripper](#catalogue-ripper) into this
  hotel's catalogue (normal and Builders Club apart). Choose the rip folder (the one with `packets/`; the ripper's
  **Import into the hotel** opens this tab with it) and **Preview the merge**: the Manager reads your pages, offers and
  `items_base`, and fits the rip into them. A ripped page with the same path as one of yours (the same captions from
  the root, trimmed, any case) is **joined**: only offers are added to it, never its own settings. The other pages go
  under a new page **Imported from <hotel>** at the end of the catalogue, keeping the rip's shape. An offer whose furni
  that page already sells (the same `items_base` ids, a poster, wallpaper, floor or landscape also with the same
  number; amounts are not compared, so a 5-pack of a furni sold there singly is skipped) is **skipped**; offers whose furni is
  not in `items_base` are **left out** (give the rip's `missing_furnidata.json` to the furni import first, then merge
  again). Merging the same rip twice adds nothing. The preview lists the joined and new pages, the skipped and left out
  offers with the reason, and every page and offer created.
  **Furniture bundles**: your hotel's `bundled/furniture` folder on this computer (the `.nitro` / `.hab` files, as in
  Nitro-Files; remembered). With it, the preview also lists **furni interactions**: for every furni of the offers the
  merge adds (never the furni of offers skipped as already sold) whose `items_base.interaction_type` is `default` (or
  empty), the interaction its bundle's logic gives (the same mapping as the furni import: dice, trophy, postit, ...).
  A furni with an interaction of its own is never changed. The preview also says when the ripped hotel's furnidata
  could not be read (then products are matched by sprite id). **Apply N changes** writes the pages, offers and
  interactions in one transaction, when nothing changed since the preview (a merge only creates pages and offers:
  anything else is refused), and records it in the History tab. **Publish** afterwards also asks the emulator to load
  `items_base` again (RCON `updateitems`), so the new interactions count; if that fails, restart the emulator.
  **Undo** in the History tab puts the pages and offers back and, in the same go, the old interactions (only where
  `items_base` still holds what the merge wrote): the Manager keeps them in a small table of its own,
  `aio_manager_items_history`, made the first time a merge changes an interaction (the MariaDB account needs the
  CREATE privilege for that; without it the merge says so and writes nothing). Octane's Catalog Studio undoes only
  pages and offers: after that, **Undo ...** here offers **Undo the interactions only**. When that table exists but
  cannot be read, the History tab says so and allows no undo. **Import catalog_manager.sql as written ...** imports the file the
  ripper wrote instead, in its own mode (Replace deletes your whole catalogue first), through the usual import preview.
- In **Checks**, **Merge into #id** moves the offers, sub-pages and front page tiles of pages that share an internal
  name to the first one, then deletes the others, after asking.
- **Publish** asks the running emulator over its RCON port (`rcon.port` in `config.ini`, else 30001, on 127.0.0.1 of the server) to
  load the catalogue again (`updatecatalog`); the players online are told to refresh it. Saved changes show in the hotel
  after a publish.

Every change is one statement with its values sent separately, in a transaction; nothing typed in becomes SQL text.


### Catalogue explorer

**HOTEL → Catalogue explorer** shows the same catalogue as the game does, in **two windows side by side** (or one:
**One window**): the root pages as tabs, the page tree with its icons on the left (hidden pages grey, switched-off
ones marked *off*), and the page's furni as a grid with an info box for the one selected: a large icon, its name,
class name and offer, and the price in credits, duckets or diamonds (*LTD* marks a limited series, *+* a bundle).
As in the client, every tile shows its price underneath (credits, then *+* the points on a second line, each with its
currency icon from the hotel's `images/wallet/<type>.png`, the installer's own while those load) and the HC marker on a
`club_only` offer. Right-click a selection (or one offer) for **Change price, amount and HC of N offers ...**:
tick the columns that change (`cost_credits`, `cost_points`, `points_type`, `amount`, `club_only`) and every selected
offer gets those values in one go, one operation in the catalogue history (so Undo there puts them back).
**Move N offers to another page ...** opens a page picker (search by name or id): the selection goes to the end of
the page clicked, as dragging it onto that page in the tree does; tick *Copy instead* to keep them here too. **Copy N offers to a page ...** opens it
as a copy straight away; a copy may also go on the page it is on. **Copy** (or Ctrl+C) remembers the selection; **Paste N offers here**
(right-click a page's background, or an offer to put them before it) or Ctrl+V (onto the page of the window under the
pointer) puts a copy of them there, LTD offers at 0 sold, with Undo. **Sort** sorts the selection by name (A to Z or Z to A, by the name shown: the furni's or
the chat bubble's) or by price (cheapest or most expensive first: credits, then points), in the places it has on the
page (the other offers stay); on one offer it sorts the whole page. Undo puts the old order back.
**Sort → Sort N offers on up to 3 keys ...** (also **Sort the furni on up to 3 keys ...** in a page's menu) combines
keys: *Sort by*, *Then by*, *Then by*, each with its direction. The keys: **Name (furnidata)** (the name the hotel shows,
A to Z or Z to A), **Furni class name** (items_base.item_name), **Catalogue name** (catalog_items.catalog_name),
**Furni type** (items_base.type by its letter: i wall, s floor, ...), **Price** (credits, then points), **Currency** (credits
only first, then by points_type: duckets 0, diamonds 5, ...), **HC** (club_only first or last) and **Limited (LTD)**
(limited series first, the smallest series first, or last). For example furni class name, then HC first, then LTD
first. Offers equal on all keys stay in id order; the window remembers the last keys. The Builders Club explorer
combines its own four keys the same way, up to three at once: the furnidata name, the class name, the catalogue name and
the furni type (it sells free and never HC or limited). On a club gift page (layout `club_gift`) the keys are the
gifts' own: the name, the class name, the catalogue name, **HC days needed** (fewest or most first) and **VIP mark**
(first or last), so the gifts can be put in the order of the days a member needs, as the Club gifts tab does.
The icons come from the downloaded assets (**Habbo assets** and the Nitro retro profiles); an icon those do not have
(furni imported on the server only, Wired boxes newer than your download) is fetched from the server's gamedata
`icons/` folder, only for the furni on screen. A page icon (`icon_<n>.png`) this computer lacks comes from the server's
`c_images/catalogue` the same way, for the page tree and the tabs. A habbicon offer (`habbicon_id` above 0) shows its habbicon, cut from Octane's
`public/habbicons/default/habbicons_spritesheet.png` where `habbicons.json` places it, and its name in the tooltip, the info box and the offer editor (which shows the habbicon of the `habbicon_id` typed); it sorts by that name, and its `item_ids` may be empty or `0`. **New habbicon offer ...** (right-click a page's empty grid or the page) opens the
habbicons of `habbicons.json` with a price and a search: a click adds an offer named after the habbicon, `item_ids` `0`
and its `habbicon_id`, at the end of the page (one sold already is marked with its offer). **Change price, amount and HC of the N habbicon offers ...** (the same menus) opens the
bulk change for every habbicon offer of the page at once. **Move the N habbicon offers to another page ...** opens the page picker for all of
them. **Copy the N habbicon offers to a page ...** does the same as a copy (each copy sells
the same habbicon). **Sort the N habbicon offers** by name (A to Z or Z to A, by their habbicon's name) or by
price (cheapest or most expensive first) orders them in the places they have. **Delete the N habbicon offers ...** deletes them all (asks first). Undo of a delete
sells the same habbicon again, and a copy of a habbicon offer (copy, paste, Ctrl+drag) sells it too. A chat style offer (the one `chat_bubbles.catalog_item_id` links to a style, or `chat_style_<n>` without furni) shows its bubble from the Octane client on the server
(`src/assets/images/chat/chatbubbles`), or `#<n>` while there is none. Its name in the tooltip and the info box is the bubble's
(`chat_bubbles.name`, else the emulator's own, such as *Chat bubble Dark yellow*), with its style number. **New chat style offer ...** (right-click a page's empty grid or the page) shows the
chat bubbles a new offer can sell: the client's purchasable built-in styles and the hotel's own `chat_bubbles`, not the
system ones (staff, bots, Wired ...). A click adds the `chat_style_<n>` offer at the end of the page, without furni and
at the price set there, and points `chat_bubbles.catalog_item_id` at it (a built-in style gets its row). A style
another offer sells already cannot be chosen. Publish, then `:update_chat_bubbles` in the hotel. Deleting a chat style offer (or its page) sets that `catalog_item_id`
back to 0, so the style is no longer sold; players who bought it keep it. The history entry of the delete keeps each offer's style, so
**Undo** in the Catalogue manager's History points the style back at the offer it brings back (unless another offer
sells that style by then); undoing that undo clears it again. An undo in Octane's Catalog Studio brings the offer back
without its link. The furni names come from `items_base`; a furni whose `public_name`
is only its class name (`wf_trg_cine_skip_camera`) shows the name of the server's FurnitureData.json instead, as the
game does (read once when the window connects; `items_base` is not changed). A description such as
`wf_act_move_furni_towards desc` in the game is Habbo's own: its furnidata has no description for most Wired boxes.

A **front page** (layout `frontpage`, `frontpage4`, ...) holds promotions, not furni: it is locked here (no drops;
its promotions are edited on the Catalogue page). The icons are drawn as the game does, each image pixel on whole
screen pixels at any display scale, so they stay sharp (twice their size in the info box).

Furni are dragged like files in the Asset Explorer:

- onto the **other window**, or onto a **page in either tree**: they move to that page, at the end;
- onto **another furni**: they go in before it, also on the same page (to change the order);
- with **Ctrl** held: a copy goes there, the original stays.

**Pages** are dragged in the tree like folders: onto the middle of a page to put it under that page, onto its top or
bottom edge to put it before or after it (also to change the order), or onto a tab to put it under that root page.
A page never goes under itself or one of its own pages, and nothing goes into a front page.

The **Without offer** tab (after the root pages) lists the furni no offer sells yet (search on the name, class name or
id): drag them onto a page in the other window, or a page in its tree, and each gets an offer there (named after its
class name, at the price set under the list: credits, points and the points type, 3 credits to start with).
**Sorting the pages under a page**: right-click a tab, a page in the tree or the page bar and **Sort the N pages under
it on up to 3 keys ...** puts the pages under that heading in a new order (their `order_num` 1, 2, 3 ...): page name,
internal name, page id, layout, icon number, minimum rank, shown or hidden, on or off, or the order now, each A to Z or
Z to A (low to high or high to low). Undo puts the old order back; Publish shows it in the hotel. Only the pages
directly under it move, not the pages under those. Right-click a tab and **Sort the N tabs on up to 3 keys ...** sorts the tabs
themselves the same way (in the Builders Club explorer too).

**Select all found (N)** under the search (or Ctrl+A over the list) selects every furni the search finds, also the
ones past the first that are shown; drag one of them and all selected furni go along. **Clear** empties the selection;
Ctrl- or Shift-click still adds or takes away one.
A page has the same above its furni: **Find on this page** (the name shown, the class name, the catalogue name or the
offer id) dims what it does not find, and **Select all found (N)** (**Select all (N)** without a search, or Ctrl+A
over the page) selects the offers it finds; drag one of them to move them all (Ctrl to copy), or right-click for the
selection's menu (sort, change price, delete ...). **Clear** empties the selection.

**Right-click** a furni (in a page or on the Without offer tab) and **Edit furni** opens its `items_base` row: every
column of the table as this emulator has it, read from the database (so other columns work too). The `enum('0','1')`
flags (allow_sit, allow_trade ...) are ticks, other enums a list (`type`), numbers and text fields with their column
type next to them (the column's comment on hover); a column that may be NULL has a NULL tick, and `id` stays as it
is. Changed values are marked and checked (whole numbers, decimals, the text length); **Save changes** writes only
those, in one statement. A bundle offers an entry per furni. The emulator reads `items_base` when it starts: restart
it (Tools) or use `:update_items` in the hotel.

The same menu has **Edit offer**: the offer's `catalog_items` row in the same editor (price in credits and points
with their type, amount, page, order, limited series, offer id, extra data, the flags as ticks ...). After a save
the page is read again (also the new page when `page_id` changed); **Publish** shows it in the hotel.

**Right-click a page** (in a tree, on its tab, or on the page bar above its furni) for **Edit page**: the page's
`catalog_pages` row in the same editor (caption and internal name, `page_layout` from the layouts the table allows,
icon, parent, order, minimum rank, visible / enabled / club / VIP as ticks, headline and teaser images, the page texts
in fields of several lines ...). After a save the tree is read again; **Publish** shows it in the hotel.
`icon_image`, `page_headline`, `page_teaser` and `page_special` show their image next to the field and have
**Choose ...**: a picker with every page icon (`c_images/catalogue/icon_<n>.png`, by number) or every catalogue image
(the headlines and teasers), from this computer and the server's `gamedata/c_images/catalogue`, with a search. The
server's images are fetched over the SSH connection as they come into view. A click writes the icon's number, or the
image's name without `.gif` (the client adds it).

The page editor's **Translate texts ...** translates the caption and page texts with Google Translate, as Octane's page
editor does (the same free endpoint the emulator uses; the language they are in is found by itself): only the text
between the HTML tags is translated, so links, images and formatting stay. The translations become changes in the
editor, to check before **Save**.

The offer and page editors keep the rules of Octane's catalogue admin before a save, and say which one is broken: an
offer needs a name and furni ids like `123` or `123:2` that are in `items_base`, an amount of 1 to 10,000, no
negative price, a limited size not below what is sold, a page that exists, and a song id with the soundtrack code for
a `SONG ...` offer; a page needs a caption, a minimum rank of at least 1, a parent that exists and is not one of its
own pages, and `includes` of existing page ids.

The page texts (`page_text1`, `page_text2`, `page_text_details`, `page_text_teaser`) have **HTML ...**: a small HTML
editor with a toolbar (bold, italic, underline, line break, paragraph, link, image, text colours; it wraps the
selection), the HTML, and a preview of what the client shows. Only the HTML both Octane (`SanitizeHtml`, DOMPurify)
and the gameserver's catalogue admin (Jsoup safelist) show is kept: `b i u strong em br p div span a img`; `href`
to http(s), mailto or `#...` (links open in a new tab), or `event:...` for a hotel link (the **hotel link**
button: `event:catalog/open/<page>`, `event:habbopages/<page>`; Octane opens it in the client on the layouts
single_bundle, info_loyalty, the info pages, guild_frontpage, info_illustration, trophies and builders_club_buy, the
others show only its text), images from http(s) only, `class` and `style` with text
properties only (color, background-color, font-weight, font-style, font-size, text-decoration, text-align; no `url()`
or `expression()`). Scripts, event handlers, forms, frames and other tags are taken out, their text stays. The editor
says when something would go and offers **Clean up**; **Use**, and every save of a page, keeps only the safe HTML.

The page menu (right-click a page) also has **New page here** (a page under it, after its sisters, hidden until
you tick visible; its editor opens to name it), **Build page from a furni line ...** (a new page under it with an
offer for every floor and wall furni whose class name starts with a prefix, like `rare_dragonlamp`, optionally only
furni no offer sells yet, at a price you choose: **Find furni** first, then **Build page**), **Sort the furni by name**
(on the page bar: the page's offers in the order of their names; **Undo** puts the old order back) and **Delete page
...** (with its offers, after asking). A page with sub-pages, or with offers with sold limited numbers, is never
deleted: move the sub-pages first, and the record of who has which number stays.

The furni menu has **Delete offer ...** (or **Delete N offers ...** with several selected; the **Delete** key does the
same), after asking; an offer with sold limited numbers is never deleted. The offer editor lists the **furni of the
offer** by name, with **Remove** for one of a bundle, and a search on the name, class name or id of `items_base` to
**Add** furni.

Ctrl-click and Shift-click select several. Every drop is saved at once in one transaction (the page's offers are
numbered again in their new order); **Undo** puts the last drop back. **Publish** makes the emulator load the
catalogue again, as on the Catalogue page.

### Builders Club explorer

**HOTEL → Builders Club explorer** is the same explorer for the Builders Club warehouse: the pages and offers the
emulator loads from `catalog_pages_bc` and `catalog_items_bc`, apart from the normal catalogue. Everything works as
above (two windows, drag and drop of furni and pages, Ctrl to copy, Undo, **Without offer**, Build page, New / Delete
page, Delete offer, Sort by name, the sort on up to 3 keys, **Find on this page** and **Select all found (N)** on a page
and on **Without offer** with Ctrl+A, and the right-click editors, which edit the `_bc` rows). Builders Club offers have
no price: members place them for free, so the info box says *Builders Club* and there is no price to set for new
offers. `builders_club_frontpage` is locked like a front page. **Publish** makes the emulator load both catalogues
again.

### Content

**HOTEL → Content** edits the hotel's plain content tables in the same database, through the same SSH tunnel and
MariaDB login as the Catalogue. Each tab has a list on the left (with a search and **New**) and the row's form on the
right; a changed form says *Not saved yet* until **Save** (or **Add**), **Undo changes** goes back, and **Delete**
asks first. Values are checked before saving (number ranges, text lengths, the table's unique key).

- **Achievements** (`achievements`): name (without `ACH_`: the badge is `ACH_` + name + level, `ACH_RoomEntry1`),
  category, level (each level of a name once), progress needed, reward amount and currency type, score, state
  (0 off, 1 on, 2 archived, 3 off-season, 4 by wired), display method and subcategory. The hotel loads them with
  `:update_achievements` (or a restart of the emulator).
- **Daily tasks** (`daily_tasks`) and **Quests** (`quests`): code (and campaign for quests, unique together), goal
  (pick one of the emulator's goals, or type its enum name), goal data and count, reward, images, order, enabled. The
  emulator reads these only when it starts: **restart the emulator** to load the changes.
- **Polls** (`polls`): title, thank-you message and reward badge, with the poll's **questions** (`polls_questions`)
  under it: order, question, type (1 one answer, 2 several, 3 written), least answers and the options
  `value:label;value:label` (checked, as the emulator fails on an option without `:`). Deleting a poll deletes its
  questions and the answers given (`polls_answers`). The hotel loads them with `:update_polls`.
- **Currencies**: the emulator settings that name the currency types (`seasonal.types`, `seasonal.primary.type`,
  `seasonal.currency.*`, `hotel.marketplace.currency` in `emulator_settings`), each saved on its own, and how many
  players hold each type and how much in all (`users_currency`). The hotel loads them with `:update_config`.
- **Public rooms** (`navigator_publiccats`): the navigator's public categories (name, shown as pictures, visible,
  order: the navigator lists them from the highest order down), with the category's **rooms** (`navigator_publics`)
  under it: room id and visible, each room once per category. Deleting a category removes its room list (the rooms
  stay). **Room categories** (`navigator_flatcats`): caption (the text, or a `${navigator...}` text key), saved
  caption, lowest rank, most users in a room, trading, official, list type (0 list, 1 pictures) and order. A room
  category that rooms still use is not deleted: the page says how many rooms to move first. Both load with
  `:update_navigator`.
- **Pets** (`pet_actions`): pet type, name, offspring type (-1 none) and the happy, tired and random actions, with the
  pet's **breeds** (`pet_breeds`: colours, which colours it uses, club only), **sounds** (`pet_vocals`: when and the
  message; sounds of pet type 0 are said by every pet) and **commands** (`pet_commands`) under it. **Pet commands**
  (`pet_commands_data`): the commands pets can learn, with the level needed, experience and costs. Deleting a pet
  removes its breeds and commands; deleting a command takes it from every pet type. Both load with `:update_pet_data`.
- **Group badges** (`guilds_elements`): the parts of the group badge editor: type (base, symbol, or the base, symbol
  or background colour), number (each type has its own; **New** takes the next free one), image or colour (six hex
  digits for the colours), second image (a symbol in two layers) and enabled. Loaded with `:update_guildparts`, which
  also reloads the badge images.
- **Chat bubbles** (`chat_bubbles`): the hotel's own styles (46 and up): name, permission needed (empty for
  everyone), whether others may override it, whether talking furni react, and the catalogue item that sells it (0 not
  sold). Deleting a style takes it from the players who bought it (`users_chat_styles`). Loaded with
  `:update_chat_bubbles`.
- **Calendar** (`calendar_campaigns`): name, image, start (Unix time), days, lock missed days and enabled, with the
  campaign's **rewards** (`calendar_rewards`) under it: the day (empty: the random pool for the days without their own
  reward; several on one day are picked at random), and what it gives: a furni, credits, duckets, points of a
  currency type, a badge, an item or a subscription (at least one). Deleting a campaign removes its rewards and the
  record of the days opened. Loaded with `:update_calendar`.

Tables that have no id column (`navigator_publics`, `pet_breeds`, `pet_vocals`, `pet_commands`, `pet_commands_data`,
`pet_actions`, `guilds_elements`, `chat_bubbles`) are found by their key values as they were loaded, one row at a time
(`... LIMIT 1`). The reward tracks are not on this page: the hotel edits them itself in the Reward Track window (the
gear tab, permission `acc_rewardtrack`), which reloads them for everyone.

### Logs

**HOTEL → Logs** reads the logs the emulator writes, through the same SSH tunnel and MariaDB login as the Catalogue.
It is read-only: nothing is changed or deleted. Every list shows 200 rows a page, newest first, with **Previous** and
**Next**; player names come from `users` (a removed player shows as `#id`), and times are shown in the time zone of
this computer. A filter can name a player (the exact name: it is looked up first, then the log is searched on the
player's id), a room id where the log has rooms, words (anywhere in the text; `%` and `_` are matched as themselves)
and a date range (**From** and **Until**, `YYYY-MM-DD` with an optional `HH:MM`; a date alone includes that whole
day). Enter in a field or **Search** applies it, **Clear** empties it.

- **Commands** (`commandlogs`): the player, the command, its parameters and whether it worked. Words look in the
  command and the parameters.
- **Room chat** (`chatlogs_room`): the player, who a whisper went to, the room and the message. Click a line to see
  the 10 lines before and after it in the same room, the chosen one marked.
- **Private chat** (`chatlogs_private`): sender, receiver and message; a player filter finds both sides.
- **Currencies** (`logs_economy`): every change of a player's currency: operation, currency type, amount, the balance
  before and after, the item and the context.
- **Purchases** (`logs_shop_purchases`): the catalogue offer bought, how many and what it cost.
- **Permissions** (`permission_audit`): rank and permission changes: who, the action, the target (a player or a
  rank), the subject, the old and new value and how (command or housekeeping). A player filter finds the changes the
  player made and the changes made to them.
- **Staff actions** (`housekeeping_log`): the housekeeping actions of the staff (bans, kicks, room actions) with the
  detail and whether they worked.
- **Room visits** (`room_enter_log`): who entered which room, and when they left (empty while still inside).
- **Name changes** (`namechange_log`) and **Trades** (`room_trade_log`: both players and how many items each gave).

A log table that is not in the database (an older emulator without `logs_economy`, `housekeeping_log` or
`permission_audit`) shows a greyed tab that says so.

### Players

**HOTEL → Players** finds a player and acts on them. It reads through the same SSH tunnel and MariaDB login as the
Catalogue; the changes go to the running emulator over RCON, the way the catalogue is published.

- **Search**: the start of a name (`%` and `_` count as themselves) or an id, 100 players a page, online players
  first and then the ones seen last; **Online only** shows the players in the hotel now.
- **The player**: id, name, rank and its name (`permission_ranks`, or the older `permissions`), motto, look, mail,
  when the account was made and the player was last online, online or not and the room they are in (the room visit
  without a leave time), the home room. The **wallet**: credits, every `users_currency` balance (0 duckets, 5
  diamonds, other types by number) and the club subscription (`users_subscriptions`). The **badges**, the worn ones
  first. The **possessions**: furni by kind (floor, wall, effect, ...) in the inventory and placed in a room, pets and
  bots the same way, and the rooms owned. The last 15 **room visits**, and the **bans** (the active ones in red; an end
  of 0 never ends) and a mute (`users_settings.mute_end_timestamp`). The password hash, the SSO ticket, the remember-me
  token, the secret key and the pincode are never read.
- **Actions (RCON)**: give credits (`givecredits`), give points of a currency type (`givepoints`), give a badge
  (`givebadge`), give furni (`givefurni`), give a pet (`givepet`), give an avatar effect (`giveeffect`), set the rank
  (`setrank`), send an alert (`alertuser`) and disconnect (`disconnect`). Each asks first,
  shows the emulator's answer and reads the player again. Everything but an alert and a disconnect also works for an
  offline player: the emulator writes it to the database, and the player finds it at the next login. The emulator
  keeps its own limits: `rcon.grant.max_amount` (default 1,000,000 a grant) and
  `rcon.setrank.max_rank` (default 12) in its config, and it logs a rank change.
  - **Furni**: an `items_base` id or a classname (`throne`), 1 to 100 copies (`rcon.givefurni.max_amount`). A player
    who is online sees them in the open inventory at once. Only floor and wall furni; the emulator refuses anything
    else by itself. An emulator from before `givefurni` falls back to the housekeeping `user.grant_item`, which takes
    an id only and shows the copies at the next inventory opening.
  - **Pet**: the type (a `pet_actions.pet_type`: 0 dog, 1 cat, 15 horse ...), the breed, a colour of six hex digits
    and a name of 3 to 15 letters or digits, as the shop takes it. The pet inventory limit holds. Monster plants,
    gnomes and leprechauns need more than a type, a breed and a colour and cannot be given here.
  - **Effect**: the effect id, how long one copy lasts once switched on (1 hour to 30 days, or for good) and 1 to 100
    copies, as buying it that many times. A permanent effect stays permanent when timed copies are added later.
- **Housekeeping on the player** (needs the emulator's `housekeeping` RCON command, see [Housekeeping](#housekeeping)):
  kick with a reason, a trade lock (1 hour to 30 days), reset the password (a new random one, shown once), a
  temporary rank (1 hour to a year; the rank before it comes back by itself), give furni (an `items_base` id, 1 to
  100 of it) and set the Habbo Club days (0 ends it). Below the details: the running temporary rank, the
  **sanctions** of the mod tools' ladder, the **accounts on the same IP** (registered or logged in from one of this
  player's IPs; **Open** shows one), the **IP and mail** behind **Reveal**, and the **staff notes** (add and delete).
- **Habbo Club** on the player: how many club gifts they took (the count the emulator uses), which gift and when (from
  `club_gift_claims`, which the gameserver fills since it keeps that record; older gifts are only in the count), and
  their latest HC paydays.

### Housekeeping

**HOTEL → Housekeeping** is the hotel's housekeeping panel (the one in the Octane client) outside the hotel. The lists
come from the database over the same MariaDB login as Players; the actions go to the running emulator over RCON, as
one `housekeeping` command with an `action` (the contract is in the emulator's `docs/rcon-housekeeping.md`). An
emulator without that command says so at the top; the lists still work.

- **Dashboard**: players online and in total, rooms with players and in total, open support tickets, the emulator's
  uptime and version. Without the RCON command it falls back to the database counts.
- **Online**: who is in the hotel now, their rank, the room they are in, IP and since when. A click on a room opens it.
- **Rooms**: search by id, name or owner (without a search: the rooms with players, fullest first). For a room: open
  or close it (doorbell off/on), kick everyone, mute and unmute it, give it to another player (name or id), delete
  it, and change its name, description, maximum players, category, trading and two tags.
- **Hotel**: an alert to everyone online, to staff only, to one player or to one room (signed "-All-in-1 Manager");
  maintenance with a countdown of 0 to 120 minutes and a message, stop the countdown, end maintenance; the emergency
  lockdown (only the highest rank can use the in-hotel panel); and reload content (catalogue, items, navigator,
  permissions, word filter, texts, configuration).
- **Word filter**: every filtered word and its replacement (empty: `bobba`); add, change and remove.
- **Permissions**: every `permission_definitions` row against every rank, searchable; a click steps the value
  (0, 1 and 2 = "in rooms with rights") in the running emulator and the database at once. The emulator refuses a
  change that would lock everyone out of housekeeping.
- **Bans**: the active bans (account, IP, machine) with who gave them, why and until when; **Revoke** lifts one.
- **Support**: the open and picked-up help tickets; reply (and close) or close as resolved, useless or abusive.
- **Soundboard**: the `soundboard_sounds` catalogue: add, edit, enable, order (up/down), delete, and tell the
  emulator to load it again (`updatesoundboard`). A pad is addressed **either** by its class name, which the client
  resolves in the hotel's assets (`gamedata/SoundData.json`, as furniture does), **or** by an address of its own, for
  a clip that lives outside the assets: one of the two is enough, and the usual pad has only a class name. The checks
  are the emulator's own (`SoundboardManager.upsert`): a name of 1 to 64 characters, a class name of up to 64 letters,
  digits, `_` and `-` (stored lowercased, as the emulator stores it, since the client looks the pad up by that name),
  an address of at most 255 characters on the hotel or over http(s), a lowest rank of at least 1 and a cooldown of 0
  to 3600 seconds.
- **Habbo Club**: the **HC payday**. On every payday each HC member gets back a percentage of the credits spent in the
  catalogue since the last one, plus a **streak bonus** for days of HC in a row (the highest step reached counts); an
  offline member gets it at the next login. Set it on or off, the next payday (`YYYY-MM-DD HH:MM:SS`, server time), how
  often (every week, 2 weeks, month, or any `<number> <unit>`), the percentage, the currency (credits, diamonds,
  duckets or a points type), the streak steps, whether spending counts from the start of a new membership, and the
  message (`%amount%` is the payout). A worked example shows what a member would get. **Save** writes
  `emulator_settings` (`subscriptions.hc.payday.*`) and `emulator_texts`, and has the emulator read them again
  (`reloadcontent` config and texts). Under it, the latest paydays (`logs_hc_payday`): who, how long HC, spent, paid,
  and whether it is paid out or waits for the next login.

Every action asks first and shows the emulator's answer. The emulator checks the staff rank, the limits and the
permissions itself, and logs every action. The gameserver also gained the RCON commands `banuser`, `unbanuser` and
`reloadcontent` for the CMS and other tools.

### Hotel view

**HOTEL → Hotel view** edits the landing page players see before they enter a room, through the same SSH tunnel and
MariaDB login as the Catalogue. Four tabs:

- **Widgets**: the five slots of `hotelview_landing_slots` (a missing row is shown as a hidden promotion and added when
  saved). Per slot: shown or not, the type (the 23 types the emulator accepts: promotion, bonus rare, catalogue
  promotion, expiring catalogue page, community goal, daily quest, next limited rare countdown, ...), title, text,
  image, button text and link, progress (0 to 100) and its text. **Options of this type** are the keys of
  `config_json` the client reads for that type (position x/y, second button, catalogue page, featured slot, end date,
  badge and goal code, the "use the emulator's LTD / bonus rare / community goal / daily quest" switches); an empty field
  removes its key. Everything else in `config_json` (such as `voteOptions`) is edited as JSON below them. The JSON must
  be an object of at most 3000 characters (the emulator replaces anything else by `{}`); keys you do not touch are kept
  as they were, and the runtime keys `userVote` and `voteCounts` are never saved. A vote slot shows how many votes are
  cast and can **reset** them (`hotelview_landing_votes`).
- **Scene and Hall of Fame** (`hotelview_landing_settings`, row 1): the background, left, right and drape images and
  their positions (-1 is the client's default place), and the Hall of Fame box: shown or not, its place and what it
  lists (newest players, most time online, highest achievement score, or most of one currency type).
- **News** (`hotelview_news`): add, edit and delete articles (title, text, button text, whether the button opens a page
  in the client or a web page, its link, the image). The hotel shows the ten with the highest ids.
- **Bonus rare and goals**: the `emulator_settings` the widgets read: the bonus rare's furni id and class name, the
  points it costs and their currency type, the concurrent users goal and its badge, and how many players the community
  goal Hall of Fame lists. A setting that is not in the table yet is added.

Saving writes the database; the hotel shows it after a reload. **Reload in the hotel as** sends `:update_hotel_view`
over RCON (`executecommand`) as the online staff player you name: the emulator loads the widgets, scene, news and Hall
of Fame again and refreshes the hotel view of everyone online. The player must be online and may use the command
(`cmd_update_hotel_view`); you can also type the command in the hotel yourself. The settings tab is read by the emulator
at start or with `:update_config`.

### Gamedata

**HOTEL → Gamedata** edits two files in the server's `gamedata/config` over the SSH login (no MariaDB password needed):

- **Furnidata** (`FurnitureData.json`): search floor and wall furni by id, classname or name, and edit the plain fields
  of one (name, description, dimensions, offer id, `canstandon`, ...). Each value keeps its type (a number stays a
  number, true/false stays true/false); lists and objects such as `partcolors`, and fields this editor does not know,
  are kept as they are. An id or classname another furni already uses is refused. **Check items_base** looks the
  classname and sprite id up in the hotel's `items_base` (read only, through the root login's MariaDB socket) and says
  whether they match (otherwise run Fix items_base). **Add copy** adds a new furni as a copy of the one shown, with its
  own id and classname and offer id -1 (Fix offer IDs gives it one); it still needs a furni bundle and an `items_base`
  row of that name.
- **Texts** (`ExternalTexts.json`): search a key or a text, edit a text, add a key, delete a key (after a confirm).

Changes go into an edited copy first; **Save** writes the file. Saving checks first that the file on the server is
still the one that was loaded (its SHA-256: an edit by the emulator or the in-hotel furni editor in the meantime is
never overwritten, load it again instead), copies it to `<file>.bak-<time>` next to it, then writes the new file under
a temporary name in the same folder and renames it over the old one, keeping its owner, group and mode. The JSON is
written back in the file's own layout (one line or its indent, a BOM, a closing newline).

There is no reload command: the emulator watches its furnidata (`items.furnidata.watch.enabled`, on by default) and
sends the changed furni to everyone online by itself. Texts are read by the client when it loads, so players see them
after reloading the hotel page. Octane's `UITexts.jsonc` is not edited here, because it has comments that saving as
JSON would drop; FigureData is not edited either, because its set, part and palette ids depend on each other and a
plain field edit easily breaks avatars.

### Client configuration

**HOTEL → Client configuration** edits the Octane client's settings files on the server (`<Octane>/public/configuration`):
on the left the files with plain names, grouped (**Main**: Connection and assets = `renderer-config.json`, Interface =
`ui-config.json`, Client mode; **Content**: login news, hot looks, infostand backgrounds, pets, advertising, radio
stations, soundboard; **Texts**: the housekeeping and rare values texts; **Other**). A file Octane has an example of but
that is not made yet is marked *not made yet*; one the built client has no copy of, *not served*.

With a newer Octane (`config.jsonc` + `config/`), **Main** lists **Load order** (`config.jsonc`), then **Server**,
**Hotel**, **Features** and **Data tables** (`config/server.jsonc`, `hotel.jsonc`, `features.jsonc`, `data.jsonc`)
in the order the client loads them, each with its example from `config.example/`. Their `// ==== Section ====` comments become
headings in the form, the key comments show as help, and both stay when you save. Once **Update Octane UI** has moved a hotel over, the old
`renderer-config.json` and `ui-config.json` are renamed to `.old` and no longer listed; one put back by hand shows
under **Other**, marked *not loaded*. The newer example names (`client-mode.example.json`, `radio-stations.example.jsonc`,
...) are recognised as well.

- **Settings** shows the chosen file as a form: the sections of `ui-config` (Login screen, Hotel view, Toolbar, ...),
  switches for on/off, number fields, text fields (addresses in a fixed-width font), groups that open, and lists with
  **+ Add** and ✕. The important addresses of `renderer-config` (`socket.url`, `asset.url`, `furnidata.url`, ...) have a
  short help under them. **Search settings** finds a setting by name or value. A changed setting turns blue, with ↺ to
  put it back.
- **Text** shows the file as text, checked while you type (the line and column of a mistake).
- A `.jsonc` file (JSON with comments, such as the radio and soundboard files, or a hotel's own `ui-config.jsonc`) opens
  in the form too: its comments show as help above and beside their settings, and a save from the form keeps them where
  they were (above their setting, after its value, at the top and end of the file) in the file's own indent. A hotel
  that keeps `ui-config.jsonc` or `renderer-config.jsonc` gets one entry for it, with Octane's example.
- When this Octane version's example has settings the file lacks, a bar lists them and **Add them** adds them with
  their example values, in the example's order (your own values and settings stay).

**Save** (or **Make the file** for a new one) first checks the file was not changed on the server since it was loaded,
keeps the old one as `.bak-<time>`, and writes it to `public/configuration` (what the next build uses) and to
`dist/configuration` (what the hotel serves), so players get it when they reload the hotel, without a rebuild.

## Catalogue ripper

**Addons → Catalogue ripper** copies the catalogue of official Habbo or of a retro hotel (Flash or Nitro) through
[G-Earth](https://github.com/G-Realm/G-Earth). It is a G-Earth extension: start G-Earth, log in to the hotel with your
own client through it, then click **Start**. The ripper asks the hotel for the catalogue index and every page (the
normal catalogue and, where the hotel has one, Builders Club), a few per second, the way the client does when you
browse; every other packet passes through unchanged. When G-Earth is not running it offers to download its official
release into `configuration/plugins/catalog-rip/G-Earth/` and start it: `G-Earth-windows-x64.zip` on Windows (started
as administrator: for the Flash client G-Earth edits the hosts file, Windows asks first), `G-Earth-linux-x64.tar.gz`
on Linux, and `G-Earth-mac-x64.zip` on a Mac (`G-Earth.app`, started with `open`; it runs on Apple silicon through
Rosetta).

- **Hotel profiles** give the packet ids. Official Habbo needs none (G-Earth knows them). Built in: Arcturus
  Morningstar (`PRODUCTION-201611291003-338511768`) and Nitro retros. **Detect from the connection** picks one by the
  game server's host, then the client revision, then the client type. Your own profiles are JSON files in
  `configuration/plugins/catalog-rip/profiles/` (**Profiles folder**); one with a built-in profile's name replaces it.
- **Output**, in `Catalog/<hotel>_<time>/` next to the configuration folder: `catalog.json`, Arcturus SQL
  (`catalog_pages.sql`, `catalog_items.sql`), `catalog_manager.sql`, the page images and icons, and `README.txt`.
  A rip that stops early still saves what it read. A rip started from [Nitro retro](#nitro-retro-custom-assets) goes
  into that profile's `custom/<name>/catalogue/` instead, and its `README.txt` gets a NITRO RETRO section that points
  at the download's `gamedata/`. The ripper page shows where a running rip is (waiting for G-Earth, for the hotel,
  ripping).
- **Import into the hotel** (when logged in) opens the [Catalogue](#catalogue) manager's **Merge a rip** with the rip
  folder: the rip is merged into your catalogue (joined pages, new pages under "Imported from <hotel>", offers already
  sold skipped) and, with your furniture bundles folder, the furni interactions are fixed in the same go. Nothing is
  written until **Apply**, and it is recorded in the history. The file `catalog_manager.sql` as the ripper wrote it
  (which replaces the whole catalogue in Replace mode) can still be imported from there. With **Match the furni with
  items_base** the ripper reads the server's items_base (with the saved MariaDB account) so the offers point at your
  furni; offers whose furni is not in items_base are left out and listed in the file.

Use it on hotels whose catalogue you may copy, and keep the pause between pages reasonable: a hotel may disconnect a
client that asks too fast.

## Room ripper

**Addons → Room ripper** copies rooms of official Habbo or of a retro (Flash or Nitro) through G-Earth and imports
them into your hotel as **new** rooms: the floor plan, door, wallpaper, floor and landscape, name, description and
tags, every floor and wall furni in its place with its state, and the **wired** with its settings where the hotel lets
you read them. It shares the Catalogue ripper's G-Earth connection, hotel profiles and furnidata reader.

1. **Capture.** Click **Start**, then walk into the rooms you want with your own client: every room you enter is saved
   as `configuration/plugins/room-rip/captures/<hotel>_<room id>.json` and listed under **Captured rooms**. The capture
   only listens and sends nothing by itself (a packet sent with the id of another client version can make a hotel
   close the connection). The door tile is kept when the hotel sends it (when you open the floor plan editor in that
   room); otherwise it is guessed from the floor plan and shown for you to check. The packet ids come from G-Earth for
   official Habbo, and from the profile for a retro: the built-in Arcturus/Nitro ids are only used when the hotel is
   recognised by its host or client revision, or uses the Nitro client. A Flash retro of another revision needs a
   profile with its room ids in `extra_headers` (the capture says so and sends nothing). A retro needs its
   **furnidata** URL for the class names (official Habbo finds its own).
2. **Read the wired** (optional, in the room you are in). The hotel sends a wired box's settings only to someone who may
   inspect the room's wired: its owner, someone with rights, or everyone when the owner allows it. The ripper opens the
   boxes one at a time (400 ms apart) with *Open* only (Polaris and official Habbo: nothing visible). **Double click
   where Open does not work** (off by default) lets it double click the boxes instead where the hotel does not know
   *Open* or the first box does not answer it: each box's light then **blinks for everyone in the room**. When the
   first box does not answer, it stops and says you may not read the wired there (or, with the option off, that you
   can try again with it). Boxes you open by hand while capturing are kept too.
3. **Import ...** (logged in to your server; the MariaDB account the other database pages use). Choose the **owner** (a
   user of your hotel), the **room name** and, if needed, the **door**. **Preview** shows what the import makes and leaves
   out; **Import** writes it all in one transaction (all or nothing):
   - a new room of that owner, **open to everyone** (no doorbell or password) with the hotel's default trade setting.
     Its **category** is chosen in the preview from the hotel's `navigator_flatcats` a normal user may pick
     (`min_rank` 1, not `public`), the first one by default. The **most users** come from the capture, at most the
     category's `max_user_count` and Polaris' 200; the **chat settings** (mode, bubble width, speed, hearing distance,
     flood protection) come from the capture within the ranges Polaris accepts. A room captured before this version
     has no chat settings: it gets the hotel's;
   - the hotel's model when it has the same floor plan and door, else a custom one (`room_models_custom`,
     `override_model`);
   - the furni, matched with your `items_base` by **class name** (by sprite id when the class name was not known);
     furni you do not have are left out and listed. They become normal items of the owner, **cleaned** of what belongs
     to the other hotel: LTD serials (the item is no LTD here), trophy engravings, group links, ads and badge displays,
     all listed;
   - **valuables are left out** unless you include them: Polaris has no per-furni "not tradeable" mark (trading checks
     only `items_base.allow_trade`), so a copied LTD or rare would be one more tradeable piece in your hotel. A valuable
     is an **LTD** in the capture (it shows a serial); a furni Polaris **redeems for currency** (`CF_`, `CFC_`,
     `CF_diamond_`, `DF_`, `PF_`, `nft_emerald...`); or a furni that can change hands here (`allow_trade`,
     `allow_marketplace_sell` or `allow_recycle` in your `items_base`) which the other hotel's furnidata marks `rare`,
     or which your catalogue sells **only as LTD** or **does not sell** at all. Only offers on pages a player reaches
     count as sold: the page and every parent up to the root enabled, visible and open to rank 1, and no Builders Club
     page (`catalog_mode` BUILDER). A name is sold when any `items_base` row of that name is; a colour variant
     (`name*2`) is a name of its own. The furnidata's rares are known only for rooms captured with the furnidata (the
     preview says when they could not be checked). The preview lists them by class name and reason; tick a group,
     every one of a reason, or **Include all**: an included one becomes a normal, tradeable copy (an LTD keeps no
     serial). A wired box that selected a furni left out points at the others only, and the preview says so;
   - the wired settings that were read, as Polaris' `wired_data`, their furni pointing at the new items. Converted now:
     walks on/off furni, enters room, says something, periodically, at a set time, toggle state, move/rotate, show
     message, teleport, match snapshot (action and condition), furni have users, trigger on furni, reset timers, give
     score and call stacks. Other boxes, and boxes whose settings were not read, come empty and are listed.
**Captured rooms → Open the folder** opens `configuration/plugins/room-rip/captures/`.

**Record every packet (developers).** While capturing, this records every packet between your client and the hotel,
both ways, for building the wired (or anything else) into the emulator. It starts in the **next room you enter**, so
your login (and its SSO ticket) is never in it, and runs until **Stop recording** (or 500,000 packets). Each recording
is a folder in `configuration/plugins/room-rip/packets/<hotel>_<time>/` (**Open the recording**):
- `packets.jsonl`: one packet a line: `t` (ms since the start), `dir` (`out` client → hotel, `in` hotel → client),
  `header`, `name` (from G-Earth's packet info, or the Room ripper's own names), `length` and `hex` (the body);
- `wired.txt`: only the wired packets (box settings, the editor's save packets, opening a box, the box lights),
  readable: the settings decoded where possible and a hex dump with offsets. Open and edit wired boxes with your own
  client while recording to get the save packets too;
- `README.txt`: the hotel, its client and revision, the profile and every known packet name with its id.

The packets the ripper sends itself (opening boxes for **Read the wired**) are in it too. The recording holds
everything sent in those rooms, chat too: share it only with people you trust.

4. **Imported rooms → Undo** removes the room again, but only while it is as it was imported: the room is still in the
   hotel and still of its owner (`rooms.owner_id`), nobody is in it (`rooms.users` is 0; a count left over when the
   emulator stopped is cleared when it starts), its owner is offline (`users.online`; Polaris keeps a room loaded
   while its owner is online), no group has it as its home (`rooms.guild_id`), and every furni that came with it is
   still in it and still the owner's (`items.room_id` and `items.user_id`). Otherwise Undo lists what is in the way
   (furni picked up, moved to another room, traded or given; people in the room; the owner online; a group) and
   removes nothing; furni deleted or recycled since are nobody's, so they do not stop it (they are listed as already
   gone). Then the emulator unloads the room (Polaris does when a room's owner is set again over RCON, saving its
   furni): when it refuses, or does not answer while it may be running (its service or process, or its RCON port
   open), Undo stops; when it is surely not running, nothing has the room loaded and Undo goes on. The room and its
   furni are read again, then one transaction deletes the room only while it is still the owner's with `rooms.users`
   at 0 (else everything is rolled back), deletes the furni that came with it only while they are in the room and the
   owner's, sends furni, bots and pets placed there by others back to their owners' inventories, and drops the room's
   rights, votes and word filter, as Polaris does when a room is deleted; the custom floor plan is dropped once that
   transaction is committed (should that fail, the room is gone anyway and Undo says so). `rooms.users` is a count
   the emulator keeps, so these checks narrow the window for someone entering but cannot rule it out.
   The record of each import is kept in `configuration/plugins/room-rip/imports/`.

Use it on rooms you may copy.

## Settings

**The dashboard's component list** shows what runs on the server, compared with what is newest: the emulator;
**Octane and Octane Renderer** as one row (they depend on each other: both versions are shown, the new commits of both
are counted together, and **Update** updates the renderer first, then Octane, then builds the client); AtomCMS when it is
installed; and the Docker services **Traefik** and, once installed, **Gitea**. For those the check compares the image on
the server with Docker Hub's newest for the same tag (a `HEAD` request of the tag's manifest, which does not count
against Docker Hub's pull limit; `docker buildx imagetools inspect` only when that gives nothing, and to read the newest
version number; nothing is downloaded or changed), shows **NOT CHECKED** with the reason when Docker Hub does not answer
or limits the server's requests, and shows **NEW IMAGE WAITING** when a newer image is downloaded but
the old container still runs (a `docker restart` keeps the image the container was made from; **Update** and
**Restart Traefik** make a new container from it). **Update** runs the matching tool on the Tools page. For Traefik
with a waiting image the button is **Restart** instead: it runs **Restart Traefik**, which makes the new container from
the downloaded image without asking Docker Hub (so it also works while Docker Hub limits downloads), and checks again
afterwards so the row shows the new version.

**Settings** (sidebar, under GENERAL):

- **Look**: Hotel or Professional (see the top of this page).
- **Servers** and **SSH key**: the IP addresses and DNS names of your servers (Add, Remove), with one ticked as the
  default. The login at startup fills in the default and lists the others; it selects the key when you log in with an
  SSH key. Changes are saved right away, and are stored in `configuration/settings.json`, so the encrypted settings backup takes it along.
- **Server layout**: where the hotel lives on the server and who the emulator runs as. The installer installs to these
  places, and the tools, the addons, the Asset Explorer and the dashboard look for everything there:

  | Setting | Default |
  |---|---|
  | Emulator (Polaris clone; it runs from `Emulator/` in it) | `/var/www/emulator` |
  | Emulator account | `emulator` |
  | Emulator logs | `/var/log/emu` |
  | Octane / Octane-Renderer | `/var/www/Octane-UI`, `/var/www/Octane-Renderer` |
  | Gamedata (served on `/gamedata`) | `/var/www/gamedata` |
  | AtomCMS, and **AtomCMS installed**: Detect / Installed / Not installed | `/var/www/atomcms`, Detect |
  | Database backups | `/var/backups/all-in-1` |
  | Hotel database (the tools' database when MariaDB has it, and for new MariaDB passwords files) | `habbo` |

  Under **Web and other services**, for a server that keeps these elsewhere (a part already installed is not moved):

  | Setting | Default |
  |---|---|
  | NGINX hotel site (file; a file in `sites-available` is linked into `sites-enabled`, one elsewhere such as `conf.d` is read as it is) | `/etc/nginx/sites-available/hotel` |
  | NGINX hotel logs | `/var/log/nginx/hotel` |
  | Traefik (compose, `dynamic/` routes, certificates) / Traefik logs | `/opt/traefik`, `/var/log/traefik` |
  | Octane CMS | `/var/www/octane-cms` |
  | Gitea | `/opt/gitea` |
  | CrowdSec | `/opt/crowdsec` |

  **Gamedata layout**, for a hotel whose gamedata has its own structure: where each file and folder is, as a path
  inside gamedata or a full path starting with `/`. The full server path is shown beside each one, and ↺ puts one back.

  | Setting | Standard |
  |---|---|
  | FurnitureData.json, ProductData.json, FigureData.json, FigureMap.json, EffectMap.json, ExternalTexts.json, HabboAvatarActions.json | `config/<name>` |
  | UITexts.jsonc | `config/UITexts.jsonc` |
  | Furniture, furniture icons, clothes, pets, effects, sounds | `furniture`, `icons`, `clothes`, `pets`, `effect`, `sounds` |
  | Images, badges | `c_images`, `c_images/album1584` |

  The editors (gamedata, catalogue images), the imports (custom furniture, default catalogue), the language switches,
  the UI texts, the emulator's badge folders, AtomCMS's badge and texts settings and **Deploy Assets** use these places:
  Deploy Assets sends each downloaded folder (laid out the standard way on this computer) to the folder the layout gives
  it, and each config file to its own place, under its own name. Your client's `renderer-config.json` must point to the
  same places (the Octane UI step only writes the standard ones).

  **Emulator account** is a list of the server's accounts once you are logged in: `root`, the people's accounts and
  the accounts in group `www-data` (where the emulator's account lives), each with a short note. **+ Create a new
  user ...** at the bottom asks for a name and creates it on the server right away as a service account (no login,
  home in `/var/lib/<name>`, member of `www-data`); without a login the name is chosen and the Emulator step creates
  it. An existing account keeps its own home folder for the build's `~/.m2`.
  **Emulator account `root`** works but gets a warning: the emulator, and every plugin in it, could then change
  anything on the server. A normal account (created by the Emulator step) can only touch the hotel's files.
  **AtomCMS installed** decides whether AtomCMS is on the dashboard, in the update check and in **Update AtomCMS**:
  Detect looks for the clone, Installed always lists it (as NOT FOUND when the folder is missing), Not installed leaves it out.
  The values go into scripts that run as root, so only plain absolute paths (letters, digits, `.`, `_`, `-`, `/`),
  Linux user names and simple database names are accepted; system folders such as `/var/www` itself and two parts
  in one folder are refused. A change does not move anything on the server (move the folder yourself, or install
  again). Stored in `configuration/settings.json` under `Layout`.

  **Profiles, for servers laid out differently.** The paths above are the **Default** profile. **New profile** makes
  another one (a copy of the profile shown, e.g. *Test server* with `/home/hotel/Octane`), **Rename** and **Delete**
  manage it; **Profile** chooses which one the page shows and edits (save or undo changes before switching).
  **Which profile each server uses** lists the servers of the login list with a profile for each; a server not set
  uses Default. **Logging in to a server switches every path to its profile**: the status line says so
  (*Server paths: profile Test server.*) and the card shows *In use now*. Saving the profile in use, or giving the
  server you are logged in to another profile, applies at once: the next step or tool uses the new paths, no restart
  needed, and the open database pages (Catalogue, Catalogue explorer, SQL Editor, Players ...) connect again, to the
  profile's **Hotel database**. A hotel database a tool asked you to pick is saved in the profile in use and holds
  only until another profile comes in use. Deleting a profile puts its servers back on Default. Stored in `configuration/settings.json` under
  `LayoutProfiles` (name and paths) and `ServerLayouts` (server → profile); the settings backup includes them.
- **Repository branches**: the branch for Octane-Emulator, Octane, Octane-Renderer and Octane CMS: **main** or **dev**
  (for Octane-Emulator, **main** is its newest release and **dev** its dev branch built on the server; when you are
  logged in, the line under it says what the server runs, a dev build with its commit and that commit's date). This is the
  one choice the whole program follows: the clone steps of Install New Server, **Tools → Update emulator** and
  **Tools → Update Octane UI**, and the update check that counts new commits. A clone that is on another branch is
  switched over (`git fetch` + `git checkout`) the next time it is updated, never silently: the clone step and the
  update check both say so first. A change made on a clone step is saved back here, so the two always agree.
  Stored in `configuration/settings.json` under `Branches`; a repository left on main is not written.
- **Game connection**: **Encrypt the game connection, signed** (on by default). Polaris' websocket encryption with a
  signed hello: `crypto.ws.enabled` and `crypto.ws.signing.enabled` in `emulator_settings` (the emulator is stopped
  while they are written and started again when it ran, and makes its signing key pair at that start), then the
  client the same way (`crypto.ws.enabled`, `crypto.ws.signing.enabled` and Polaris' `crypto.ws.signing.public_key`
  pinned, in `config/server.jsonc` and in what the hotel serves, `dist/configuration`: live when players reload, no
  build needed). It is only turned on for an https hotel (browsers only encrypt on a secure page) with an Octane that
  has these settings (else it stays off and says why: on http, or Update Octane UI first); Polaris and the client are
  always set the same, as a client with encryption on waits for a hello that Polaris only sends with it on. The Octane
  step of Install New Server applies it; changed while logged in it is applied at once (a restart of the emulator
  when Polaris' settings change: players are disconnected for a moment). Off sets both off. Stored in
  `configuration/settings.json` as `WsEncryptionOff` when off.
- **SSH keys**: every key in `configuration/keys`, and **Import a key** for a server: a key file, or paste it. A private
  key (OpenSSH, PEM or PuTTY `.ppk`; it asks for the key's password once to read its public key) is stored as
  `keys/<server>/imported_<type>` with its `.pub`, still protected by its own password. A public key alone is stored as
  `provided_<type>.pub`, for the SSH key step to install for root.

![Settings: servers](public/docs/screenshots/settings-servers.png)

## Debug

**Debug** (sidebar, under TOOLS) follows the server's logs live over the login, newest lines at the bottom:

| Log | What it follows |
|---|---|
| **Emulator** | `<emulator logs>/emulator.log` (Settings → Server layout; `/var/log/emu` by default) |
| **NGINX errors** | `/var/log/nginx/hotel/error.log` and `/var/log/nginx/error.log` |
| **NGINX access** | `/var/log/nginx/hotel/access.log`: every request that reaches the hotel site |
| **Traefik** | `docker logs traefik`: certificates, routing and connection errors |
| **Firewall** | `/var/log/ufw.log` (see the Harden step), or the kernel journal's UFW lines without rsyslog |
| **CrowdSec** | `docker logs crowdsec`: the bans it decides, the hub, the console and the bouncer's connections (see the [CrowdSec](#crowdsec) addon) |
| **Fail2Ban** | `/var/log/fail2ban.log` (see the [Fail2Ban](#fail2ban) addon): failed SSH logins it counted (`Found`), bans (`Ban`) and unbans (`Unban`); the fail2ban journal when there is no log file. Says so when fail2ban is not installed. Type `Ban` in the filter to see only the bans |

It starts with the last lines of the log and then shows what comes in. **Filter** shows only the lines with a text
(for example `BLOCK` or a player's IP), **Pause** holds the view still while lines keep being collected, **Clear**
empties it and **Restart** follows the log again (for example after the connection dropped). The last 5,000 lines are
kept; **Copy log** and Ctrl+C copy them. The log is only followed while the page is on screen: leaving it, or the
connection dropping, stops `tail` / `docker logs` on the server too (the follower runs in a process group of its own,
which is stopped as soon as the SSH channel closes), so nothing keeps running there.

## Tools

The sidebar's **TOOLS** section is for running the hotel. The page shows the server tools, and the settings
backup at the bottom. Without a login the server tools are greyed out, with a **Log in** button above them.

![Tools](public/docs/screenshots/tools.png)

| Tool | What it does |
|---|---|
| **Health check** | one read-only look at the whole server, as green, yellow and red lines: the emulator (and its websocket port: `ws.port` from `emulator_settings`, else from `config.ini`, else 2096), MariaDB, NGINX, PHP-FPM, Docker, Traefik, Fail2Ban and CrowdSec, the hotel site answering where Traefik sends it (127.0.0.1:85, or with a CMS on its own port that port, plus Octane on 127.0.0.1:85/client/; a redirect counts as an answer), disk (yellow from 80 %, red from 90 %), memory, load against the cores, the https certificate (yellow under 21 days, red under 7), the newest database backup in `/var/backups/all-in-1` (yellow when there is none or it is older than 7 days), pending (security) updates, a reboot the system asks for, the firewall, the clock (NTP) and the processor (red without SSSE3/SSE4.1, which the Octane CMS build needs; yellow when the rest of x86-64-v2 is missing; not shown on other architectures). **Camera**: who draws photos, Octane UI's `camera.render.mode` as the hotel serves it (`server` when no file sets it) and the emulator's in `emulator_settings`; red when they differ (the emulator refuses every photo; its **Fix** runs the Camera tool of the client's mode) or when both say `server` but the emulator has none of `camera.render.assets.furniture_dir`, `figure_dir`, `pet_dir` or `room_library` (its **Fix** runs **Camera: server draws**). **Emulator folder**: yellow when it holds what Octane-Emulator does not use, such as Polaris' files after the migration (the same list as **Clean up emulator folder**, with its count and size; its **Fix** runs that tool); left out while Polaris still runs. **RCON**: yellow when the emulator's `config.ini` has no `rcon.secret` (a hotel migrated from Polaris keeps its old `config.ini`), so anything that reaches RCON may have the hotel do anything; its **Fix** runs **Set RCON secret**. Green with a secret, and green without one next to Atom CMS, which sends none; left out while Polaris still runs. **Database schema**: the hotel database against every table and column the emulator reads (its schema contract), red with the missing ones (a migration never ran: restart the emulator), and yellow for tables the emulator's own migrations remove that are still there. Octane-Emulator's old wide `permissions` table is not counted as missing: the emulator takes it apart into `permission_ranks` and `permission_definitions` and then drops it itself. A table a newer migration made that the contract does not list yet is not counted as left over. Octane-Emulator carries its contract inside the program, so installing or updating it keeps a copy of that version's `contract.json` and its migrations' table statements in `/var/www/emulator/Emulator/schema/` (for a release from its source on GitHub, for a dev build from `/var/www/emulator-source`); Polaris' comes from its jar. Without that copy (an emulator installed before this, until **Update emulator** runs) the line is left out. A problem has a **Fix** button that runs the matching tool below (Restart emulator, Create full database backup, Update system, Enable firewall, Clean up emulator folder, Set RCON secret, ...), with its usual question and log. The check runs when the page opens and on **Check again**; nothing on the server is changed. See [Health check and History](#health-check-and-history) |
| **Server status** | opens a page with only the live dashboard (**Back to the tools** at the bottom, or click **Tools** in the sidebar), refreshed every 2 seconds while it is on screen: CPU (with load and cores), memory (and swap), network in/out with a graph that scales between B/s, KB/s and MB/s, uptime, emulator running and players online, disks with how full they are, the users logged in on the server (`who`), and the git branch, commit, date and last change of the emulator, Octane, Octane-Renderer (and AtomCMS), with the emulator's JAR version and the Octane / Renderer package versions. The **Versions** panel also has an **Updates** column: when the page opens (and on **Check for updates**) every clone is fetched and the column says `up to date` or `3 new`, with the newest commit in the tooltip. Everything else is read from `/proc` in one short command per sample; nothing is installed on the server |
| **Emulator & wired** | a live page about the emulator itself, without changing it: its CPU (% of one core and of the server), memory, threads and uptime. **Octane-Emulator**: the CPU of every room shard (`room-shard-N`, which cycle the rooms, their wired included); where the emulator's CPU goes per thread group (rooms and wired, game logic on the `hotel` thread, game connections, database clerks, images, other); and the rooms in the log's `slow room cycle worker= room= took_ms=` warnings and how often a shard `fell behind and dropped cycles` since the last start, with room names, slowest and total time, and the latest warnings. The hotel's own process is the one running in `/var/www/emulator/Emulator`, so a development server's emulator is not mixed in. CPU comes from `/proc/<pid>/task/*/stat`. **Polaris** (before the migration) is shown as before: JVM memory against `-Xmx`, the wired threads (coordinator, shards, heavy-rooms worker), `Slow wired task` warnings, and the full thread names from `jcmd Thread.print`, read only when new threads appear (a thread dump briefly pauses the JVM) |
| **SSH terminal** | a command line on the server in the window, as the Tools login (root with your key): an xterm-compatible terminal (256 colours and truecolor, UTF-8, the alternate screen), so full-screen programs like `nano`, `vim` and `top` work. The terminal follows the window's size, keeps 5,000 lines of scrollback (wheel or Shift+PgUp), and selecting with the mouse + **Ctrl+Shift+C** copies; **Ctrl+Shift+V**, Shift+Insert or the middle button pastes (bracketed, so a pasted script does not run line by line); right-click has Copy / Paste / Select all / Clear scrollback; Ctrl + / − or **A− / A+** change the text size. The session keeps running while you look at other pages; `exit` ends it, **New session** starts another. Under it is the `ssh` command for an SSH client of your own (OpenSSH needs the key in OpenSSH format, PuTTY the `.ppk`) |
| **Restart emulator** | `systemctl restart emulator` and waits until Polaris has loaded (asks first: everyone is disconnected) |
| **Restart MariaDB** | restarts MariaDB and waits until it answers |
| **Restart NGINX** | `nginx -t` first (a broken configuration is not restarted), then PHP-FPM 8.5 and NGINX; checks 127.0.0.1:85 |
| **Restart Traefik** | `docker compose up -d --force-recreate` in `/opt/traefik`: a new container, with the newest downloaded image (a `docker restart` would keep the old one); the routes and certificates stay. Waits for port 80 |
| **Restart all** | MariaDB, emulator, NGINX + PHP-FPM, Traefik, in that order |
| **Clean up emulator folder** | Lists what in the emulator's folders Octane-Emulator does not use, for example Polaris' leftovers after the migration: in `/var/www/emulator/Emulator` everything but `octane-emulator`, `config.ini`, `config.example.ini`, `octane-emulator.source`, the start script `emulator`, `schema/`, `Assets/`, `backups/` (its database copies), `logging/` and the folders `config.ini` or `emulator_settings` name relative to it; in `/var/www/emulator`, while it is still Polaris' git clone (`.git`, `Database`), everything but `Emulator/`. After you confirm the list, it is packed into `/root/emulator-cleanup-<date>.tar.gz` (nothing is removed when that fails or `/root` has no room), then removed; `tar -xzf` on that archive in `/var/www/emulator` puts it back. The emulator keeps running. Not while Polaris still runs. |
| **Set RCON secret** | gives RCON a secret when the emulator's `config.ini` has none: a hotel migrated from Polaris keeps its old `config.ini`, and Octane-Emulator then warns at every start that any program reaching RCON may have the hotel do anything. A long random `rcon.secret` goes into `config.ini` (a backup is made), Octane CMS gets the same as `RCON_SECRET` in its `.env` (and restarts), and the emulator restarts to read it. A secret that is there stays (Octane CMS still gets the same). Next to Atom CMS it sets none: Atom CMS sends no secret, so the emulator would refuse its RCON |
| _Camera on the dashboard_ | The dashboard shows the mode under the Octane UI row ("Camera: browser draws" or "server draws"), read with the versions; in red with a **Fix** button when Octane UI and the emulator disagree or the server is to draw without `camera.render.assets.*`, as in the health check. |
| **Camera: browser draws** | Section **Camera**. Sets `camera.render.mode` to `upload` in Octane UI's configuration (in each of its files that sets it, else `config/features.jsonc`; `ui-config.json` in the old layout; the served copy in `dist/` too, so players get it at their next reload) and in the emulator's `emulator_settings` (which win over `config.ini`), with the emulator stopped while that row changes. The player's browser draws each photo and uploads it. A new install starts this way, and **Update Octane UI** no longer sets it back: it keeps what the configuration says. Not while Polaris still runs. |
| **Camera: server draws** | The same, with `server`: the emulator draws each photo from the room's scene, as the official client does. It needs the bundles the client loads, so the emulator also gets `camera.render.assets.*` pointed at the gamedata (the folders of **Settings → Gamedata layout**): `furniture_dir` (furniture), `figure_dir` (clothes), `figuremap` and `effectmap` (`config/FigureMap.json`, `config/EffectMap.json`), `effect_dir` (effect), `pet_dir` (pets), `room_library` (walls, floors and windows: Octane-Renderer carries them in its source, so this is the folder `/var/www/Octane-Renderer/packages/assets/src/assets/room` with its `room.asset.json` and `images/`, which the emulator reads as it is; a `furniture/room.nitro` or `room.hab` only when that folder is not there) and `effects_dir` (`c_images/Habbo-Stories`, the camera's frames and filters, where Octane-Renderer loads them). Only what is on the server is set; the question lists what is missing, and the tool stops when there is no furniture, clothes, pets or room bundle at all (send them with **Assets → Deploy Assets** first). `sprites_dir` and `wall_colors` have no standard place and stay as they are. The folders photos are kept in (`gamedata/camera`, `camera/thumb`) and `c_images/Habbo-Stories` are made when missing. |
| **Fix visitor IPs** | for a hotel behind Cloudflare whose players show up with a Cloudflare address: gives the emulator (`ws.ip.header.trusted`), NGINX (`/etc/nginx/hotel-real-ip.conf`) and Traefik Cloudflare's current ranges and sets up the weekly refresh (`/var/scripts/CF_Refresh.sh`, `/etc/cron.d/cf-refresh`). Asks first: the emulator restarts when its setting changes, Traefik when its list changes. A hotel set up without Cloudflare gets the advice to run Web access again with Cloudflare on |
| **Firewall rules** | the ufw rules in one dialog, in the order ufw checks them (the first match decides), with what each one is for (SSH from the Harden step, Cloudflare and Traefik from Web access, the websocket proxy) and which ones let this computer in over SSH. Tick rules to remove them, and add rules: ALLOW, LIMIT (rate limited, for SSH), DENY or REJECT, for a port, a list (80,443) or a range (27000:27015), TCP, UDP or both, from anywhere or from an address or network (**From my IP** fills in yours), with a comment. Deny and reject rules go to the top (`ufw prepend`) so they win over the allow rules. Save adds the new rules first and then removes the ticked ones. It refuses a change that would lock this computer out of SSH (the last rule that lets it in on an SSH port, or a deny rule that covers it), and allowing every port from anywhere. Works with ufw off too: the rules take effect when **Enable firewall** switches it on. **Sync Cloudflare IPs** (when the firewall lets only Cloudflare in) downloads Cloudflare's current ranges and makes the Cloudflare rules for 80/443 equal to them: new ranges are added, ranges Cloudflare dropped are removed (the weekly `CF_Refresh.sh` does the same). The Web access step sets the 80/443 rules again the next time it runs |
| **Enable firewall** | switches ufw on with the Harden step's rules: when that step set them up they are switched on again, after checking that every SSH port (and the one you are connected on) is in them, so you cannot lock yourself out; on a server where it never ran, the same rules are set up (SSH rate limited, 80/443 for everyone or only Cloudflare's ranges, everything else closed) |
| **Disable firewall** | `ufw disable` (asks first: every port is reachable again, also the emulator's websocket port 2096). The rules are kept, so Enable firewall switches the same rules on again; for testing a connection problem |
| **CrowdSec whitelist and bans** | for the [CrowdSec](#crowdsec) addon: edit the whitelist (CrowdSec's allowlist and the bouncer's trusted addresses; Traefik reads it without a restart, and bans of whitelisted addresses are lifted) and tick banned addresses to let them in again (the bouncer knows within a minute). Only this server's own bans are listed, not the community blocklist |
| **Whitelist and bans** | for the [Fail2Ban](#fail2ban) addon: edit the whitelist (addresses and networks that are never banned, with **Add my IP**) and tick banned addresses to let them in again. Saving rewrites `/etc/fail2ban/jail.d/all-in-1.local` (checked with `fail2ban-client -t` first) and restarts fail2ban; on a server without fail2ban it points to the addon |
| **Create full database backup** | `mariadb-dump --single-transaction --routines --triggers --events` of the hotel database into `/var/backups/all-in-1/<db>-<time>.sql.gz` (root only; the newest 10 are kept), then downloads it over SFTP to a file you choose (owner-only on Linux/macOS) |
| **Import full database** | uploads a `.sql` or `.sql.gz`, makes a safety backup (`<db>-before-import-<time>.sql.gz`), stops the emulator, recreates the database with its character set and imports (database names in `CREATE DATABASE` / `USE` lines become the hotel's), clears AtomCMS' cache, and starts the emulator, which updates the database to its version. A file that is not a SQL dump is refused before anything changes |
| **Furniture language** | the furniture names and descriptions in another hotel's language (the 9 Habbo hotels): its furnidata is downloaded and converted, the hotel's own furni stay, and `items_base` / `catalog_items` follow it (sprite ids, catalogue items, offer ids), after a safety backup and with the emulator restarted. See [Default catalogue](#default-catalogue) |
| **Import Plus database** | a PlusEMU dump (such as Plus' fresh install) into the hotel database: the reverse of [plus-migrator](https://github.com/plus-emulator/plus-migrator). Choose **Furniture and catalog** or **Furniture only**. It uploads the `.sql` / `.sql.gz`, makes a safety backup (`<db>-before-plus-import-<time>.sql.gz`), stops the emulator, loads the dump into a staging database `plus_import` next to the hotel's, converts, drops the staging database and starts the emulator. See [Import Plus database](#import-plus-database) |
| **Check multiheight** | compares every floor and wall furni in `items_base` that has a `multiheight` with the states of its `.hab` in `gamedata/furniture` (counted as the converter counts interaction modes: the first visualization with animations, its highest animation id + 1). It lists furni with **too many heights** (the last ones show no graphic, e.g. `0.8;2.0;3.0;4.0;5.0` for 4 states), a wrong `interaction_modes_count`, **too few heights** (states that cannot be reached; add the heights by hand, they are not in the `.hab`) and furni without a readable `.hab`. After a yes, too many heights are cut to one per state (the first heights stay) and `interaction_modes_count` is set to match, in one transaction that only changes rows still as they were read; then the emulator restarts. Needs Node.js on the server (installed with Octane) |
| **Recover SQL password** | gives MariaDB's root a new random 32-character password (asks first) and saves it in `configuration/database/<server>/mariadb.txt`; a changed file is kept as `mariadb.txt.bak-<time>`. Changes `root@localhost` (its socket login stays) and `root@'%'` when it exists. When root cannot log in through the socket any more, MariaDB is restarted for a moment with `--skip-grant-tables --skip-networking` to change it and then started normally. Then it tests the new password over 127.0.0.1 and the socket. Without a saved file, the CMS and emulator accounts are read from AtomCMS' `.env` and the emulator's `config.ini`, so the new file is complete. The emulator and AtomCMS use their own accounts and are not affected |
| **Check for updates** | Whether Octane-Emulator has a newer release (or, built from `dev`, how many commits the `dev` branch has after the one the running program was built from: that commit is shown on the dashboard, in the tip of its chip, on the Update emulator tile and in the line under the update tiles, `since abc1234 of 2026-12-01 10:20`; the source folder may be at another commit after a failed build), and a `git fetch` of Octane, Octane-Renderer, Octane CMS and AtomCMS, and per clone how many commits a `git pull` would bring in, with the newest one. The commits are counted against the branch chosen in **Settings → Repository branches**, not against the branch the clone happens to be on, so a clone still on `main` while `dev` is chosen reports what `dev` has and says `main → dev`. AtomCMS has no choice and is counted against its own branch. A fetch only fills the remote branches: no file on the server is changed and the hotel keeps running. The same check runs by itself right after you log in here, and again after an update, so **Update emulator** and **Update Octane UI** say `3 new commit(s)` or `up to date` before you press them |
| **Update system** | `apt-get update`, `upgrade` and `dist-upgrade` (changed configuration files are kept); says when a reboot is needed. The dashboard's **Operating system** row shows the pending updates and runs this tool |
| **Update emulator** | Octane-Emulator's newest release (**main** in **Settings → Repository branches**), downloaded and checked against its SHA-256 when it is newer than the one installed, or the newest commit of its `dev` branch built on the server (**dev**); settings the new `config.example.ini` has and your `config.ini` lacks are added to it with the example's value (your values stay, a `.bak-<date>` copy is made); then a restart, and the result shows old → new version. It also points `items.figuredata.path` at the gamedata layout's FigureData.json (unless you set an `http(s)://` address there; see step 6 of the Octane UI step). Nothing new: nothing is downloaded or built, and the emulator restarts only when `config.ini` got new settings or that path changed. While Polaris still runs the hotel it asks to migrate first |
| **Update Octane UI** | `git pull` of Octane-Renderer and Octane, both on the branch chosen in **Settings → Repository branches** (a clone on another branch is switched over first), then in both `rm -rf node_modules` and `yarn install` with the repository's `yarn.lock` (immutable: the versions CI tested), then the configuration for the site (keeps AtomCMS' `/client` layout), `yarn build` and a test. The configuration step adds the settings a newer `config.example/` has and your `config/*.jsonc` lack (see step 11) |
| **Refresh client cache** | `gamedata.version` set to the current Unix time (see the dashboard): every player's client loads the gamedata again at its next start. Also on the dashboard, and done by itself after deploying assets and updating Octane or the emulator |
| **Sync Octane UI configuration** | Without a `git pull` or a build: fetches the newest `config.example.jsonc` and `config.example/` of Octane's branch (`git fetch` and `git archive`; the code on the server does not change), adds the settings they have and your `config/*.jsonc` lack (also new fields inside a setting that is an object, such as a new `catalog.links` entry), updates a setting still at a default Octane has since changed (a value an older example had, found in Octane's git history; a value you chose stays), rewrites a comment Octane reworded (when yours is still one an older example had; comments you wrote stay), takes out a setting Octane dropped that you never changed (only one no code reads any more, by Octane's `configuration-keys.json`; older names the client still reads stay), does the same for `UITexts.jsonc` (new texts come in, texts and comments you never changed take Octane's new wording, texts Octane dropped that you never changed are taken out, in the language it was installed in) and for `client-mode.json` and, on the old layout, `renderer-config.json` and `ui-config.json` (changed defaults; a setting Octane dropped that you never changed and the code of Octane, and for the old layout's files also of Octane-Renderer, no longer names is taken out), and adds any file `config.example.jsonc` lists that `config.jsonc` lacks, then copies the configuration to `dist/configuration`, so players get it when they reload the hotel. Your own values, comments and settings stay; a changed file is kept as `.bak-<time>` |
| **Update Octane CMS** | `git pull` in `/var/www/octane-cms` on the branch chosen in **Settings → Repository branches** (main or dev; a clone on another branch is switched over first), `.env` brought in line with the new `.env.example` (new settings added, this server's paths such as `AVATAR_*` filled in where empty, then checked; see [Octane CMS](#octane-cms)), `npm install`, `npm run build`, a restart of the `octane-cms` service and a test. Octane and the emulator are not touched |
| **Update AtomCMS** | `git pull` in `/var/www/atomcms`, `composer install`, `php artisan migrate` (an installed AtomCMS only runs the new migrations; its settings and the hotel name stay) and the theme build. Octane is not touched |
| **Update Traefik** | `docker compose pull` and `up -d` in `/opt/traefik`: the newest `traefik:v3` image, and a restart only when it changed (routes, settings and certificates stay; the players are disconnected for a few seconds). When Docker Hub does not answer nothing is changed, and it says so (also for Gitea and CrowdSec) |
| **Update Gitea** | the same for Gitea in `/opt/gitea` (`gitea/gitea:latest`); the repositories and accounts stay. A Gitea set up with `gitea/gitea:1` (stuck at 1.27) is moved to `latest`: `compose.yaml` is changed, a copy of the database is kept as `data/gitea/gitea.db.bak-1.x-<time>` (Gitea cannot go back after it starts on 28), and the old image is removed. A tag you set yourself in `compose.yaml` stays |
| **Update CrowdSec** | the same for CrowdSec in `/opt/crowdsec` (`crowdsecurity/crowdsec:latest`), then the newest detection rules (`cscli hub update` and `upgrade`; CrowdSec restarts only when a rule changed). The bans, whitelist and enrollment stay, Traefik is not restarted and the hotel stays reachable. It also says when Traefik's CrowdSec plugin is older than the one this installer knows (run Addons → CrowdSec again to update it) |

### Import Plus database

**Tools → Import Plus database** converts PlusEMU content for the hotel (Octane-Emulator reads the same tables and interaction names as Polaris), so a Plus database (for example the
`Database/FreshInstall.sql` of PlusEMU) works for the hotel. It is the reverse of
[plus-migrator](https://github.com/plus-emulator/plus-migrator), which goes from Arcturus / Polaris to Plus.

- **Furniture** (`furniture` → `items_base`): furniture the hotel already has (same classname and type) keeps its id and
  settings, so rooms and inventories are not touched. New furniture gets the next free ids and the Polaris
  interaction: Wired boxes by their classname, Plus' renamed types back to the Polaris name (`purchasable_clothing` →
  `clothing`, `crackable_egg` → `crackable`, `pressure_pad` → `pressureplate`, `bb_red_gate` → `battlebanzai_gate_red`
  and so on), and every result is checked against the interactions Polaris registers. A type Polaris does not have
  becomes plain furniture and is listed in the log. Clothing set ids go to `catalog_clothing`; multi-heights and
  vending lists get Polaris' separators.
- **Catalog** (only with **Furniture and catalog**): the normal catalog is replaced by the Plus one. An offer on several
  pages becomes one catalog item per page; bundles become `id;id:amount`; effects, badges, bots and pets become the
  items Polaris sells them as (`avatar_effect<n>`, the badge code, `bot_generic` / `bot_bartender` with the bot's look,
  `a0 pet<n>`). Builders Club pages and the Habbicons shop stay as Polaris has them. Page texts and images go to the
  columns each Polaris layout reads.
- **Safe to run again**: a second run adds nothing new and builds the same catalog, and repairs clothing set ids an
  earlier import wrote with spaces (`3373, 3374`, which Polaris cannot read). When the conversion stops halfway, or
  the emulator does not start with the converted database, the safety backup is put back right away and the emulator
  starts on it.
- **After the import**: the client needs the new furniture in its furnidata and assets (**Deploy Assets**). New
  crackables have no prizes yet (`items_crackable`): until you add them, clicking does nothing. The log lists the
  numbers: furniture added and already there, per interaction rule, and what was left out.

The conversion is `source/crates/remote/sql/plus-to-polaris-furniture.sql` and `plus-to-polaris-catalog.sql`, built into
the program.

**Settings backup** (on the **Settings** page, no server needed): **Export encrypted settings** writes the whole configuration directory
(SSH keys, .ppk files, MariaDB passwords of every server) to one `.aio-settings` file, encrypted with AES-256-GCM
and a key derived from your password (PBKDF2-SHA256, 600,000 rounds). **Import encrypted settings** on another
computer restores it; the settings already there are kept next to it as `configuration.bak-<time>`. A wrong
password or a damaged file changes nothing.

![Server status](public/docs/screenshots/server-status.png)

![Emulator & wired](public/docs/screenshots/emulator-wired.png)

![SSH terminal](public/docs/screenshots/tools-terminal.png)

### Health check and History

![Health check](public/docs/screenshots/health-check.png)

**History** (in the sidebar under TOOLS) keeps every install step and tool you run, with its result and its whole
log, per server: `configuration/history/<server>/<yyyyMMdd-HHmmss>-<title>.log`, a plain text file with a short
header (title, step or tool, outcome, start and end) and the log. The page lists the runs newest first with **DONE**,
**WARNING**, **FAILED** or **ABORTED**; choose **This server**, **All servers** or one server, filter on title,
result or server, and click a run to read its log. The newest 300 runs per server are kept. Dry runs are not
recorded.

![History](public/docs/screenshots/history.png)

## Updating the installer itself

**Moved to Octane-Emulator.** The program now lives in <https://github.com/Octane-Emulator/All-in-1-Manager>, and
version 2.0.41 and later look for updates there. Versions up to 2.0.40 still ask `duckietm/All-in-1-Manager`, so that
repository carries a copy of the 2.0.41 release: an older version updates to it once and from then on follows the new
repository.

**Renamed from All-in-1 Installer.** The repository was `duckietm/All-in-1-installer` and the program
`all-in-1-installer`. Releases carry only the new names (`all-in-1-manager-windows-x64.exe` / `-linux-x64`), so a
version from before the rename no longer finds an update: download the All-in-1 Manager by hand once. Its settings stay: the `configuration`
folder next to the program, or `All-in-1 Installer\configuration` in the user's data folder while that one exists;
files the installer wrote on a server are recognised by both names, and the old history files are still read.

The program checks at startup whether a newer release of <https://github.com/Octane-Emulator/All-in-1-Manager> is out
(releases tagged `rust-v<version>`). When there is one, it says what is new and offers **Update and restart**: the
release file is downloaded next to the running program, the running one is renamed to `<name>.old`, the new one takes
its place under the same name, and the program starts again. **Later** keeps the version you have; the question comes
back at the next start. The `.old` file is removed at that next start. A download that stops early never replaces a
working program.

The check is quiet when there is nothing to do: no internet, a release that is not newer, a draft or pre-release, or
a repository without releases all mean no question is asked. A debug build (`cargo run`) never offers an update.
**About → Check for updates** checks again at any time.

The version it compares is `version` in `[workspace.package]` of `Cargo.toml` against the release's tag. The file it
downloads is `all-in-1-manager-windows-x64.exe` on Windows, `all-in-1-manager-linux-x64` on Linux and
`all-in-1-manager-macos-universal` on a Mac (the program inside the app: it replaces
`All-in-1 Manager.app/Contents/MacOS/all-in-1-manager`).

## Building

Requires Rust (stable, 1.85 or newer) from <https://rustup.rs>. On Linux also the libraries of the window:

```bash
sudo apt-get install -y pkg-config libxkbcommon-dev libgl1-mesa-dev libgtk-3-dev
```

On a Mac the Xcode command line tools are enough (`xcode-select --install`). `cargo build --release -p aio-app` makes
the program for that Mac; `sh source/tools/package-macos.sh` makes the app for both kinds of Mac, as the release does
(it needs `rustup target add aarch64-apple-darwin x86_64-apple-darwin` first).

The quickest way: run the build script in the root of the repository. On Windows double-click **`build.cmd`** for a
menu, or run it in a terminal; on Linux use `./build.sh`:

```
build release      ./build.sh release     # the program to hand out -> public/release/ (with Assets/ next to it)
build fast         ./build.sh fast        # the same, quick to rebuild while you work on it -> public/release/
build dev          ./build.sh dev         # debug build             -> public/dev/
build run          ./build.sh run         # debug build, and start it
build test         ./build.sh test        # all tests
```

`build release` optimises the whole program at once (thin LTO, one codegen unit): the smallest and quickest program,
but after any change it takes about 4 minutes again. `build fast` (`[profile.fast]` in `Cargo.toml`) is just as
optimised per crate but without LTO and with incremental compilation: the first time it builds everything once, after
that a change takes about a minute. Use it while you work on the program, and `build release` for the copy you hand
out. On Windows a Microsoft Defender exclusion for the repository folder (or putting it on a Dev Drive) saves a good
part of every build: Defender otherwise scans each of the thousands of files the build writes in `target\`.

On Windows it needs Visual Studio's "Desktop development with C++" (Rust uses its linker). The same with Python:

```bash
python source/tools/build.py dev               # debug build    -> public/dev/all-in-1-manager(.exe)
python source/tools/build.py release           # release build  -> public/release/ (with Assets/ next to it)
python source/tools/build.py fast              # the same, quick to rebuild -> public/release/
python source/tools/build.py dev --run         # and start it
cargo test --workspace                         # all tests, including the golden files
python source/tools/i18n_keys.py --check       # what the CI checks: keys.json and the eight languages are up to date
```

`public/dev` and `public/release` are where you run the program while developing and the copy you hand out; each
keeps its own `configuration/` (keys, passwords, history) next to the program, and git ignores both. Plain
`cargo build` / `cargo run -p aio-app` work too and leave the program in `target/`.

On Windows both the MSVC and the GNU toolchain work (the GNU one with MinGW, for the icon and version information of
the `.exe`). The installer runs on your own Windows or Linux desktop and connects to the server, so the server itself
needs no GUI.

### Dry run

```bash
all-in-1-manager --dry-run
```

logs in to nothing: every command a step would send to the server (the scripts, what goes over stdin, uploads and
downloads) is shown in that step's log, prefixed with `[dry run]`, instead of being run. Every command "succeeds" with
no output, so the steps take the path of a fresh server. Use it to read exactly what the installer would do.

### Screenshots

`AIO_SCREENSHOT=<file.png>` saves one screenshot of the window and closes it; `AIO_SCREENSHOT_PAGE` picks the page
(`dashboard`, `install`, `cms`, `customcms`, `octanecms`, `gitea`, `fail2ban`, `crowdsec`, `deploy`, `explorer`, `sql`,
`debug`, `tools`, `status`, `doctor`, `history`, `monitor`, `terminal`, `settings`, `about`, `login`),
`AIO_SCREENSHOT_STEP=<n>` the n-th step of that page's wizard, `AIO_SCREENSHOT_LANGUAGES=1` opens the language list, `AIO_SCREENSHOT_CONNECT=1` logs in to the dry run
first (the health check then finds a sample server), and `AIO_SCREENSHOT_THEME=dark|light`,
`AIO_SCREENSHOT_LOOK=hotel|professional` and `AIO_SCREENSHOT_LANG=<code>` set the rest. For example:

```bash
AIO_SCREENSHOT=install.png AIO_SCREENSHOT_PAGE=install AIO_SCREENSHOT_STEP=2 AIO_SCREENSHOT_CONNECT=1 all-in-1-manager
```

The pictures in `public/docs/screenshots` are made this way with the latest release, in English and the light theme
(the dark ones in the dark theme), from a folder whose `configuration/settings.json` lists a few sample servers.

### The golden files

`source/crates/remote/tests/golden/*.txt` (about 350 files) hold the exact text of every script, SQL statement and
file the installer sends to the server, for every install step and tool and their variants (https/http, Cloudflare, a
CMS, a re-run ...). Each step runs its scenarios against the recording server of `aio-remote`, and the test fails
when a single byte differs. The same was done for the terminal emulator (27 screen dumps).

They started as a parity harness: the files were written by the C# installer 1.0.2 itself, by compiling its
`Remote/*.cs` against a recording connection, so that the Rust rewrite could be proved to send the same commands.
That parity is finished and no longer a goal — the installer has moved on, and keeping a command identical to the C#
version would now mean keeping its bugs. The files are regression tests: they say what the installer sends today, so
that a change to one command cannot quietly change another.

When a change to a step is meant to change what it sends, run the tests, **read the diff** in
`target/golden-actual/`, and write the new text over the golden file with:

```bash
AIO_UPDATE_GOLDEN=1 cargo test --workspace
```

The harnesses (`tools/parity`, `tools/parity-terminal`) and the C# sources they compiled are in the git history up to
commit `50dd986`.

### On GitHub

`.github/workflows/ci.yml` tests and builds the program on every push to `main` or `dev` and on every pull request, on
`windows-latest`, `ubuntu-latest` and `macos-latest`, and keeps them as workflow artifacts. The Mac build
(`source/tools/package-macos.sh`) makes one program for Apple silicon and Intel (`lipo`), puts it in
`All-in-1 Manager.app` with its icon and `Info.plist`, signs it ad hoc and zips it.

Every push to `main` makes a release (`.github/workflows/release.yml`), and the version goes up by itself: when the
version in `Cargo.toml` already has a release, the last number is raised (2.0.3 → 2.0.4), the bot commits
`Version 2.0.4` to `main`, and that commit is tested, built and published as `rust-v2.0.4` with
`all-in-1-manager-windows-x64.exe`, `all-in-1-manager-linux-x64`, `all-in-1-manager-macos.zip` and
`all-in-1-manager-macos-universal` (each program with its `.sha256`), the files the update check looks for. A
version you set yourself and that has no release yet (for a bigger step, e.g. 2.1.0) is released as it is. Pushes
that only change the README, the licence or `public/docs` release nothing. After a release, `git pull` brings the
bot's version commit to your copy.

`source/tools/version.py` shows the version and changes it in `Cargo.toml`, `Cargo.lock` and the Windows version
information (`app.rc`) together:

```bash
python source/tools/version.py              # print it
python source/tools/version.py --set 2.1.0  # set your own
```

## Project layout

```
Cargo.toml                       The workspace (version of the program in [workspace.package])
README.md, LICENSE               About the program (this file)
public/                          What you read and run
  docs/screenshots/              The pictures in this README
  dev/, release/                 The program after source/tools/build.py, each with its configuration/ (not in git)
source/                          The code
  tools/                         build.py, version.py, i18n_keys.py (texts to translate), make_icon.py (the program icon)
  Assets/                        Client images packed into the program (Deploy Assets → Images)
  crates/core/                   What lives on this computer
    src/settings.rs              configuration/settings.json: servers, default key, branches, look, layout, language, assets, retros
    src/layout.rs                Paths on the server, the emulator's account and the database name, with their checks
    src/config_dir.rs            The configuration/ folder: keys per server, mariadb.txt, owner-only files
    src/credentials.rs           Generated MariaDB passwords and their file format
    src/keys.rs                  SSH keys: generation (encrypted OpenSSH + PuTTY .ppk v2), public key formats, .ppk reader
    src/backup.rs                Encrypted export / import of the configuration folder (AES-256-GCM, PBKDF2)
  crates/assets/                 Habbo's asset bundles: .hab, .nitro and .asar read and written, and the
                                 conversions to .hab every part of the installer uses (no network, no server)
  crates/remote/                 Everything that happens on the server
    src/server.rs                The Server trait: commands as root, streaming, follow, stdin, SFTP, tunnel, shell
    src/ssh.rs                   The SSH login (russh): password, keyboard-interactive or key, the OS check, sudo -> root
    src/recorder.rs              A Server that records instead of running (dry run, golden tests)
    src/script.rs, prelude.sh    The script runner and the prelude every install script starts with
    src/nginx.rs, php.rs, mariadb.rs, dev_tools.rs, git_clone.rs, emulator.rs, web_access.rs, hotel_site.rs,
    src/octane.rs, harden.rs, ssh_login.rs, root_authorized_keys.rs    The install steps
    src/atom_cms.rs, custom_cms.rs, octane_cms.rs, cms_site.rs, local_ports.rs, gitea.rs, fail2ban.rs, crowdsec.rs
                                 The addons
    src/asset_sync.rs, ui_texts.rs, emulator_assets.rs, gamedata_files.rs   Deploy Assets and the Asset Explorer
    src/sql_session.rs, sql_script.rs  SQL Editor: MariaDB over the SSH tunnel, statements like the mariadb client
    src/server_tools.rs, plus_import.rs, server_status.rs, emulator_monitor.rs, server_users.rs   The Tools page
    sql/plus-to-polaris-*.sql    The Plus → Polaris conversion
    tests/golden/                What the C# installer sends, per scenario; tests/golden_*.rs compare with it
  crates/terminal/               The xterm-compatible terminal emulator of the SSH terminal
  crates/app/                    The window (egui)
    src/gui/                     Theme (Hotel / Professional), icons, widgets, dialogs, log view, step framework, wizard
    src/views/                   One file per page or step (dashboard, login, the steps, addons, tools, settings ...)
    src/update.rs                The update at startup
    assets/i18n/*.json           The translations (English is the key); source/tools/i18n_keys.py lists what is missing
                                 (--check, which the CI runs, only reports and fails; it writes nothing)
```

## Credits

**About** in the sidebar shows the version and the same list.

| | |
|---|---|
| **DuckieTM** | The installer, and the [All-in-1 Converter](https://github.com/duckietm/all-in-1-converter) this look and feel comes from. |
| **Life** | The branch choice (main / dev) for the clone steps and in Settings, the update check for the hotel's repositories, and the installer's own update at startup. The Rust port: one program for Windows and Linux, the window in nine languages, and the dry-run mode. |

## Community

[![Discord](https://img.shields.io/badge/Discord-Join%20our%20community-5865F2?logo=discord&logoColor=white)](https://discord.gg/ErmjWMjZYG)

Need help, want to contribute, or just want to chat?

