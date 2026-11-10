-- Listo POS — Phase 0 local SQLite schema (v1)
-- Conventions:
--   * Money: INTEGER minor units (centavos) + currency TEXT (ISO 4217, default 'DOP').
--   * Quantities: DECIMAL(12,3) is not native in SQLite; stored as INTEGER thousandths
--     (qty_milli: 1.500 kg = 1500). This gives exact DECIMAL(12,3) semantics without float error.
--   * Rates: basis points (1800 = 18.00%).
--   * IDs: TEXT UUIDv7 (time-ordered) generated on device. Timestamps: TEXT ISO-8601 UTC.
--   * Append-only: sales/sale_lines/payments/stock_movements/cash_ledger are never UPDATEd
--     for amounts or DELETEd; voids/refunds are new rows (triggers enforce).
-- foreign_keys is enabled per-connection by the app (PRAGMA is a no-op inside a migration transaction).

-- ---------- Settings / fiscal ----------
CREATE TABLE business_profile (
  id              INTEGER PRIMARY KEY CHECK (id = 1),       -- singleton
  legal_name      TEXT NOT NULL,
  trade_name      TEXT,
  rnc             TEXT NOT NULL CHECK (length(rnc) IN (9, 11)), -- RNC (9) or cédula (11)
  address         TEXT,
  phone           TEXT,
  ecf_environment TEXT NOT NULL DEFAULT 'TESTECF'
                  CHECK (ecf_environment IN ('TESTECF','CERTECF','ECF')),
  default_locale  TEXT NOT NULL DEFAULT 'es-DO' CHECK (default_locale IN ('es-DO','en')),
  currency        TEXT NOT NULL DEFAULT 'DOP',
  -- Certificate is NOT stored here. Only an alias pointing to Android Keystore / encrypted file.
  signing_cert_alias TEXT,
  updated_at      TEXT NOT NULL
);

-- Effective-dated fiscal parameters (ITBIS rates, thresholds). Never edit a past row;
-- insert a new row with a later effective_from and close the previous one.
CREATE TABLE fiscal_parameters (
  id              TEXT PRIMARY KEY,
  param_key       TEXT NOT NULL,     -- e.g. 'ITBIS_STANDARD','ITBIS_REDUCED','ITBIS_EXEMPT','FC_SUMMARY_THRESHOLD'
  int_value       INTEGER NOT NULL,  -- bp for rates (1800, 1600, 0); minor units for thresholds (25000000 = RD$250,000.00)
  dgii_indicator  INTEGER,           -- IndicadorFacturacion code used in XML (UNVERIFIED mapping; confirm vs Formato e-CF)
  effective_from  TEXT NOT NULL,     -- inclusive, ISO date
  effective_to    TEXT,              -- exclusive; NULL = open
  note            TEXT,
  created_at      TEXT NOT NULL,
  CHECK (effective_to IS NULL OR effective_to > effective_from)
);
CREATE INDEX ix_fiscal_params_key_from ON fiscal_parameters(param_key, effective_from);

-- Tax classes items point to; resolved to a rate via fiscal_parameters at sale time.
CREATE TABLE tax_classes (
  code       TEXT PRIMARY KEY CHECK (code IN ('ITBIS_STANDARD','ITBIS_REDUCED','ITBIS_EXEMPT')),
  label_es   TEXT NOT NULL,
  label_en   TEXT NOT NULL
);

-- ---------- Catalog ----------
CREATE TABLE categories (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  name_en     TEXT,
  color       TEXT,
  icon        TEXT,
  sort_order  INTEGER NOT NULL DEFAULT 0,
  is_active   INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0,1)),
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL
);
CREATE INDEX ix_categories_active_sort ON categories(is_active, sort_order);

