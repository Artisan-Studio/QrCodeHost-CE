# Migrating from the PHP app: `qr-import`

`qr-import` is a **one-time** tool that copies the data of an existing PHP
deployment (MySQL/MariaDB) into the new Rust app's SQLite database
(`qr-ce`). It reads the old database live and read-only, writes a brand-new
SQLite file, and tells you exactly what it did.

## Who it is for

Operators of the old PHP QR code app who want to move to the Rust Community
Edition and keep their users, their QR codes, and (most importantly) the
already **printed dynamic codes**, which must keep working.

## What you need

* A reachable MySQL/MariaDB server holding the PHP app's database. The old
  app can keep running while you do a dry run.
* A MySQL account that can only `SELECT`. The importer never writes to the
  source, but a read-only account makes that a guarantee:

  ```sql
  CREATE USER 'qr_import'@'%' IDENTIFIED BY 'a-long-random-password';
  GRANT SELECT ON qrcode.* TO 'qr_import'@'%';   -- your database name
  ```
* The `qr-import` binary (`cargo build --release -p qr-import`; the binary is
  `target/release/qr-import`).
* The PHP app's `DATABASE_PREFIX` (`qr_` by default in
  `src/config/environment.php`, empty in the shipped docker-compose). The
  importer detects it when exactly one prefix looks like the app; otherwise
  pass `--prefix` (`--prefix ""` for none).
* Know the time zone of the PHP server (PHP `date()` wrote the timestamps
  in it). Default is `UTC`.
* Text that is already garbled in MySQL stays garbled. The importer reads
  what the database contains. If names such as `Jörg` show up as `JÃ¶rg` in
  the dry-run report, the PHP app's connection charset did not match the
  column charset when the data was written. That is a property of the old
  data (it will look the same in the old app), not something the importer
  introduces. Fix the source or accept it. When you load a SQL dump into a
  scratch server to rehearse, pass `--default-character-set=utf8mb4` to the
  `mysql`/`mariadb` client, or you will create exactly this problem yourself.

## Commands

Always do a dry run first. It reads everything, decides everything, writes
into a transaction and rolls it back, then prints the full report:

```sh
qr-import \
  --mysql-url 'mysql://qr_import:PASSWORD@db-host:3306/qrcode' \
  --sqlite-url sqlite://./data/qrcode.db \
  --source-tz Europe/Berlin
```

Read the report. When you are happy, repeat the same command with `--commit`:

```sh
qr-import --mysql-url '...' --sqlite-url sqlite://./data/qrcode.db \
  --source-tz Europe/Berlin --commit \
  --map-out ./import-map.json --report-json ./import-report.json
```

| Option | Meaning |
|---|---|
| `--mysql-url` | Source (also env `QR_IMPORT_MYSQL_URL`, so the password stays out of `ps`). |
| `--prefix X` | Table prefix. Auto-detected when exactly one table set `<p>users` + `<p>dynamic_qrcodes` + `<p>static_qrcodes` exists. |
| `--sqlite-url` | Target (default `sqlite://./data/qrcode.db`, the `qr-ce` default). Created and migrated like `qr-ce` does at startup. |
| `--source-tz` | IANA zone of the old server's clock (default `UTC`). |
| `--commit` | Actually write. Without it nothing persists (dry run). |
| `--strict` | If any row would be **skipped**, write nothing and exit non-zero. |
| `--skip-degraded` | Skip static codes whose payload cannot be recovered (vCard, event) instead of importing them as plain text. |
| `--map-out FILE` | JSON with `source id -> new id` for users and codes, the preserved dynamic identifiers, and each static code's original PHP type. |
| `--report-json FILE` | The full report as JSON. |

The target must contain **no users and no QR codes** (an empty database,
optionally with the seeded `default` tenant). Otherwise the importer refuses
and says why; nothing is merged. A dry run creates the (empty, migrated)
SQLite file if it does not exist yet, and the second step needs it empty, so
it is safe to run again.

