# QrCodeHost CE

**QrCodeHost Community Edition** generates, stores and manages dynamic and
static QR codes from a clean, responsive admin panel. It is a rewrite in
Rust of [PHP Dynamic Qr code](https://github.com/giandonatoinverso/PHP-Dynamic-Qr-code)
by Giandonato Inverso: same features and the same
[AdminLTE](https://adminlte.io/) look, rebuilt as a single binary with a
SQLite database and no external QR service.

[LIVE DEMO](https://qrcode.giandonatoinverso.dev/)

username: admin

password: admin

## Documentation

- **[User guide](https://qrcrate.artisanstudio.net/)**: setup,
  configuration, upgrading from the PHP version, using the panel
- **[Developer docs](https://qrcrate.artisanstudio.net/docs/)**:
  architecture, the module system, migration notes, releases
- **[API reference](https://qrcrate.artisanstudio.net/api/)**: rustdoc for
  every crate

The sources are in [`documentation/`](documentation/) (user guide) and
[`docs/`](docs/) (developer docs).

# Features

- Create unlimited QR codes, stored in a database
- Single binary, one SQLite file; Docker compose support
- Multi-account, with 3 roles (Super, Admin, Member)
- Dashboard with statistics on QR codes created and on scans
- Bulk download (zip), bulk delete
- Dynamic QR code
    - Create, modify, and delete QR codes
    - Change the destination at any time; the printed image never changes
    - URL shortener with redirect and scan counting
    - Enable or disable the link redirect
- Static QR code: 14 types
    - Text, Email, Phone, SMS, WhatsApp, Skype, Location, vCard,
      Event/calendar, Bookmark, Wi-Fi, PayPal, Bitcoin, 2FA (one-time password)
- Customization of QR codes
    - PNG or SVG, rendered locally
    - Foreground and background color
    - 4 error correction levels
    - 10 sizes (100 to 1000 px)
- Upgrade path from the PHP version: an importer for its MySQL database,
  and printed `read.php?id=` codes keep working
- Hardened: argon2id passwords, server-side sessions, CSRF protection,
  rate-limited login, optional email for password reset
- Extensible: every part of the panel is a module, and you can add your own

## Setup with docker compose

1. Clone the repository (or download `docker-compose.yml` and `Dockerfile`).
2. Choose the first super user and start the stack:
```bash
ADMIN_USERNAME=admin ADMIN_PASSWORD='choose-a-strong-one' docker compose up -d --build
```
3. Open your browser at http://localhost:8080 and log in with the username
   and password you chose. There is no default password.

Set `BASE_URL` to your public address: it is written into every dynamic QR
code. All settings: [configuration](https://qrcrate.artisanstudio.net/#config).

## Run from source

```bash
ADMIN_USERNAME=admin ADMIN_PASSWORD='a-long-password' DATA_DIR=./data \
cargo run -p qr-ce --release
```

## Using the crates

The crates are published to our own Cargo registry at
`https://qrcrate.artisanstudio.net/index/`, so you can build your own
edition or modules on top of them. See
[Crate registry](https://qrcrate.artisanstudio.net/#registry).

## License

AGPL-3.0. The original PHP version, kept for reference in [`php/`](php/),
is MIT-licensed (see [`php/LICENSE`](php/LICENSE)).