CREATE TABLE items (
  id              TEXT PRIMARY KEY,
  category_id     TEXT REFERENCES categories(id),
  name            TEXT NOT NULL,
  name_en         TEXT,
  sku             TEXT UNIQUE,
  barcode         TEXT,
  kind            TEXT NOT NULL CHECK (kind IN ('PRODUCT','SERVICE','BULK')), -- BULK = granel
  unit            TEXT NOT NULL DEFAULT 'UND',   -- UND, KG, LB, L, etc.
  price_minor     INTEGER NOT NULL CHECK (price_minor >= 0), -- per unit, pre-ITBIS
  price_includes_tax INTEGER NOT NULL DEFAULT 0 CHECK (price_includes_tax IN (0,1)),
  cost_minor      INTEGER CHECK (cost_minor IS NULL OR cost_minor >= 0), -- optional, for COGS
  tax_class       TEXT NOT NULL REFERENCES tax_classes(code),
  track_stock     INTEGER NOT NULL DEFAULT 0 CHECK (track_stock IN (0,1)),
  -- is_bulk derived in code (kind = BULK); generated columns need SQLite 3.31+ (API 30+)
  is_active       INTEGER NOT NULL DEFAULT 1 CHECK (is_active IN (0,1)),
  sort_order      INTEGER NOT NULL DEFAULT 0,
  created_at      TEXT NOT NULL,
  updated_at      TEXT NOT NULL
);
CREATE INDEX ix_items_category ON items(category_id, is_active, sort_order);
CREATE INDEX ix_items_barcode ON items(barcode);

