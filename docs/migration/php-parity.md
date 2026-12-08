# PHP → Rust parity audit

Audit of the Rust Community Edition (`rust/`) against the PHP app (`src/`),
page by page. "Match" means the behaviour was checked against the PHP source,
not assumed. Everything under **Intentional differences** is a deliberate
choice (almost all are security or architecture fixes); everything under
**Open gaps** is a real difference nobody has decided on yet.

## Matches

| Area | PHP | Rust |
|---|---|---|
| Pages | `index`, `login`, `logout`, `dynamic_qrcode(s)`, `static_qrcode(s)`, `users`, `user`, `read`, `bulk_action` | Same pages at extension-less paths; old `.php` GET URLs 308-redirect; `/read.php?id=` still resolves (printed codes) |
| Dashboard | 4 info boxes, "created in the last week" chart, scan chart, 7-day window | Same boxes and charts (Chart.js 2.x, same options) |
| Visibility | non-super sees own codes + codes with no owner | Same, enforced in the repository |
| Dynamic QR | URL, auto identifier (5-8 chars), enable/disable, scan counter, size 100-1000, ECC L/M/Q/H, fg/bg colours | Same fields and limits; image encodes the resolver URL so target edits never change the image |
| Static QR | 14 types, identical field names per type, identical payload formats (`MATMSG:`, `TEL:`, `GEO:`, `WIFI:`, `MEBKM:`, `otpauth://` ...) | Same (field names diffed against `forms/static/*.php`; payloads checked against `StaticQrcode.php`) |
| Lists | 15 per page, search, order by/dir, bulk download + delete | Same; ordering by Owner / Identifier / Link / Type and static content search added in this audit |
| Delete rule | Super: anything. Others: only codes they own; shared and other users' codes refused with a flash message | Same (added in this audit; bulk delete is all-or-nothing) |
| Users | Super-only page, add/edit/delete, username unique | Same |
| Login | username + password, remember-me cookie (30 days, series + hashed token), generic failure message | Same, plus email login and server-side sessions |

## Intentional differences

1. **Image formats: PNG and SVG only** (PHP offered png, gif, jpeg, jpg, svg, eps). Decided earlier in the domain-model design.
2. **No `saved_qrcode/` folder.** Images are rendered on demand from the stored payload and cached by content hash. The PHP "filename" is now the **label**; downloads come from `/qrcodes/:id/image`. This removes the PHP path-traversal / filename-collision bugs.
3. **Resolver.** A disabled code returns 410 and is *not* counted (PHP counted the scan and returned 200 "Disabled link"). Enabled codes redirect with a 302 (PHP sent a meta-refresh page). HEAD requests are not counted. Only http/https targets are followed.
4. **Edit is ownership-checked** (PHP had no check: any user could edit any code by id). Edit forms can also change colours/size/format; PHP's edit form could not.
5. **Logout is POST + CSRF**; every state-changing request is CSRF-protected; login is rate-limited; legacy bcrypt hashes verify and are upgraded to argon2id on login.
6. **Users.** Passwords must be 8+ characters and are optional on edit (blank keeps the current one; PHP forced re-entry and re-hashed). You cannot delete yourself or demote the last Super. A third role, **Member**, exists (PHP: super/admin only). Imported admins stay Admins.
7. **Owner picking.** Super and Admin can choose the owner of a code (PHP forced non-supers to themselves). Members are always the owner.
8. **Flash wording** differs slightly ("Qr code created" vs "Qr code added successfully!").
9. **Static list "Content" column** is rendered from structured content (PHP stored an HTML fragment).

## Open gaps

1. **Scan graph semantics.** PHP plots, per day, the scans of codes *created* that day (it has no scan log). Rust plots scan *events* per day, which is what the chart is meant to show, but migrated data has no events, so history before the migration is flat zero. "Total Scans" uses the counter and is correct. Decide: keep, or port PHP's behaviour for the chart.
2. **Sidebar** is a flat list; PHP groups "Dynamic Qr codes" / "Static Qr codes" as collapsible trees (List all / Add new). Needs a `parent`/group on `NavEntry`; best done with the Module-trait extraction.
3. **Users link** is hidden for non-supers (PHP showed it and bounced them with a flash message).
4. **Delete-confirmation copy** for dynamic codes (PHP warns the identifier is lost forever) was not carried over.
5. **Static codes created before migration** keep a degraded payload for vCard/event (see `php-importer.md`).