Everything in the target is written in **one transaction**: either all of it
lands or none of it.

## What is migrated, and what is not

| PHP data | New app | Notes |
|---|---|---|
| Users | Users | Bcrypt hash (`$2y$`) copied verbatim. The new login verifies PHP hashes and upgrades them to argon2id at the user's first login. Roles: `super` -> Super, `admin` -> Admin, `user` -> Member (unknown -> Member + warning). |
| Dynamic codes | Dynamic codes | Identifier preserved **exactly** (printed codes depend on it), link, `enable`/`disable` state, scan counter, label, owner, creator, timestamps. |
| Static codes | Static codes (as **Text**) | See "Static codes" below: the payload is rebuilt, the structure is not recoverable. |
| Saved image files | *not imported* | Images are re-rendered on demand by the new app. |
| Sessions, remember-me cookies | *not imported* | Everyone logs in again (and may tick "remember me" again). |
| Per-scan history | *not imported* | The PHP app only kept one counter, so there is nothing to import. The counter is carried over; **no scan events are invented**. The dashboard's per-day chart starts empty. |
| Colours, size, error correction | defaults | PHP never stored them (they only exist inside the saved images). Imported codes use black on white, ECC L, 300 px. Edit a code in the new UI to change them. |
| Formats `jpg` `gif` `eps` | PNG | The new app renders PNG and SVG only (`svg` and `svgbw` become SVG). The report counts how many codes were affected. |

### Cleaning applied to strings

The PHP app stored `filename`, `link` and static `content` after
`htmlspecialchars(..., ENT_QUOTES)`, so they contain `&amp; &lt; &gt; &quot;
&#039;`. The importer decodes exactly these five, once (`&amp;lt;` becomes
`&lt;`, never `<`). Labels are the decoded filenames; links are the decoded
links.

### Dynamic codes

* The decoded link must be an absolute `http`/`https` URL with a host.
  Anything else (`javascript:`, relative, `ftp:`, empty, junk) is **skipped
  and listed** by source id. The new resolver would refuse to redirect to it
  anyway.
* An identifier that is empty, longer than 32 characters or not plain
  letters/digits would never be served by the new resolver: skipped.
* Duplicate identifiers: the lowest source id that is importable wins, the
  rest are skipped and listed. Identifiers differing only by case are both
  kept (the new lookup is exact) with a warning, because the old MySQL
  lookup was case-insensitive.
* State: `enable` -> Enabled, `disable` -> Disabled, anything else ->
  Disabled + warning.
* Printed codes encode `BASE_URL/read.php?id=<identifier>`; the new app
  serves that URL (and the new `/r/<identifier>`). Point your domain at the
  new app and they keep working.

### Static codes (important)

The PHP app did **not** store the encoded payload. For each static code it
built the payload (`sData`), sent it to the image generator and discarded it;
the database only holds an HTML *display* fragment such as
`<strong>Phone number:</strong> 447700900123`. The importer therefore rebuilds
the payload:

| Original type | Result | Payload fidelity |
|---|---|---|
| `text` | Text | **exact**: byte-identical to what was printed |
| `email` `phone` `sms` `whatsapp` `skype` `location` `bookmark` `wifi` `paypal` `bitcoin` `2fa` | Text containing the **original PHP-format payload** (`MATMSG:...`, `TEL:...`, `WIFI:...`) | **reconstructed**: re-assembled from the displayed fields in the PHP format. Exact unless a field itself contains the display template's own markup |
| `vcard`, `event` | Text containing a plain-text rendering of the display (`Full name: ...`) | **degraded**: the real vCard/iCalendar text is not recoverable. The printed image still works; re-creating the code in the new app is recommended. `--skip-degraded` leaves these out instead |