-- Options/Extras: groups (e.g. "Size") with options (e.g. "Large +RD$50").
CREATE TABLE option_groups (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  name_en     TEXT,
  min_select  INTEGER NOT NULL DEFAULT 0,
  max_select  INTEGER NOT NULL DEFAULT 1,
  created_at  TEXT NOT NULL,
  CHECK (max_select >= min_select)
);
CREATE TABLE options (
  id              TEXT PRIMARY KEY,
  group_id        TEXT NOT NULL REFERENCES option_groups(id),
  name            TEXT NOT NULL,
  name_en         TEXT,
  price_delta_minor INTEGER NOT NULL DEFAULT 0,
  is_active       INTEGER NOT NULL DEFAULT 1,
  sort_order      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX ix_options_group ON options(group_id, sort_order);
CREATE TABLE item_option_groups (
  item_id   TEXT NOT NULL REFERENCES items(id),
  group_id  TEXT NOT NULL REFERENCES option_groups(id),
  sort_order INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (item_id, group_id)
);

-- ---------- Customers (optional; needed for e-CF 31 buyer RNC) ----------
CREATE TABLE customers (
  id          TEXT PRIMARY KEY,
  rnc         TEXT CHECK (rnc IS NULL OR length(rnc) IN (9,11)),
  name        TEXT NOT NULL,
  email       TEXT,
  phone       TEXT,
  created_at  TEXT NOT NULL
);
CREATE UNIQUE INDEX ux_customers_rnc ON customers(rnc) WHERE rnc IS NOT NULL;

-- ---------- Sales (append-only) ----------
CREATE TABLE sales (
  id                TEXT PRIMARY KEY,               -- UUIDv7
  idempotency_key   TEXT NOT NULL UNIQUE,           -- UUIDv7 created when cart is opened for checkout
  kind              TEXT NOT NULL DEFAULT 'SALE' CHECK (kind IN ('SALE','REFUND','VOID')),
  original_sale_id  TEXT REFERENCES sales(id),      -- for REFUND/VOID (credit note references original e-NCF)
  status            TEXT NOT NULL DEFAULT 'COMPLETED' CHECK (status IN ('COMPLETED')), -- only completed sales persist; carts are transient
  customer_id       TEXT REFERENCES customers(id),
  buyer_rnc         TEXT,                           -- snapshot at sale time
  buyer_name        TEXT,
  ecf_type          INTEGER NOT NULL CHECK (ecf_type IN (31,32,33,34,44,45)),
  currency          TEXT NOT NULL DEFAULT 'DOP',
  subtotal_minor    INTEGER NOT NULL,               -- sum of line gross before discounts
  discount_minor    INTEGER NOT NULL DEFAULT 0,     -- pre-ITBIS discounts (line + global)
  taxable_minor     INTEGER NOT NULL,
  exempt_minor      INTEGER NOT NULL DEFAULT 0,
  itbis_minor       INTEGER NOT NULL,
  total_minor       INTEGER NOT NULL,
  cogs_minor        INTEGER,                        -- snapshot, if costs known
  cash_session_id   TEXT REFERENCES cash_sessions(id),
  created_at        TEXT NOT NULL,                  -- device time UTC
  note              TEXT,
  CHECK ((kind = 'SALE') = (original_sale_id IS NULL)),
  CHECK (total_minor = taxable_minor + exempt_minor + itbis_minor)
);
CREATE INDEX ix_sales_created ON sales(created_at);
CREATE INDEX ix_sales_original ON sales(original_sale_id);
CREATE INDEX ix_sales_session ON sales(cash_session_id);

CREATE TABLE sale_lines (
  id                 TEXT PRIMARY KEY,
  sale_id            TEXT NOT NULL REFERENCES sales(id),
  line_no            INTEGER NOT NULL,              -- 1-based; RI/e-CF line order
  item_id            TEXT REFERENCES items(id),     -- NULL for Cargo Libre
  is_open_amount     INTEGER NOT NULL DEFAULT 0 CHECK (is_open_amount IN (0,1)), -- Cargo Libre
  description        TEXT NOT NULL,                 -- snapshot (incl. options text)
  unit               TEXT NOT NULL DEFAULT 'UND',
  qty_milli          INTEGER NOT NULL CHECK (qty_milli <> 0 AND abs(qty_milli) <= 999999999999), -- DECIMAL(12,3)
  unit_price_minor   INTEGER NOT NULL,              -- incl. option deltas, pre-ITBIS
  gross_minor        INTEGER NOT NULL,              -- round(qty * unit price)
  discount_minor     INTEGER NOT NULL DEFAULT 0,    -- line + allocated global discount
  tax_class          TEXT NOT NULL REFERENCES tax_classes(code),
  tax_rate_bp        INTEGER NOT NULL,              -- snapshot from fiscal_parameters
  itbis_minor        INTEGER NOT NULL,
  net_minor          INTEGER NOT NULL,              -- gross - discount
  unit_cost_minor    INTEGER,
  UNIQUE (sale_id, line_no)
);
CREATE INDEX ix_sale_lines_item ON sale_lines(item_id);

CREATE TABLE sale_line_options (
  id             TEXT PRIMARY KEY,
  sale_line_id   TEXT NOT NULL REFERENCES sale_lines(id),
  option_id      TEXT REFERENCES options(id),
  name           TEXT NOT NULL,                  -- snapshot
  price_delta_minor INTEGER NOT NULL
);
CREATE INDEX ix_sale_line_options_line ON sale_line_options(sale_line_id);

CREATE TABLE payments (
  id              TEXT PRIMARY KEY,
  sale_id         TEXT NOT NULL REFERENCES sales(id),
  method          TEXT NOT NULL CHECK (method IN ('CASH','CARD','TRANSFER','STORE_CREDIT')),
  amount_minor    INTEGER NOT NULL,                 -- negative for refunds
  tendered_minor  INTEGER,                          -- CASH only
  change_minor    INTEGER,                          -- CASH only
  reference       TEXT,                             -- Verifone auth code / transfer ref (recorded only)
  card_last4      TEXT CHECK (card_last4 IS NULL OR length(card_last4) = 4), -- never store PAN
  created_at      TEXT NOT NULL
);
CREATE INDEX ix_payments_sale ON payments(sale_id);
CREATE INDEX ix_payments_method_created ON payments(method, created_at);

-- ---------- Inventory ----------
CREATE TABLE stock_movements (
  id              TEXT PRIMARY KEY,
  item_id         TEXT NOT NULL REFERENCES items(id),
  qty_milli       INTEGER NOT NULL CHECK (qty_milli <> 0), -- +in / -out
  reason          TEXT NOT NULL CHECK (reason IN ('SALE','REFUND','PURCHASE','ADJUSTMENT','WASTE','INITIAL')),
  unit_cost_minor INTEGER,
  sale_line_id    TEXT REFERENCES sale_lines(id),
  note            TEXT,
  created_at      TEXT NOT NULL
);
CREATE INDEX ix_stock_item_created ON stock_movements(item_id, created_at);
CREATE VIEW v_stock_on_hand AS
  SELECT item_id, SUM(qty_milli) AS qty_milli FROM stock_movements GROUP BY item_id;

-- ---------- Cash drawer ----------
CREATE TABLE cash_sessions (
  id                 TEXT PRIMARY KEY,
  opened_at          TEXT NOT NULL,
  opening_float_minor INTEGER NOT NULL,
  closed_at          TEXT,
  counted_minor      INTEGER,      -- physical count at close
  expected_minor     INTEGER,      -- computed at close from cash_ledger
  discrepancy_minor  INTEGER,      -- counted - expected
  note               TEXT
);
CREATE UNIQUE INDEX ux_one_open_session ON cash_sessions((1)) WHERE closed_at IS NULL;

-- Append-only cash ledger. SALE_CASH/REFUND_CASH rows link to a sale (which has its e-CF).
-- PAY_IN/PAY_OUT/FLOAT/DROP/ADJUSTMENT are internal, non-operational and NEVER produce e-CF.
CREATE TABLE cash_ledger (
  id              TEXT PRIMARY KEY,
  session_id      TEXT NOT NULL REFERENCES cash_sessions(id),
  entry_type      TEXT NOT NULL CHECK (entry_type IN
                   ('OPENING_FLOAT','SALE_CASH','REFUND_CASH','PAY_IN','PAY_OUT','SAFE_DROP','CLOSING_ADJUSTMENT')),
  amount_minor    INTEGER NOT NULL,       -- signed effect on drawer
  sale_id         TEXT REFERENCES sales(id),
  reason          TEXT,
  created_at      TEXT NOT NULL,
  CHECK ((entry_type IN ('SALE_CASH','REFUND_CASH')) = (sale_id IS NOT NULL))
);
CREATE INDEX ix_cash_ledger_session ON cash_ledger(session_id, created_at);

-- ---------- e-NCF sequences ----------
-- Ranges authorized by DGII (entered manually or via future API). e-NCF = 'E' + type(2) + seq(10).
CREATE TABLE encf_sequence_ranges (
  id               TEXT PRIMARY KEY,
  environment      TEXT NOT NULL CHECK (environment IN ('TESTECF','CERTECF','ECF')),
  ecf_type         INTEGER NOT NULL CHECK (ecf_type IN (31,32,33,34,41,43,44,45,46,47)),
  range_from       INTEGER NOT NULL CHECK (range_from >= 1),
  range_to         INTEGER NOT NULL CHECK (range_to <= 9999999999),
  next_value       INTEGER NOT NULL,      -- next number to hand out
  expires_on       TEXT,                  -- NULL e.g. for types without expiry (verify per type)
  authorization_ref TEXT,                 -- DGII authorization/solicitud number
  status           TEXT NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('PENDING','ACTIVE','EXHAUSTED','EXPIRED','VOIDED')),
  created_at       TEXT NOT NULL,
  CHECK (range_to >= range_from),
  CHECK (next_value BETWEEN range_from AND range_to + 1)
);
CREATE INDEX ix_encf_ranges_lookup ON encf_sequence_ranges(environment, ecf_type, status, range_from);

