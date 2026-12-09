-- Timestamps: RFC3339 UTC text, fixed width ("%Y-%m-%dT%H:%M:%S%.6fZ"), so
-- lexicographic order == chronological order and substr(x,1,10) is the UTC day.

CREATE TABLE tenants (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    slug       TEXT NOT NULL UNIQUE,
    status     TEXT NOT NULL CHECK (status IN ('active', 'suspended')),
    created_at TEXT NOT NULL
);

CREATE TABLE users (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id     INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    username      TEXT NOT NULL,
    username_lc   TEXT NOT NULL,
    email         TEXT,
    email_lc      TEXT,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL CHECK (role IN ('super', 'admin', 'member')),
    created_at    TEXT NOT NULL
);
-- Case-insensitive uniqueness (lowercased in Rust, full Unicode). NULL emails
-- never collide.
CREATE UNIQUE INDEX users_tenant_username_lc ON users (tenant_id, username_lc);
CREATE UNIQUE INDEX users_tenant_email_lc ON users (tenant_id, email_lc);
CREATE INDEX users_username_lc ON users (username_lc);
CREATE INDEX users_email_lc ON users (email_lc);

CREATE TABLE sessions (
    id_hash      TEXT PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    tenant_id    INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    csrf_token   TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    expires_at   TEXT NOT NULL
);
CREATE INDEX sessions_user ON sessions (user_id);
CREATE INDEX sessions_expires ON sessions (expires_at);

CREATE TABLE remember_tokens (
    series_id  TEXT PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE INDEX remember_tokens_user ON remember_tokens (user_id);

CREATE TABLE qrcodes (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id     INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    -- NULL = shared across the tenant. Deleting the owner un-owns the code.
    owner_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    label         TEXT NOT NULL,
    render        TEXT NOT NULL, -- JSON of RenderOptions
    kind          TEXT NOT NULL CHECK (kind IN ('dynamic', 'static')),
    -- Audit value only; deliberately no FK so deleting a user keeps their codes.
    created_by    INTEGER NOT NULL,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
CREATE INDEX qrcodes_tenant_kind ON qrcodes (tenant_id, kind, created_at);
CREATE INDEX qrcodes_tenant_owner ON qrcodes (tenant_id, owner_user_id);

CREATE TABLE dynamic_qrcodes (
    qrcode_id  INTEGER PRIMARY KEY REFERENCES qrcodes(id) ON DELETE CASCADE,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    identifier TEXT NOT NULL UNIQUE, -- CE: unique per instance
    domain_id  INTEGER,              -- no FK: domains are a hosted concern
    target     TEXT NOT NULL,
    state      TEXT NOT NULL CHECK (state IN ('enabled', 'disabled')),
    scan_count INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX dynamic_qrcodes_tenant ON dynamic_qrcodes (tenant_id);

CREATE TABLE static_qrcodes (
    qrcode_id    INTEGER PRIMARY KEY REFERENCES qrcodes(id) ON DELETE CASCADE,
    tenant_id    INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    content_type TEXT NOT NULL,
    content      TEXT NOT NULL -- JSON of StaticContent
);
CREATE INDEX static_qrcodes_tenant ON static_qrcodes (tenant_id);

CREATE TABLE scan_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    qrcode_id  INTEGER NOT NULL REFERENCES qrcodes(id) ON DELETE CASCADE,
    tenant_id  INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    scanned_at TEXT NOT NULL
);
CREATE INDEX scan_events_tenant_time ON scan_events (tenant_id, scanned_at);
CREATE INDEX scan_events_qrcode ON scan_events (qrcode_id);