All static codes are imported as the **Text** type, so the scanned payload is
the one above and the original structure (separate email/subject/message
fields, etc.) is not editable. The original PHP type of every code is in the
report and in `--map-out`. A payload that is empty or too large for a QR code
is skipped and listed.

### Users

* Usernames follow the new rules: letters/digits (any script), `.` `_` `-`,
  at most 64 characters, no `@`. Other characters become `_`.
* A legacy username containing `@` **with an email shape** (`bob@example.com`)
  becomes `username = bob_example.com` and `email = bob@example.com`. The
  user can still log in by typing the original string (login accepts a
  username *or* an email, case-insensitively).
* Case-insensitive collisions are resolved deterministically: the lowest
  source id keeps the name, later ones get `_2`, `_3`, ... Every rename is
  listed with the original and the new name; tell those users.
* If two users would get the same email, the later one keeps its (renamed)
  username but no email; this is reported.
* The PHP `users` table has no creation date: users get the import time.

### Ownership, creators, timestamps

* `id_owner` is mapped to the new user id. `NULL` stays `NULL` (shared). An
  owner that no longer exists becomes `NULL` + warning.
* `created_by` is mapped; a creator that no longer exists is recorded as the
  first Super user (lowest id; else the lowest user id) + warning.
* DATETIMEs are naive in MySQL; they are interpreted in `--source-tz` and
  stored as UTC. A time that does not exist (spring-forward gap) is shifted
  past the gap, an ambiguous one (clocks went back) uses the first
  occurrence; both are warned per row. Invalid/zero dates fall back to the
  other timestamp, or to the import time, with a warning.
* PHP's *edit* form overwrote `created_at` with the edit time, so for edited
  PHP codes `created_at` is the last edit, not the creation. It cannot be
  recovered. Also: `updated_at` is a MySQL `TIMESTAMP` that the server
  renders in *its* session time zone, so `--source-tz` should be the zone of
  the MySQL server and PHP server (normally the same).
* Dynamic and static codes had separate id spaces; in the new unified table
  they get new ids in chronological order. Use `--map-out` to translate.

## The report

Printed always (dry run and commit), optionally as JSON. Excerpt of a real
dry run against the test fixture (MariaDB 10.11):

```text
== qr-import report: DRY RUN (nothing was written; pass --commit to import) ==
source time zone: Europe/Berlin   strict: false

                    read  imported  skipped
users                  6         6        0
dynamic codes          6         4        2
static codes           8         8        0

Users renamed (3):
  user #3: "bob@example.com" -> username "bob_example.com", email "bob@example.com" (log in with the original string)  ['@' is not allowed in usernames]
  user #4: "Bob Smith" -> username "Bob_Smith"  [characters other than letters, digits . _ - replaced by '_']
  user #5: "Alice" -> username "Alice_2"  [collides case-insensitively with user #2; numeric suffix added]

Image formats in the source: eps: 1, gif: 1, jpg: 1, png: 6, svg: 2, svgbw: 1
  3 code(s) use jpg/gif/eps/unknown and will render as PNG.

Static payload recovery: degraded: 1, exact: 1, reconstructed: 6
  original types: 2fa: 1, email: 1, location: 1, paypal: 1, phone: 1, text: 1, vcard: 1, wifi: 1

SKIPPED (not imported):
  dynamic duplicate_identifier: 1 issue(s), source ids: #5
      e.g. identifier "Ab3Zk" is already used by dynamic #1; the first one was kept
  dynamic invalid_link: 1 issue(s), source ids: #3
      e.g. link "javascript:alert(1)" is not an absolute http(s) URL

WARNINGS (imported, but check):
  dynamic orphan_owner: 1 issue(s), source ids: #4
  dynamic created_by_fallback: 1 issue(s), source ids: #4
  dynamic nonexistent_local_time: 2 issue(s), source ids: #4
  static static_degraded: 1 issue(s), source ids: #5
  ...
```