-- Every number ever consumed (used, or burned and needing ANECF anulación).
CREATE TABLE encf_allocations (
  encf           TEXT PRIMARY KEY,         -- e.g. E320000000123
  range_id       TEXT NOT NULL REFERENCES encf_sequence_ranges(id),
  seq_value      INTEGER NOT NULL,
  sale_id        TEXT UNIQUE REFERENCES sales(id),
  state          TEXT NOT NULL CHECK (state IN ('ASSIGNED','VOID_PENDING_ANECF','VOIDED')),
  allocated_at   TEXT NOT NULL,
  UNIQUE (range_id, seq_value)
);

-- ---------- e-CF queue ----------
CREATE TABLE e_cf_queue (
  id                 TEXT PRIMARY KEY,
  sale_id            TEXT NOT NULL UNIQUE REFERENCES sales(id), -- one e-CF per sale/refund
  idempotency_key    TEXT NOT NULL UNIQUE,     -- = sales.idempotency_key
  environment        TEXT NOT NULL CHECK (environment IN ('TESTECF','CERTECF','ECF')),
  ecf_type           INTEGER NOT NULL,
  encf               TEXT UNIQUE REFERENCES encf_allocations(encf), -- NULL while PENDING_SETUP (no ranges/cert yet)
  submission_kind    TEXT NOT NULL CHECK (submission_kind IN ('ECF','RFCE')), -- RFCE = resumen factura consumo <RD$250k
  state              TEXT NOT NULL DEFAULT 'BUILT' CHECK (state IN
                     ('PENDING_SETUP','BUILT','SIGNED','SUBMITTING','SUBMITTED','ACCEPTED','ACCEPTED_CONDITIONAL','REJECTED','FAILED_RETRYABLE','DEAD')),
  is_contingency     INTEGER NOT NULL DEFAULT 0 CHECK (is_contingency IN (0,1)),
  xml_unsigned       TEXT,
  xml_signed         TEXT,                      -- immutable once set
  signed_at          TEXT,                      -- FechaHoraFirma
  security_code      TEXT,                      -- first 6 chars of SignatureValue hash (CodigoSeguridad)
  qr_url             TEXT,
  track_id           TEXT,                      -- returned by DGII recepcion
  dgii_status        TEXT,                      -- raw status text from consulta
  dgii_messages      TEXT,                      -- JSON array of codes/messages
  attempts           INTEGER NOT NULL DEFAULT 0,
  next_attempt_at    TEXT,
  last_error         TEXT,
  created_at         TEXT NOT NULL,
  updated_at         TEXT NOT NULL,
  submit_deadline_at TEXT                        -- contingency deadline (created_at + 72h, verify)
);
CREATE INDEX ix_ecf_queue_due ON e_cf_queue(state, next_attempt_at);
CREATE INDEX ix_ecf_queue_track ON e_cf_queue(track_id);

