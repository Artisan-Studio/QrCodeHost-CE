# qr-ce: Community Edition binary

Single binary + a data directory. Composes `auth`, `dashboard`, `qrcodes`
and `users` over SQLite and a filesystem artifact cache.

## Run

```sh
cd rust
ADMIN_USERNAME=admin ADMIN_PASSWORD='a-long-password' \
ASSET_DIR=qr-ce/assets DATA_DIR=./data \
cargo run -p qr-ce --release
# http://localhost:8080
```

Docker: `docker compose up -d --build` from `rust/` (see `docker-compose.yml`).

## Environment

| Variable | Default | Meaning |
|---|---|---|
| `DATABASE_URL` | `sqlite://./data/qrcode.db` | SQLite file (created, with its parent dir, if missing) |
| `BIND_ADDR` | `0.0.0.0:8080` | listen address |
| `DATA_DIR` | `./data` | created on start; rendered-artifact cache lives in `DATA_DIR/cache` |
| `ASSET_DIR` | _(compiled in)_ | optional override: a directory containing `plugins/` and `dist/`. When unset or without `dist/`, the assets compiled into the binary are served |
| `ADMIN_USERNAME`, `ADMIN_PASSWORD` | unset | seeds the first Super user **only while none exists**. No default password: without them a fresh instance logs a warning and nobody can log in |
| `SMTP_HOST` | unset | enables outgoing mail (verification, password reset) through this SMTP server. Unset: mail features stay off |
| `SMTP_PORT` | `587` | SMTP port (use 465 with `SMTP_TLS=tls`) |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | unset | SMTP login; used only when both are set |
| `SMTP_TLS` | `starttls` | `starttls` (upgrade, required), `tls` (implicit TLS), or `none` (plaintext; local relays only) |
| `MAIL_FROM` | required with `SMTP_HOST` | sender mailbox, e.g. `QR Crate <noreply@example.com>` |
| `BASE_URL` | `http://localhost` | public URL used in dynamic QR payloads |
| `APP_NAME` | `Qrcode Generator` | brand/title |
| `COOKIE_SECURE` | true iff `BASE_URL` is https | `Secure` cookie flag |
| `TRUST_PROXY` | `false` | honour `X-Forwarded-For/Proto`; only behind a proxy that overwrites them |
| `SESSION_TTL_HOURS` / `SESSION_IDLE_TTL_MINUTES` / `REMEMBER_TTL_DAYS` | 12 / 120 / 30 | session lifetimes |
| `HTMX_SRC` | `/dist/js/htmx.min.js` | htmx script URL |
| `UI_LAYOUT` | `sidebar` | `sidebar` (AdminLTE sidebar) or `topnav` (dark top bar: links, dropdowns for groups, user menu) |
| `RUST_LOG` | `info,tower_http=info` | tracing filter |

## Startup

1. create `DATA_DIR`, connect SQLite
2. migrate: the backend's core schema first (`qr_db_sqlite::migrations()`,
   recorded under its plain version), then each module's SQLite migrations in
   composition order (recorded as `module:version`). One bookkeeping table,
   so nothing is applied twice.
3. ensure the default tenant, seed the Super user if none exists
4. serve; SIGINT/SIGTERM drain connections; expired sessions are purged hourly

## Assets (`assets/`)

Only what `qr-web`'s layout references, copied from the PHP app's
`src/plugins` and `src/dist` (AdminLTE 3.0.5, jQuery 3.4.1, Bootstrap 4,
Font Awesome free, Chart.js 2.9.3, colorpicker, daterangepicker,
OverlayScrollbars); upstream license banners are kept in the files.
`dist/js/htmx.min.js` is htmx 2.0.4 (0BSD, see `dist/js/htmx.LICENSE`),
vendored from the npm package: `npm pack htmx.org@2.0.4` and copy
`package/dist/htmx.min.js`. If it is missing the app still works, minus
HTMX-enhanced interactions (a warning is logged at startup).
The shell also links Google Fonts over the network; offline it falls back to
system fonts.

## Tests

`cargo test -p qr-ce`: the whole app in-process on a temp SQLite DB.

## Old PHP URLs

`LegacyPhpModule` permanently redirects (HTTP 308, GET only) the PHP app's
page URLs so bookmarks survive a migration, keeping the query string:
`users.php`, `user.php`, `index.php`, `login.php`, `dynamic_qrcodes.php`,
`dynamic_qrcode.php?edit=true&id=N`, `static_qrcodes.php`, `static_qrcode.php`
(`?type=wifi` maps to `/static_qrcode/new/wifi`). `logout.php` and
`authenticate.php` redirect to `/` and `/login`.

Not redirected, on purpose: `read.php?id=` is a real route (printed QR codes
encode it), and POST endpoints (`authenticate.php`, `bulk_action.php`, form
posts) cannot map onto the CSRF-protected handlers. Remove
`LegacyPhpModule` from `modules()` if you do not want the redirects.
