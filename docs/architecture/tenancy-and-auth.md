# Tenancy, users, and sessions

Status: design. This is the largest net-new surface relative to the PHP
app — in particular, sessions must work behind a load balancer, which
the current file-session approach does not.

## Assumptions (V1) — redirect these if wrong

1. **Tenant is 1:1 with a user account in hosted V1.** "No groups, just
   users" means the user is the account and the isolation boundary.
   `Tenant` is still modeled as its own entity so that a future
   "groups/teams" feature can place many users under one tenant without
   a schema rewrite — but in V1 each hosted signup creates one tenant
   containing one user.
2. **CE is multi-user within a single seeded tenant.** A self-hosted
   instance has exactly one tenant (seeded at install, well-known id),
   with super/admin/member users inside it — matching the current app.
   This is where "define owners" stays meaningful.
3. **Platform-operator access (our own staff administering the hosted
   platform across tenants) is out of V1 scope.** Noted as future; it
   will be a role *above* tenants, not one of the within-tenant roles.
4. **Auth lives only on the platform domain.** Customer custom/linked
   domains serve the unauthenticated public resolver (scan -> redirect)
   only and never receive an auth cookie. See the resolver doc (planned).

## Entities

All of these live in `qr-core` (public). None are hosted-only types —
the multi-tenant *behavior* is a property of the Postgres implementation,
not of the model.

```rust
/// Isolation boundary.
/// CE: exactly one, seeded at install (id = well-known constant).
/// Hosted V1: one per customer account.
pub struct Tenant {
    pub id: TenantId,
    pub slug: String,            // CE: "default"; hosted: internal handle
    pub status: TenantStatus,    // Active | Suspended
    pub created_at: DateTime<Utc>,
}

/// Authenticated principal. Belongs to exactly one tenant.
pub struct User {
    pub id: UserId,
    pub tenant_id: TenantId,
    pub username: String,        // unique within tenant
    pub email: Option<String>,
    pub password_hash: String,   // argon2id
    pub role: Role,              // within-tenant role
    pub created_at: DateTime<Utc>,
}

/// Within-tenant role. CE uses all three; hosted V1's single user is
/// always Super of their own tenant.
pub enum Role { Super, Admin, Member }

/// Server-side session, shared via the database so any instance behind
/// the load balancer can serve any request. No sticky sessions assumed.
pub struct Session {
    pub id: SessionId,           // opaque CSPRNG token; stored HASHED
    pub user_id: UserId,
    pub tenant_id: TenantId,     // denormalized from the user for fast scoping
    pub csrf_token: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Remember-me, fixed vs. the PHP app: CSPRNG, hashed at rest,
/// server-side, and shared via the DB so it survives across instances.
pub struct RememberToken {
    pub series_id: SeriesId,     // identifies the token row
    pub user_id: UserId,
    pub token_hash: String,      // only the hash is stored
    pub expires_at: DateTime<Utc>,
}
```

### The request-scoped context

Established once per request, right after the session is loaded, and
passed into every repository and storage call (this is the
`TenantContext` the storage/db doc threads through all traits):

```rust
pub struct TenantContext {
    pub tenant_id: TenantId,
    pub actor: UserId,
    pub role: Role,
}
```

- CE's SQLite impl: `tenant_id` is always the seeded default; the field
  is carried but effectively constant.
- Hosted's Postgres impl: every query is scoped `WHERE tenant_id = $1`
  at the repository layer, so a handler physically cannot read or write
  another tenant's rows even if it forgets to filter.

## Ownership (carried over from the PHP app)

QR codes (and domains) carry an owner:

```rust
pub owner_user_id: Option<UserId>,   // None = shared across the tenant's users
```

- CE (multi-user tenant): a Super/Admin assigns a QR code to any user in
  the tenant, or leaves it unowned (`None`), visible to all users in the
  tenant — same semantics as the current app's `NULL` owner.
- Hosted V1 (one user per tenant): the owner is always that user.

