# QrCodeHost CE developer docs

These docs explain the Rust code in this repository: what is here, how to
get the crates, how to work on them, and what the code provides for the
hosted edition (EE) so that a change does not break it. They are published at
<https://qrcrate.artisanstudio.net/docs/>, next to the
[user guide](https://qrcrate.artisanstudio.net/) and the
[API reference](https://qrcrate.artisanstudio.net/api/) (rustdoc for every
crate).

## What is here

One repository, one Cargo workspace. The Community Edition (CE) is the
`qr-ce` binary; the hosted edition (EE) lives in a private repository and
is built from the same crates, taken from our crate registry, plus its own.

| Crate | Folder | Role |
|---|---|---|
| `qr-core` | `qr-core/` | Domain model and every trait the editions implement (repositories, storage, renderer, entitlements, mail, GeoIP). No SQL, no web framework |
| `qr-web` | `qr-web/` | Web shell: the `Module` trait, composition, sessions, CSRF, flash, layout, `AppState` and `Extensions` |
| `qr-db-sqlite` | `qr-db-sqlite/` | SQLite implementation of the repository traits, with the core schema |
| `qr-storage-fs` | `qr-storage-fs/` | Filesystem cache for rendered images |
| `qr-render` | `qr-render/` | PNG/SVG renderer |
| `qr-mail-smtp` | `mail-smtp/` | SMTP `Mailer` |
| `qr-mod-auth`, `qr-mod-dashboard`, `qr-mod-qrcodes`, `qr-mod-users` | `modules/*` | The panel's modules, used by both editions |
| `qr-mod-hello` | `modules/hello/` | Reference module (not published) |
| `qr-ce` | `qr-ce/` | The CE binary: composes the above over SQLite and the filesystem |
| `qr-import` | `qr-import/` | One-time importer from the PHP app (not published) |

`php/` holds the original PHP application, for reference only.

## Where to go next

- **[Working on the code](contributing.md)**: build, run, test, and what a
  change needs before it is merged.
- **[Using the crates](using-the-crates.md)**: getting the published crates
  from the registry to build on them.
- **[Supporting the hosted edition](hosted-edition.md)**: what the public
  crates provide for EE, and the changes that get rejected because they
  would break it.
- **Architecture**: how the pieces fit together (see the Architecture
  section of the table of contents).
- **Migrating from PHP**: the importer and the parity audit.
- **[Releasing](releasing.md)**: how versions reach the registry.

The table of contents is `docs/SUMMARY.md`; a page must be listed there to
be published.
