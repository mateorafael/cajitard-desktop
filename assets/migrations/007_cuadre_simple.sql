-- v12: "Cuadre de caja" simple. The session still opens by itself (fondo 0) so selling is never blocked;
-- opened_by_user_at marks that the owner tapped "Abrir caja con" (step 1 shows as done).
ALTER TABLE cash_sessions ADD COLUMN opened_by_user_at TEXT;
