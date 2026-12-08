# QR code domain model

Status: design. Faithful to the current PHP feature set (two kinds, the
same ~15 static content types, the same render options) but restructured
so the rendered image is a derived/cached artifact rather than
authoritative state — which is what removes the filename-driven
path-traversal/collision bug class from the security review.

## The two kinds are different aggregates

| | Dynamic | Static |
|---|---|---|
| What the QR image encodes | a stable resolver URL (`https://<domain>/<identifier>`) | the content itself (vCard text, wifi string, …) |
| Target | editable after printing | baked into the image |
| Scan tracking | yes | no |
| Enable/disable | yes | no |
| Image changes when you edit the target? | **no** (see below) | yes — editing content re-encodes the image |

They share an envelope (ownership, label, render options, timestamps)
but their payloads and behaviors differ enough that the kind-specific
data lives in its own table. One `Qrcode` aggregate in the domain; a
common table plus two 1:1 detail tables in storage (below).

## The aggregate

```rust
// qr-core

pub struct Qrcode {
    pub id: QrcodeId,
    pub tenant_id: TenantId,
    pub owner_user_id: Option<UserId>, // None = shared across the tenant
    pub label: String,                 // human name only; NO filesystem meaning
    pub render: RenderOptions,
    pub kind: QrKind,
    pub created_by: UserId,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub enum QrKind {
    Dynamic(Dynamic),
    Static(StaticContent),
}
```

`label` deliberately replaces the PHP `filename`, which doubled as the
on-disk image name and was the root of the path-traversal and
name-collision bugs. In the new model nothing user-controlled ever
becomes a filesystem path (see "What is stored").

## Dynamic

```rust
pub struct Dynamic {
    pub identifier: Identifier,   // short, CSPRNG; appears in the resolver URL
    pub domain_id: Option<DomainId>, // which parked domain resolves it; None = platform/instance default
    pub target: Url,              // editable redirect destination
    pub state: QrState,           // Enabled | Disabled
    pub scan_count: u64,          // denormalized convenience counter (see Scan tracking)
}
```

- **The image is stable across target edits.** The QR encodes
  `https://<domain>/<identifier>`, not the target. Changing the target
  (or enable/disable) does not change the encoded URL, so a
  already-printed code keeps working — only a color/size/format change
  re-renders the image. This is the whole point of dynamic codes and
  worth guaranteeing explicitly.
- **`domain_id` is the BYOD link.** It ties a dynamic code to one of the
  owner's custom/linked domains (from `tenancy-and-auth.md`), or the
  platform default when `None`. The resolver keys on `(host, identifier)`.
- **Identifier generation** replaces the PHP `rand(5,8)` weak scheme:
  CSPRNG, base62, fixed length sized for ~60+ bits of entropy. Unique
  within its resolving scope (the domain for hosted, the instance for
  CE), enforced by a unique index with generate-and-retry on the
  vanishingly rare conflict.

## Static

A static code's payload is one of ~15 typed contents. Each variant owns
its fields **and** its payload serialization (including the per-format
escaping that the PHP app handled inconsistently — wifi and vCard
special characters are a classic injection/break source).

```rust
pub enum StaticContent {
    Text(Text),
    Email(Email),
    Phone(Phone),
    Sms(Sms),
    Whatsapp(Whatsapp),
    Skype(Skype),
    Location(Location),
    VCard(VCard),
    Event(Event),
    Bookmark(Bookmark),
    Wifi(Wifi),
    Paypal(Paypal),
    Bitcoin(Bitcoin),
    TwoFa(TwoFa),
}

impl StaticContent {
    /// The exact string encoded into the QR. Each variant escapes per
    /// its own format. This is the port of the 15 PHP *Qrcode() builders.
    pub fn payload(&self) -> String { /* per-variant */ }
}
```

Variants, their fields (faithful to the PHP signatures), and the payload
format each produces. **Payload shapes match the PHP app exactly** (verified
against `StaticQrcode.php`) so already-printed codes keep scanning; the port
only fixes escaping and format terminators (`;;`), see the porting notes in
`rust/qr-core/src/model/static_content.rs`:

| Variant | Fields | Payload format |
|---|---|---|
| Text | text | raw text |
| Email | email, subject, message | `MATMSG:TO:…;SUB:…;BODY:…;;` |
| Phone | country_code, phone_number | `TEL:CCNUMBER` (no `+`) |
| Sms | country_code, phone_number, message | `SMSTO:CCNUMBER:MESSAGE` |
| Whatsapp | country_code, phone_number, message | `https://wa.me/CCNUMBER?text=…` |
| Skype | skype_username | `skype:USERNAME?call` |
| Location | latitude, longitude | `GEO:LAT,LNG;` |
| VCard | full_name, nickname, email, website, phone, home_phone, work_phone, company, role, categories, note, photo, address, city, post_code, state | vCard 3.0 block |
| Event | title, start, end, timezone, location, description, url | iCalendar `VEVENT` |
| Bookmark | url, title | `MEBKM:TITLE:…;URL:…;;` |
| Wifi | encryption, ssid, password | `WIFI:T:ENC;S:SSID;P:PASSWORD;;` |
| Paypal | payment_type, email, item_name, item_id, amount, currency, shipping, tax_rate | PayPal checkout URL |
| Bitcoin | address, amount, label, message | `bitcoin:ADDRESS?amount=…&label=…&message=…` |
| TwoFa | algorithm (PHP: `algorithms`), secret, label, issuer | `otpauth://totp/LABEL?secret=…&issuer=…&algorithm=…` |

