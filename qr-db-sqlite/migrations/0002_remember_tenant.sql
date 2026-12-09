-- A remember-me series belongs to a tenant, so the web layer no longer needs
-- the (untrusted) tenant hint in the cookie to scope the user lookup.
ALTER TABLE remember_tokens ADD COLUMN tenant_id INTEGER REFERENCES tenants(id) ON DELETE CASCADE;
UPDATE remember_tokens
   SET tenant_id = (SELECT tenant_id FROM users WHERE users.id = remember_tokens.user_id);
-- Rows whose user vanished cannot be attributed; they are unusable anyway.
DELETE FROM remember_tokens WHERE tenant_id IS NULL;
CREATE INDEX remember_tokens_tenant ON remember_tokens (tenant_id);
