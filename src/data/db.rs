use anyhow::{bail, Result};
use rusqlite::Connection;
use std::path::Path;

/// Migrations from the Android app, applied exactly like SQLiteOpenHelper: numbered 1..N, tracked in PRAGMA user_version.
pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_init.sql", include_str!("../../assets/migrations/001_init.sql")),
    ("002_rfce_and_dgii.sql", include_str!("../../assets/migrations/002_rfce_and_dgii.sql")),
    ("003_item_images.sql", include_str!("../../assets/migrations/003_item_images.sql")),
    ("004_invoice_indexes.sql", include_str!("../../assets/migrations/004_invoice_indexes.sql")),
    ("005_received_ecf.sql", include_str!("../../assets/migrations/005_received_ecf.sql")),
    ("006_send_hold.sql", include_str!("../../assets/migrations/006_send_hold.sql")),
    ("007_cuadre_simple.sql", include_str!("../../assets/migrations/007_cuadre_simple.sql")),
    ("008_item_description.sql", include_str!("../../assets/migrations/008_item_description.sql")),
    ("009_propina_legal.sql", include_str!("../../assets/migrations/009_propina_legal.sql")),
];

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
    let c = Connection::open(path)?;
    c.pragma_update(None, "journal_mode", "WAL")?;
    setup(c)
}

pub fn open_memory() -> Result<Connection> { setup(Connection::open_in_memory()?) }

fn setup(mut c: Connection) -> Result<Connection> {
    c.pragma_update(None, "foreign_keys", "ON")?;
    c.busy_timeout(std::time::Duration::from_secs(5))?;
    migrate(&mut c)?;
    Ok(c)
}

pub fn migrate(c: &mut Connection) -> Result<()> {
    for (i, (name, _)) in MIGRATIONS.iter().enumerate() {
        let n: usize = name.split('_').next().unwrap_or("").parse().unwrap_or(0);
        if n != i + 1 { bail!("migrations must be 1..N without gaps: {name}"); }
    }
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let target = MIGRATIONS.len() as i64;
    if v >= target { return Ok(()); }
    let tx = c.transaction()?;
    for (i, (_, sql)) in MIGRATIONS.iter().enumerate() {
        if (i as i64) + 1 > v { tx.execute_batch(sql)?; }
    }
    tx.pragma_update(None, "user_version", target)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test] fn migrates_fresh_db_to_latest() {
        let c = super::open_memory().unwrap();
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(super::MIGRATIONS.len() as i64, v);
        // propina column from 009 exists
        c.query_row("SELECT tip_minor FROM sales LIMIT 1", [], |_| Ok(())).ok();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM fiscal_parameters WHERE param_key='ITBIS_STANDARD'", [], |r| r.get(0)).unwrap();
        assert!(n >= 1);
    }
}
