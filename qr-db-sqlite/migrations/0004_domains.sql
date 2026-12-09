-- Domains serving a tenant's dynamic codes (hosted custom domains). CE
-- creates none. dynamic_qrcodes.domain_id stays FK-less (0001); the
-- repository checks it on create and the resolver joins on tenant too.
CREATE TABLE domains (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    tenant_id        INTEGER NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    owner_user_id    INTEGER NOT NULL,
    fqdn             TEXT NOT NULL,
    kind             TEXT NOT NULL CHECK (kind IN ('custom', 'linked')),
    status           TEXT NOT NULL
                     CHECK (status IN ('pending', 'verifying', 'active', 'failed', 'removed')),
    verification_txt TEXT NOT NULL,
    verified_at      TEXT,
    created_at       TEXT NOT NULL
);
-- One live claim per fqdn across all tenants; removed rows don't block.
CREATE UNIQUE INDEX domains_fqdn_live ON domains (fqdn) WHERE status <> 'removed';
CREATE INDEX domains_tenant ON domains (tenant_id);
CREATE INDEX dynamic_qrcodes_domain ON dynamic_qrcodes (domain_id);