-- Attempt log (append-only) for audit and debugging.
CREATE TABLE e_cf_attempts (
  id            TEXT PRIMARY KEY,
  queue_id      TEXT NOT NULL REFERENCES e_cf_queue(id),
  operation     TEXT NOT NULL CHECK (operation IN ('AUTH_SEED','AUTH_TOKEN','SUBMIT','STATUS','ANECF')),
  http_status   INTEGER,
  response_body TEXT,
  error         TEXT,
  started_at    TEXT NOT NULL,
  finished_at   TEXT
);
CREATE INDEX ix_ecf_attempts_queue ON e_cf_attempts(queue_id, started_at);

-- ---------- Printer ----------
CREATE TABLE printer_config (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  device_name     TEXT,
  mac_address     TEXT,
  transport       TEXT NOT NULL DEFAULT 'BT_CLASSIC' CHECK (transport IN ('BT_CLASSIC','BLE','TCP','USB')),
  paper_width_mm  INTEGER NOT NULL DEFAULT 80 CHECK (paper_width_mm IN (58,80)),
  chars_per_line  INTEGER NOT NULL DEFAULT 48,   -- 58mm ≈ 32, 80mm ≈ 48 (Font A)
  dots_per_line   INTEGER NOT NULL DEFAULT 576,  -- 58mm ≈ 384, 80mm ≈ 576 @203dpi
  codepage        TEXT NOT NULL DEFAULT 'CP858',
  has_cutter      INTEGER NOT NULL DEFAULT 1,
  print_logo      INTEGER NOT NULL DEFAULT 1,
  logo_png_base64 TEXT,
  auto_print      INTEGER NOT NULL DEFAULT 1,
  copies          INTEGER NOT NULL DEFAULT 1,
  updated_at      TEXT NOT NULL
);

