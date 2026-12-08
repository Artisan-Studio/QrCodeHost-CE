# Hosted edition: the software plan

Status: **plan**, derived from the lineup in
[`../business/how-not-to-be-evil.md`](../business/how-not-to-be-evil.md)
(Free static without an account; Dynamic; Pro with custom domains and full
analytics; Teams deferred). It lists every change the hosted edition needs,
says which repo each lands in, and orders them. Each phase gets its own
design doc before code.

## The rule that decides where code goes

The public core may grow **seams** (traits, hooks, neutral data) that the
hosted edition fills in. It never learns about Stripe, plans, prices or the
domain service. CE gets a working default for every seam (usually "allow
everything" or "do nothing"), so CE behaviour does not change.

## What we have vs what the lineup needs

| Need | Today | Change |
|---|---|---|
| Static codes without an account | Static codes need login | New public generator (no DB, rate-limited) |
| Signup with email, verification, password reset | CE login only; email optional | Signup flow + an email-sending seam |
| Globally unique login identifiers | Unique per tenant (SQLite) | Postgres schema enforces it platform-wide |
| "Is this account allowed to …?" | Role checks only | `Entitlements` seam in core; billing fills it |
| Monthly + annual subscriptions | none | Billing module (Stripe Checkout, portal, webhooks) |
| Printed codes survive a lapse (rule 1) | Resolver ignores accounts already | Keep it that way; lapse = read-only account |
| Full analytics | Count per day only | Richer, privacy-preserving scan events + analytics pages |
| Custom domains | `domain_id` field + `Domain` design only | Domain module, gRPC to the domain service, host-based resolving, on-demand TLS |
| Multi-instance hosting | SQLite, local cache | Postgres backend; cache stays per instance |
| Abuse handling | none | URL reputation checks, reports, suspension, an operator console |
| No lock-in (rule 2) | PHP importer only | Export, and CE import of that export |
| Marketing, pricing, legal pages | none | Hosted-only public pages |

## Public repo (core + CE) changes

1. **Public static generator.** A module with a public page that renders a
   static code to PNG/SVG in memory: no account, no storage, never a
   redirect through us (rule 5). Per-IP rate limit and payload size cap. CE
   can enable it too; it is off by default there.
2. **`Entitlements` seam** in `qr-core`: a per-tenant answer to "may create
   dynamic codes", "may use custom domains", "analytics level", and
   "read-only (lapsed)". The qrcodes module asks it before create/edit and
   hides what is not allowed. CE's implementation allows everything. Lapsed
   means: list, view and download still work; create, edit and analytics
   are frozen; **the resolver never consults it**.
3. **`Mailer` seam**: send a templated message to an address. CE default:
   none (features that need it stay off). Hosted: an SMTP or provider
   implementation in the private repo.
4. **Signup, email verification and password reset** as core flows behind
   the `Mailer` seam, so CE can switch them on when SMTP is configured.
   Requires the token tables and repository methods for them.
5. **Richer scan events.** Add to each event: device class and OS (parsed
   from the User-Agent, raw string not kept), country (from a GeoIP
   lookup behind a trait; CE default none), and a **daily-rotating hashed
   visitor id** for unique counts. No raw IP is stored. Repository methods
   for aggregations (by day, device, country, unique vs total).
6. **Analytics pages** in the qrcodes module, gated by the analytics level
   from `Entitlements`. CE shows the full version.
7. **`Domain` model and repository traits** in `qr-core` (shape already in
   `tenancy-and-auth.md`), plus resolving by `host` in the SQLite backend
   so CE can serve one custom domain too.
8. **Export** of a tenant's codes (JSON with identifiers, targets, render
   options, static content, scan totals) and **CE import of it**, so rule 2
   is a tested path.
9. **Suspension honoured where it should be**: a suspended tenant (abuse)
   cannot log in and its codes stop resolving. This is the one case a
   printed code may stop working, and only for abuse.

## Private repo (hosted) changes

1. **Repo skeleton**: workspace depending on a tagged public release;
   `qr-hosted` binary composing the CE modules plus the hosted ones.
2. **`qr-db-postgres`**: every repository trait, passing the shared
   `qr_core::test_support` conformance suite; global unique indexes on
   login identifiers.
3. **Billing module**: Stripe Checkout for signup to Dynamic or Pro,
   monthly or annual; customer portal for card changes, plan switches and
   cancellation; webhook handler (signature-verified, idempotent) that
   writes subscription state; the hosted `Entitlements` implementation
   reading that state.
4. **Domains module**: add a domain, show the TXT/CNAME records, verify
   via the existing gRPC domain service, show status. An endpoint the TLS
   terminator asks before issuing a certificate for a hostname (only active
   domains get one).
5. **Abuse**: check targets against a URL reputation service on create and
   edit and periodically; a public "report this code" link on the resolver
   error/interstitial pages; an operator console (platform role above
   tenants) to review reports and suspend tenants.
6. **Hosted public pages**: landing, pricing, static generator page,
   terms, privacy, refund policy.
7. **Account deletion** (GDPR): delete the tenant and its data; cancel the
   subscription.
8. **Operations**: Postgres, load balancer with on-demand TLS, GeoIP data
   updates, backups, monitoring, email sending reputation.

## Phases

| Phase | Delivers | Repos |
|---|---|---|
| 0 | Seams with CE defaults: `Entitlements`, `Mailer`, `Domain` traits, richer scan event shape | public |
| 1 | Private repo skeleton, Postgres backend passing conformance | private |
| 2 | Signup, email verification, password reset | public flows + private mailer |
| 3 | Billing: Checkout, portal, webhooks, entitlements, lapse = read-only | private |
| 4 | Public static generator | public |
| 5 | Analytics: event enrichment, GeoIP, analytics pages | public + private GeoIP data |
| 6 | Custom domains: domain module, gRPC, host resolving, on-demand TLS | public model + private module |
| 7 | Abuse, operator console, export/import, deletion, legal pages | both |
| — | Launch: Free + Dynamic can ship after phase 4; Pro after phase 6 | |

Phases 0–4 are enough to launch Free and Dynamic. Pro waits for 5 and 6.
Abuse handling (7) must be in place before any public launch, even if only
the URL-reputation check and suspension.

## Open decisions

1. **Lapse grace.** Redirects keep working forever after a lapse (rule 1 as
   written), or for a long fixed period (e.g. 12 months) with notice?
2. **Custom domains after a lapse.** Keep serving and renewing certificates
   for a lapsed Pro customer's domain, or fall back to the shared domain
   (which breaks codes printed with their domain)?
3. **Analytics on Dynamic.** Totals and per-day only, with device, country
   and unique visitors on Pro? Or everything on both, with custom domains as
   the only Pro feature?
4. **GeoIP source.** MaxMind GeoLite2 (free, licence requires an account
   and attribution) or a paid database.
5. **Email provider** for verification, receipts and lapse notices.
6. **Where the business docs live.** `docs/business/` is in the public repo;
   move pricing material to the private repo once it exists if it should
   not be public.