Ownership is always *within* a tenant. Assigning an owner outside the
acting tenant is not expressible — the candidate set comes from the
tenant-scoped user list.

## Login identifier and uniqueness scope

Both username and email are supported as login identifiers — a user logs
in with whichever they set. `email` stays `Option<String>` in the model.

- **CE:** email is optional and stays that way — a self-hoster who
  doesn't want to bother with email just uses a username.
- **Hosted V1:** email is also optional for now. It becomes *required*
  when billing lands (billing needs a deliverable address), enforced as
  a hosted-tier policy at signup — not as a schema constraint, so CE is
  unaffected.

**Uniqueness scope differs by edition, and it matters:**

- **CE** has one tenant, so a login identifier is unique within that
  tenant and the login lookup is naturally tenant-local.
- **Hosted** resolves the identifier *before* a tenant is established
  (each user is their own tenant, so there is no tenant yet at the login
  form). The identifier — username, and email when present — must
  therefore be **globally unique across tenants** on hosted, or "log in
  as bob" would be ambiguous between two customers. The Postgres schema
  enforces this with a platform-wide unique index; the SQLite schema
  enforces it within the single tenant.

**The one pre-tenant repository operation.** Everything in this system
is tenant-scoped through `TenantContext` — except the authentication
lookup, which is precisely the step that *determines* which tenant you
are in. `UserRepository` therefore exposes a single deliberately
unscoped method (e.g. `find_by_login_identifier`) used only by the login
flow; it runs with no `TenantContext`. Immediately after it succeeds, a
`TenantContext` is built from the resolved user and every subsequent
operation is scoped. This is the only sanctioned cross-tenant read, and
isolating it to one named method keeps it auditable.

## Domains are stored per user

Per the V1 spec, custom-domain registration text and linked domains are
stored against the owning user. Only the storage shape is defined here;
DNS verification, certificate issuance, the gRPC call to the domain
service, and the resolver are deferred to the domains doc (planned).

```rust
pub struct Domain {
    pub id: DomainId,
    pub tenant_id: TenantId,
    pub owner_user_id: UserId,       // "stored by user"
    pub fqdn: String,
    pub kind: DomainKind,            // Custom (brought by user) | Linked (managed by us)
    pub status: DomainStatus,        // Pending | Verifying | Active | Failed | Removed
    pub verification_txt: String,    // the TXT record text the user must publish
    pub verified_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}
```

Implemented (`qr-core` model + `DomainRepository`, SQLite backend):

- `fqdn` is stored normalized: lowercase ASCII, no trailing dot, two or
  more labels. IDNs arrive punycoded.
- One live claim per fqdn across all tenants; a `Removed` row frees it.
- The owner must be a user of the tenant, and a Member may only name
  themselves.
- Status changes (`set_domain_status`) are platform-level: the hosted
  verification job makes them. The first move to `Active` stamps
  `verified_at`.
- A dynamic code may be parked (`domain_id`) only on a non-removed domain
  of its own tenant.
- **Resolving:** a request whose `Host` names an `Active` domain resolves
  only the codes parked on that domain, and only for its tenant. Any other
  host resolves the instance-default codes (`domain_id` None). CE has no
  domains, so CE behaves as before for every host. A code parked on a
  domain that is not active resolves nowhere.

Domains are a hosted-tier concern in practice, but the model lives in
`qr-core` so CE can expose a single-domain variant if we want, and so the
hosted module isn't reimplementing core types.

## Sessions behind a load balancer

This is the part with no equivalent in the PHP app.

- **Stateless instances.** No session state in process memory. The
  cookie carries only an opaque random session id; every request loads
  the session row from the shared DB. Any instance behind the LB can
  serve any request, so the LB needs no sticky-session configuration.
- **Only the hash of the session id is stored.** A DB read leak does not
  hand an attacker live session tokens.
- **Cookie flags:** `Secure`, `HttpOnly`, `SameSite=Lax`, path `/`,
  scoped to the platform domain only.