Stored as `content_type` (the discriminator) + a JSON column holding the
variant's fields — 15 wildly different field sets cannot be typed
columns, and JSON keeps the structured input editable (unlike storing
only the rendered payload string).

Feature-parity note: **Skype** (`skype:` is largely defunct) and
**Paypal** (PayPal's hosted-button URLs have shifted over the years)
will both be ported as-is for backwards compatibility with existing
PHP-app data and printed codes, even though their real-world usefulness
is questionable today.

## Render options and formats

```rust
pub struct RenderOptions {
    pub ecc: Ecc,              // L | M | Q | H   (default L, as PHP)
    pub size_px: u16,          // clamped 100..=1000 (as PHP)
    pub foreground: Rgb,
    pub background: Rgb,
    pub quiet_zone: u8,        // default 2 (as PHP)
    pub format: ImageFormat,
}
```

**Format decision (settled): CE core supports PNG + SVG only.** The PHP
app supported png/jpg/gif/svg/eps, with gif/jpg/eps needing Imagick (a
heavy dependency). PNG + SVG cover every real use (raster + infinitely
scalable vector), need no Imagick, and are trivial with the `qrcode` +
`image` crates. The renderer is behind a trait, so jpg/gif/eps can be
added later if a customer actually needs them, without the sprawl now.

## The renderer is a pure, swappable service

```rust
pub trait QrRenderer: Send + Sync {
    fn render(&self, payload: &str, opts: &RenderOptions) -> Result<Bytes>;
}
```

- One implementation in `qr-core`, backed by the chosen crate. Pure (no
  I/O), so it's trivially testable and the same for CE and hosted.
- Dynamic feeds it `https://<domain>/<identifier>`; static feeds it
  `content.payload()`. Same renderer, two payload sources.
- The PHP app's two generators (external qrserver.com API vs. internal
  chillerlan lib) collapse into this one local renderer — no external
  HTTP call per generation, which also removes the SSRF-ish
  `file_get_contents($url)` path.

## What is stored, and what is derived

Per `storage-and-db.md`: the DB row is the source of truth; the rendered
image is a **cached derived artifact**, never authoritative.

- **Stored:** the envelope, render options, and the payload inputs
  (dynamic: identifier/target/state; static: content_type + content
  JSON). Enough to re-render deterministically.
- **Not stored as truth:** the image bytes. They are produced on demand
  and cached via `ArtifactStorage`, keyed by
  `hash(payload + render_options + format)` — a content hash, with **no
  user-controlled path component**. This is the structural fix for the
  review's path-traversal/collision findings.
- Downloads/zip-export read from the cache (regenerating on miss)
  instead of trusting a stored filename, so the `bulk_action.php`
  unauthenticated file-read class can't recur.

## Scan tracking (a real decision)

The PHP app keeps a single integer counter and increments it in
`read.php`. That cannot produce the per-day scan history the dashboard
displays — so the current dashboard's scan-over-time is effectively not
backed by real data.

For a hosted product where scan analytics is a likely selling point, I
recommend an **append-only `scan_events` table** (id, dynamic id,
tenant_id, scanned_at, and room for coarse UA/referrer/country later),
with the `scan_count` on the dynamic row kept as a denormalized
convenience counter. This makes the dashboard honest and opens real
analytics.

**Settled: event log.** The resolver is the hot path, so each scan
becomes an insert. For V1 a synchronous insert is fine; at hosted scale
we can move scan ingestion off the request path (queue/batch) without
changing the model.

## Editing semantics

- **Dynamic:** editing target/state/label is routine and does **not**
  change the image (identifier is stable). Editing colors/size/format
  re-renders (new cache key). Scan history persists across edits.
- **Static:** editing content changes the payload, so the image changes
  — anyone who scanned a previously printed static code still gets the
  old content. The row id persists; the meaning does not. This is
  inherent to static codes, not a bug; the UI should make it clear that
  editing a static code's content invalidates printed copies.

## Repository traits (added to the spine)

In `qr-core`, implemented by both backends, exercised by the shared
`test_support` conformance suite. All take `&TenantContext` **except the
resolver read**, which is public and keys on `(host, identifier)` — the
QR-code analogue of the login flow's single pre-tenant lookup.

- `QrcodeRepository` — create/get/list/update/delete over the aggregate,
  tenant-scoped, with separate dynamic/static list queries (they surface
  on different pages, as today).
- `ResolverRepository` — `resolve(host, identifier) -> Option<Resolved>`
  (target + state) and `record_scan(...)`. The hot public path; not
  tenant-scoped at the call site because the domain determines the
  tenant.

## Decisions settled

- Dynamic and static are one `Qrcode` aggregate with a `QrKind` payload,
  stored as a common table + two 1:1 detail tables.
- `label` replaces `filename`; no user input ever becomes a path.
- Image is derived/cached, keyed by content hash; DB row is truth.
- Identifier generation is CSPRNG/base62, unique within resolving scope.
- Dynamic image is guaranteed stable across target/state edits.
- **Formats: PNG + SVG only** for CE core (jpg/gif/eps can be added
  behind the renderer later if needed).
- **Scan tracking: append-only event log** + denormalized counter.
- **Skype and Paypal are ported as-is** for backwards compatibility.

## Open questions

- Exact vCard version (3.0 vs 4.0) and whether `photo` is a URL or
  embedded — affects payload size and scannability. Agreed to defer this
  to the porting stage.
