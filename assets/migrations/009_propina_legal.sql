-- 009: Propina legal (10%, Código de Trabajo art. 228). Kept apart from total_minor so the sales CHECK
-- (total = taxable + exempt + itbis) stays true; what the customer pays is total_minor + tip_minor.
-- Reported in the e-CF as Impuesto Adicional TipoImpuesto 001 (OtrosImpuestosAdicionales), never part of the ITBIS base.
ALTER TABLE sales ADD COLUMN tip_minor INTEGER NOT NULL DEFAULT 0;
