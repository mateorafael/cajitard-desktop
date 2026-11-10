-- 002: signed RFCE payload for type-32 < threshold, and provider fields returned by a certified provider.
ALTER TABLE e_cf_queue ADD COLUMN rfce_signed TEXT;
ALTER TABLE e_cf_queue ADD COLUMN provider_ref TEXT;
CREATE INDEX ix_ecf_queue_created ON e_cf_queue(state, created_at);
