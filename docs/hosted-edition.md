# Supporting the hosted edition

The hosted edition (EE) is built from this repository's published crates
plus private ones: its own binary, a Postgres backend, object storage,
billing and domain management. Most of `qr-core`, `qr-web` and the modules
here therefore run in production in a second, multi-tenant product that
this repository cannot see or test.

This page lists what exists here for EE. A change that breaks one of these
is rejected even if CE keeps working, unless it comes with a plan agreed
with the EE maintainers (usually: a version bump and a matching EE
change).

## The rule

The public crates may have **seams**: traits, hooks and neutral data that
EE fills in. CE ships a default for every seam, usually "allow
everything" or "do nothing", so CE behaviour does not depend on them.
The public crates never learn about plans, prices, billing or the domain
service, and never depend on a private crate.

## What EE relies on

### Repository traits and the conformance suite

`qr-core/src/repo.rs` defines `TenantRepository`, `UserRepository`,
`SessionRepository`, `RememberTokenRepository`, `AuthTokenRepository`,
`QrcodeRepository`, `ResolverRepository` and `DomainRepository`. CE
implements them in `qr-db-sqlite`; EE implements them again on Postgres.

- Tenant-scoped methods take a `&TenantContext`, and every query must stay
  scoped by it. CE has only one tenant, so a missing tenant filter passes
  every CE test and leaks data between EE customers. Methods marked
  **PUBLIC** or **PLATFORM-LEVEL** in their doc comments are the only
  exceptions.
- `qr_core::test_support::run_all` (feature `test-support`) is the
  behavioural contract both backends pass. A new or changed repository
  behaviour needs a conformance test there, not only a SQLite test,
  otherwise EE has no way to match it.
