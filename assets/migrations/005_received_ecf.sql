-- e-CF recibidos de proveedores (vía CajitaRD Relay). Solo se agregan filas: la DGII exige conservarlos 10 años
-- (Art. 50 Código Tributario, según FAQ e-CF). Los triggers impiden modificar o borrar.
CREATE TABLE IF NOT EXISTS received_ecf (
  id TEXT PRIMARY KEY,
  env TEXT NOT NULL,
  rnc_emisor TEXT,
  razon_social_emisor TEXT,
  rnc_comprador TEXT,
  encf TEXT,
  tipo INTEGER,
  fecha_emision TEXT,
  monto_total_minor INTEGER,
  itbis_minor INTEGER,
  xml TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  estado INTEGER NOT NULL,
  motivo INTEGER,
  arecf_xml TEXT,
  late INTEGER NOT NULL DEFAULT 0,
  received_at TEXT NOT NULL,
  keep_until TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_received_ecf_doc ON received_ecf(rnc_emisor, encf);
CREATE INDEX IF NOT EXISTS idx_received_ecf_time ON received_ecf(received_at);
CREATE TRIGGER IF NOT EXISTS received_ecf_no_update BEFORE UPDATE ON received_ecf
BEGIN SELECT RAISE(ABORT, 'received_ecf es solo de agregar'); END;
CREATE TRIGGER IF NOT EXISTS received_ecf_no_delete BEFORE DELETE ON received_ecf
BEGIN SELECT RAISE(ABORT, 'received_ecf es solo de agregar'); END;
-- Aprobaciones/rechazos comerciales (ACECF) que tus clientes envían sobre tus facturas.
CREATE TABLE IF NOT EXISTS received_acecf (
  id TEXT PRIMARY KEY,
  env TEXT NOT NULL,
  rnc_comprador TEXT,
  encf TEXT,
  estado TEXT,
  xml TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  received_at TEXT NOT NULL,
  keep_until TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_received_acecf_encf ON received_acecf(encf);
CREATE TRIGGER IF NOT EXISTS received_acecf_no_update BEFORE UPDATE ON received_acecf
BEGIN SELECT RAISE(ABORT, 'received_acecf es solo de agregar'); END;
CREATE TRIGGER IF NOT EXISTS received_acecf_no_delete BEFORE DELETE ON received_acecf
BEGIN SELECT RAISE(ABORT, 'received_acecf es solo de agregar'); END;