"Source ids" are the ids in the PHP tables (dynamic and static ids are
separate). The JSON report lists every issue with `entity`, `kind`,
`severity` (`warning` | `skipped`), `source_id` and message.

## Running the migrated database in Docker

The importer writes an ordinary SQLite file. To serve it from the official
image, mount the directory that contains it at `/data`:

```sh
# 1. Import (as root or any user). Use a directory you will mount.
qr-import --mysql-url mysql://qr_import:...@old-db:3306/qrcode \
          --sqlite-url sqlite:///srv/qr/data/qrcode.db --commit

# 2. The container runs as uid/gid 10001, not root. Give it the directory.
chown -R 10001:10001 /srv/qr/data

# 3. Run. No ADMIN_* needed if a Super user was imported.
docker run -d --name qr -p 8080:8080 -v /srv/qr/data:/data \
           -e BASE_URL=https://qr.example.com qr-ce:latest
```

If step 2 is skipped the container refuses to start and says so:
`/data is not writable by this process ... chown -R 10001:10001 <that path>`.

A dry run (no `--commit`) to a path that does not exist yet works in a
temporary directory and leaves nothing behind.

With the shipped `docker-compose.yml` (named volume `qr-data`), either copy
the file into the volume once, or replace the volume line with a bind mount
(`- /srv/qr/data:/data`).

## After the migration

1. Start `qr-ce` on the new database with `DATABASE_URL=sqlite://./data/qrcode.db`.
2. Set `BASE_URL` to the public URL (the same host the printed codes point
   at, so `/read.php?id=...` hits the new app) and set `ADMIN_USERNAME` /
   `ADMIN_PASSWORD` if the report says no Super user was imported (they are
   only used while the instance has no Super user).
3. **Everyone must log in again** (no sessions or remember-me tokens are
   migrated). Existing passwords keep working; the hash is upgraded on first
   login. Tell the users listed under "renamed".
4. Check a few printed dynamic codes by scanning them, and open
   `/read.php?id=<identifier>` for several identifiers.
5. Re-create vCard/event codes listed as degraded if you need to re-print
   them.
6. Keep the old database and `saved_qrcode/` folder until you are satisfied.

## Rollback

The importer never modifies the source. The target is a new SQLite file:
to start over, delete the file (and its `-wal`/`-shm`) and run again. A
failed or `--strict`-aborted run writes nothing to the target.

## Known limitations

* The MySQL reader was tested against **MariaDB 10.11**. MySQL 8 is expected to work
  (plain `SELECT`s, `SET SESSION TRANSACTION READ ONLY`,
  `START TRANSACTION WITH CONSISTENT SNAPSHOT`) but has not been run.
* The PHP schema is not shipped in the repository. `qr-import/tests/fixtures/php_schema.sql`
  is **reconstructed from the PHP code, not authoritative**. If your tables
  differ (extra/renamed columns, other types) the importer fails with a
  clear SQL error naming the table; it reads only `users(id, username,
  password, type)`, `dynamic_qrcodes(id, id_owner, filename, identifier,
  link, format, state, scan, created_at, updated_at, created_by)` and
  `static_qrcodes(id, id_owner, filename, type, content, format, created_at,
  updated_at, created_by)`.
* Source text must already be valid UTF-8 as the server returns it. If your
  database holds double-encoded text (latin1 bytes labelled utf8, or UTF-8
  loaded through a latin1 client), the importer reproduces it as is; fix it
  at the source first.
* A string typed into PHP that itself contained one of the five entities
  *before* PHP encoded it is decoded correctly (`&amp;amp;` -> `&amp;`);
  data written by other tools without encoding could be decoded wrongly.
* Static payload reconstruction assumes the original text did not contain
  the display template's markup (for example `<br><strong>SSID:</strong> `).
* qr-import links the CE web crates (it reuses their migrations), so the
  binary is larger than strictly necessary. MySQL support exists only in this
  crate; `qr-ce` has no MySQL code.