- **Session fixation fix:** the session id is regenerated on login (the
  PHP app reused the pre-login session — a fixation hole).
- **CSRF:** a per-session token, required on every mutating request,
  enforced by middleware. (The PHP app had no CSRF protection at all.)
- **Proxy awareness:** instances sit behind our LB, so scheme/client-IP
  come from `X-Forwarded-Proto` / `X-Forwarded-For`, trusted *only* from
  the LB hop. This feeds secure-cookie decisions, absolute URL building,
  and login rate limiting.
- **Expiry & revocation:** sessions have an absolute `expires_at` and a
  rolling `last_seen_at`; deleting rows is logout-everywhere, which the
  shared store makes possible.

CE uses the identical mechanism against SQLite on a single instance — it
works unchanged, just without the distributed requirement.

## Security fixes baked in (vs. the PHP review findings)

| PHP app                                  | Rewrite                                  |
|------------------------------------------|------------------------------------------|
| Auth check with no `exit` after redirect | Middleware returns before the handler runs |
| `rand()` for ids and remember tokens     | CSPRNG for session ids, remember tokens, QR identifiers |
| bcrypt via `password_hash`               | argon2id                                  |
| Session reused across login              | Session id regenerated on login           |
| No CSRF anywhere                         | Per-session CSRF token, enforced by middleware |
| Plaintext-ish remember token in cookie   | Opaque token, only its hash stored server-side |
| No session expiry/revocation             | Absolute + idle expiry; row deletion revokes |

## Repository traits (added to the storage/db spine)

New traits in `qr-core`, implemented by `qr-db-sqlite` (CE) and
`qr-db-postgres` (hosted), both exercised by the shared `test_support`
conformance suite:

- `TenantRepository` — create/get/suspend; CE seeds the single default.
- `UserRepository` — CRUD, unique-username-within-tenant, role changes.
- `SessionRepository` — create (with regeneration), load-by-hash, touch
  `last_seen_at`, delete (single / all-for-user), purge expired.
- `RememberTokenRepository` — issue, verify-by-series, rotate, revoke.
- `DomainRepository` — per-user CRUD and status transitions (mechanics
  deferred to the domains doc).

Every method takes `&TenantContext`.

## Decisions settled

- **Tenant is 1:1 with a user in hosted V1** (assumption 1 confirmed).
- **`Session` and `RememberToken` are two separate tables** — different
  lifetimes and rotation rules, so they don't share a row.
- **Login identifier: both username and email supported.** Email
  optional in CE and in hosted V1; required on hosted once billing is
  implemented (policy, not schema). Uniqueness is within-tenant for CE
  and global across tenants for hosted (see above).

## Email-link flows (password reset, address verification)

Implemented in `modules/auth` (`email_flows.rs`) and active only when
`AppState::mailer` is `Some`; CE without a mailer has no such routes (404)
and no "forgot password" link on the login page.

- `/forgot-password` answers identically for known and unknown addresses
  (no enumeration) and mails a one-hour `ResetPassword` token. Only
  `hash_token(secret)` is stored. The emailed secret is `{tenant_id}.{random}`
  because a token resolves to a user id only, and a `TenantContext` needs the
  tenant; the prefix is checked against the user row after consumption.
- `/reset-password`: GET shows the form without consuming the token; POST
  checks the password policy first (a typo does not burn the link), then
  consumes the token, updates the hash under an acting `Role::Super` context
  for the user's tenant, and revokes all sessions and remember tokens.
- `qr_mod_auth::send_verification(state, user, base_url)` mails a 48-hour
  `VerifyEmail` token linking to `GET /verify-email`, which stamps
  `email_verified_at`. `POST /resend-verification` (logged in, CSRF) re-sends.
- POST endpoints are throttled per IP and endpoint (`with_mail_throttle`,
  default 10 / 15 min; in-memory, same single-instance limitation as login).
- Links use `Config::base_url`.

## Open questions

- Hosted signup should call `send_verification`; enforcing verified email
  for billing is a hosted policy decision.
