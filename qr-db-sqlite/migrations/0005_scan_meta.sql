-- Richer scan events. No IP and no raw User-Agent are ever stored; see
-- qr-core/src/scan.rs. NULL = unknown (and every pre-0005 event).
ALTER TABLE scan_events ADD COLUMN device  TEXT;
ALTER TABLE scan_events ADD COLUMN os      TEXT;
ALTER TABLE scan_events ADD COLUMN country TEXT;
ALTER TABLE scan_events ADD COLUMN visitor TEXT;
CREATE INDEX scan_events_qrcode_time ON scan_events (qrcode_id, scanned_at);

-- One visitor-hash salt per UTC day; rows older than yesterday are deleted.
CREATE TABLE scan_salts (
    day  TEXT PRIMARY KEY, -- YYYY-MM-DD
    salt BLOB NOT NULL
);