-- ---------- Append-only enforcement ----------
CREATE TRIGGER trg_sales_no_update BEFORE UPDATE ON sales BEGIN SELECT RAISE(ABORT,'sales is append-only'); END;
CREATE TRIGGER trg_sales_no_delete BEFORE DELETE ON sales BEGIN SELECT RAISE(ABORT,'sales is append-only'); END;
CREATE TRIGGER trg_lines_no_update BEFORE UPDATE ON sale_lines BEGIN SELECT RAISE(ABORT,'sale_lines is append-only'); END;
CREATE TRIGGER trg_lines_no_delete BEFORE DELETE ON sale_lines BEGIN SELECT RAISE(ABORT,'sale_lines is append-only'); END;
CREATE TRIGGER trg_pay_no_update BEFORE UPDATE ON payments BEGIN SELECT RAISE(ABORT,'payments is append-only'); END;
CREATE TRIGGER trg_pay_no_delete BEFORE DELETE ON payments BEGIN SELECT RAISE(ABORT,'payments is append-only'); END;
CREATE TRIGGER trg_stock_no_update BEFORE UPDATE ON stock_movements BEGIN SELECT RAISE(ABORT,'stock_movements is append-only'); END;
CREATE TRIGGER trg_stock_no_delete BEFORE DELETE ON stock_movements BEGIN SELECT RAISE(ABORT,'stock_movements is append-only'); END;
CREATE TRIGGER trg_cash_no_update BEFORE UPDATE ON cash_ledger BEGIN SELECT RAISE(ABORT,'cash_ledger is append-only'); END;
CREATE TRIGGER trg_cash_no_delete BEFORE DELETE ON cash_ledger BEGIN SELECT RAISE(ABORT,'cash_ledger is append-only'); END;
CREATE TRIGGER trg_ecf_signed_immutable BEFORE UPDATE OF xml_signed, encf ON e_cf_queue
  WHEN OLD.xml_signed IS NOT NULL BEGIN SELECT RAISE(ABORT,'signed e-CF is immutable'); END;
CREATE TRIGGER trg_fiscal_no_delete BEFORE DELETE ON fiscal_parameters BEGIN SELECT RAISE(ABORT,'fiscal_parameters history is permanent'); END;

-- ---------- Seed ----------
INSERT INTO tax_classes VALUES
 ('ITBIS_STANDARD','ITBIS 18%','ITBIS 18%'),
 ('ITBIS_REDUCED','ITBIS 16%','ITBIS 16%'),
 ('ITBIS_EXEMPT','Exento','Exempt');
INSERT INTO fiscal_parameters(id,param_key,int_value,dgii_indicator,effective_from,note,created_at) VALUES
 ('seed-itbis-18','ITBIS_STANDARD',1800,NULL,'2013-01-01','Ley 253-12','2026-10-30T00:00:00Z'),
 ('seed-itbis-16','ITBIS_REDUCED',1600,NULL,'2013-01-01','Tasa reducida (verify applicable goods)','2026-10-30T00:00:00Z'),
 ('seed-itbis-0','ITBIS_EXEMPT',0,NULL,'2013-01-01','Exento','2026-10-30T00:00:00Z'),
 ('seed-fc-thr','FC_SUMMARY_THRESHOLD',25000000,NULL,'2019-01-01','Factura consumo < RD$250,000 -> RFCE','2026-10-30T00:00:00Z');

-- Generic key/value settings (language, DGII wizard answers, endpoint URLs, provider mode).
CREATE TABLE app_settings (
  key        TEXT PRIMARY KEY,
  value      TEXT,
  updated_at TEXT NOT NULL
);
