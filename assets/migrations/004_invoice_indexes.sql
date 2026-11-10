-- 004: indexes for the Facturas report (filter by date/type, join lines and queue, search by RNC / e-NCF).
CREATE INDEX IF NOT EXISTS ix_sales_type_created ON sales(ecf_type, created_at);
CREATE INDEX IF NOT EXISTS ix_sales_buyer_rnc ON sales(buyer_rnc);
CREATE INDEX IF NOT EXISTS ix_ecf_queue_encf_state ON e_cf_queue(state, encf);
