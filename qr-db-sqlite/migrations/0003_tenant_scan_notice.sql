-- What a scan of this tenant's dynamic codes shows before redirecting.
-- 'none' | 'delay' (with scan_notice_secs) | 'click'. Set by the hosted
-- billing job (lapse ladder); CE never changes it from 'none'.
ALTER TABLE tenants ADD COLUMN scan_notice TEXT NOT NULL DEFAULT 'none'
    CHECK (scan_notice IN ('none', 'delay', 'click'));
ALTER TABLE tenants ADD COLUMN scan_notice_secs INTEGER NOT NULL DEFAULT 0;
