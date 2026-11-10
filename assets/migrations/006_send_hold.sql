-- v10: "ventana para corregir". The e-CF is signed at checkout (the printed RI needs e-NCF, QR and código de seguridad),
-- but the queue waits until hold_until before sending it to the DGII. delivered_at = the RI was printed/shared with the customer.
ALTER TABLE e_cf_queue ADD COLUMN hold_until TEXT;
ALTER TABLE e_cf_queue ADD COLUMN delivered_at TEXT;
ALTER TABLE e_cf_queue ADD COLUMN voided_at TEXT;
ALTER TABLE e_cf_queue ADD COLUMN void_mode TEXT;   -- NO_ENCF | ANECF | NC34
CREATE INDEX IF NOT EXISTS ix_ecf_queue_hold ON e_cf_queue(hold_until);