- Adding a method to a trait, or changing a signature, breaks EE's build:
  it is a breaking change (see [Versions](#versions)).

### Schema

The core schema lives in `qr-db-sqlite`; EE keeps an equivalent Postgres
schema. A schema change is a new migration, never an edit to a released
one, and it needs a Postgres counterpart in EE. A module that owns tables
declares both through `Migrations { sqlite, postgres }`; leaving
`postgres` empty means the module cannot run in EE.

### `AppState` and `Extensions` (`qr-web`)

`AppState` holds only what both editions have: the repositories, renderer,
artifact storage, entitlements, optional mailer and GeoIP lookup, and
config. EE-only services (the domain-service client, billing) are
registered by the binary in `Extensions` and read with `Ext<T>`, and a
module that needs one checks for it in `Module::startup_check`.

- Do not add a field to `AppState` for one feature: use `Extensions`.
- Do not remove or rename an `AppState` field, or a public `qr-web`
  item (`Module`, `NavEntry`, `PageContext`, `AuthContext`, the layout and
  flash helpers): EE's modules use them.

### The modules

EE composes `qr-mod-auth`, `qr-mod-dashboard`, `qr-mod-qrcodes` and
`qr-mod-users` alongside its own modules. So a module must:

- depend only on `qr-core` and `qr-web` (and helpers such as `qr-render`),
  never on `qr-db-sqlite`, `qr-storage-fs` or `qr-ce` outside
  dev-dependencies;
- reach data only through the repository traits on `AppState`;
- keep its `name()` and the route paths other modules or printed codes use.
  `/r/:identifier` and `/read.php` are printed on paper and can never move.

CE-only behaviour (the PHP URL redirects, embedded assets, SQLite wiring)
belongs in `qr-ce`, not in a module.

### Entitlements

`EntitlementsProvider` (`qr-core/src/entitlements.rs`) answers what an
account may do. CE uses `AllowAll`; EE answers from subscription state.

- The qrcodes module asks it before creating or editing a code
  (`ensure_allowed`, `ensure_room_for_dynamic` in
  `modules/qrcodes/src/common.rs`). A new way to create or edit codes
  must go through the same checks.
- `read_only` freezes creating and editing only. Listing, viewing,
  downloading and deleting keep working.
- `max_dynamic_codes` is checked on create only. Codes above a lowered
  limit stay editable.
- The resolver never consults entitlements.

### The resolver: `ScanNotice` and `TenantStatus`

`ResolverRepository::resolve` returns `Resolved` with the owning tenant's
`notice` and `tenant_status`. CE never sets either, so CE always
redirects, but EE does, and `modules/qrcodes/src/resolver.rs` must keep
handling both:

- `TenantStatus::Suspended`: HTTP 410, no scan recorded.
- `ScanNotice::Delay` / `ClickThrough`: HTTP 200 notice page naming the
  destination's domain, `no-store` and `noindex`; `Delay` redirects through a
  `Refresh` header, `ClickThrough` only through its button. The scan is
  recorded.
- `ScanNotice::None`: the usual 302.

The resolver must stay unaware of *why* a notice is set. Any change to
these outcomes changes what EE customers' printed codes do.

### Domains and host-based resolving

`Domain`, `DomainRepository` and `resolve(host, identifier)` exist for
EE's custom domains. CE has no domains, so all of this is inert there, but
it must keep working:

- A host naming an active domain resolves only codes parked on that
  domain; any other host resolves the instance's own codes, which is all CE
  ever has. Keep passing the request's host to the resolver.
- `DomainRepository::find_active_by_fqdn` is the pre-tenant lookup EE uses
  to route a custom host.
- A code on a domain encodes `https://{fqdn}/{identifier}` (no `/r/`);
  other codes encode `{BASE_URL}/r/{identifier}`. Everything that renders
  or downloads an image gets the payload from the one helper in the
  qrcodes module (`payload_of`, built on `Qrcode::payload_on`). Never build
  a dynamic code's URL anywhere else.
- A code's domain is chosen on create, only from the tenant's active
  domains and only when entitlements allow `custom_domains`; it is never
  changed on edit, since that would change every printed copy.
- `Identifier::RESERVED` (`__check`, `robots.txt`, `favicon.ico`) are paths
  EE serves at the root of custom hosts and can never be identifiers.

### Scan events and privacy

`ScanMeta` (device class, OS, optional country, daily visitor hash) is
built in `qr-web/src/scan.rs`. The raw IP and User-Agent are used there and
dropped; they never reach a repository. The visitor-hash salt rotates daily
and old salts are deleted. A change that stores an IP, a raw User-Agent or
anything that identifies a visitor across days is rejected.

### Hosted-only settings in `Config`

Some `Config` fields exist only so EE can switch on behaviour that CE has no
use for. They are `None` in CE, and nothing is rendered when they are unset:

| Field | Env | What it does |
|---|---|---|
| `manage_domains_url` | `MANAGE_DOMAINS_URL` | "Manage domains" option on the dynamic-code form. |
| `public_home_url` | `PUBLIC_HOME_URL` | "Back to the QR code generator" button on the login page. |
| `analytics_script_src` | `PLAUSIBLE_SCRIPT_SRC` | Plausible tag (`https://` only) in the `<head>` of every page built by `qr-web` (`page`, `bare_page`); `qr_web::layout::analytics` gives the same tags to EE's own page shells. |

With analytics on, views mark key actions in markup and never write
tracking JavaScript: `data-track="Name"` (a form's submit, a link's or
button's click), `data-track-event="Name"` (sent once when the element
appears, for outcomes only the server knows) and `data-track-props` (JSON
custom properties). `qr_web::layout::TRACK_JS` documents the rules. CE's
views carry `Login submitted`, `Code form submitted` (`kind`, `action`,
`type`) and `Code downloaded` (`kind`, `from`). Props never carry personal
data (usernames, emails, hostnames), in line with the scan-event rule above.

### Mail and GeoIP

`Mailer` and `GeoLookup` are optional on `AppState`. Every feature that
uses them must keep working, or switch itself off, when they are `None`.
CE configures a mailer only when SMTP is set and never configures GeoIP.

## Versions

EE depends on released versions from the registry, so it only sees a
change once it is released, and all crates share one version. While
versions are `0.x`, anything that breaks EE's build or behaviour (a trait
or signature change, a removed public item, a changed resolver outcome)
needs a **minor** bump (0.1.z to 0.2.0) and a note to the EE maintainers
before release. Fixes and additions that break nothing are a patch bump.
See [Releasing](releasing.md).

## Before you open a change, check

- [ ] No query lost its `TenantContext` scope.
- [ ] Repository behaviour changes are covered in `qr_core::test_support`.
- [ ] Schema changes are new migrations, and EE has been told.
- [ ] No module depends on `qr-db-sqlite`, `qr-storage-fs` or `qr-ce`.
- [ ] No new `AppState` field for a single feature.
- [ ] Create and edit paths still ask `EntitlementsProvider`.
- [ ] Resolver outcomes for suspension and notices are unchanged.
- [ ] Dynamic code URLs still come only from `payload_of`.
- [ ] No IP or raw User-Agent is stored.
- [ ] Features still work, or switch themselves off, without a mailer or GeoIP.

More background: [Repository structure](architecture/repo-structure.md),
[Tenancy and auth](architecture/tenancy-and-auth.md),
[Module system](architecture/module-system.md).
