//! "Respaldo" (Android data/Backup.kt): the whole business database (productos, tipos, ventas, facturas, caja, ajustes)
//! as ONE `.cajita` file. Same file on Android and desktop (same SQLite schema and migrations). Secrets kept in the OS
//! keychain (e-CF certificate, relay token) are NOT in the file: they are re-entered after a restore, like on Android.
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

pub const MAGIC: &[u8; 16] = b"SQLite format 3\0";
pub fn suggested_name(stamp: &str) -> String { format!("CajitaRD-respaldo-{stamp}.cajita") }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check { Ok, NotABackup, TooNew }

/// A consistent copy of the live database (VACUUM INTO: no half-written pages, WAL included).
pub fn export(c: &Connection, dest: &Path) -> Result<()> {
    let tmp = dest.with_extension("cajita.tmp");
    let _ = std::fs::remove_file(&tmp);
    c.execute("VACUUM INTO ?1", [tmp.to_string_lossy().as_ref()])?;
    std::fs::rename(&tmp, dest).or_else(|_| { std::fs::copy(&tmp, dest)?; std::fs::remove_file(&tmp) })?;
    Ok(())
}

/// Validates a candidate file: SQLite header, CajitaRD tables, schema not newer than this app.
pub fn check(f: &Path, max_version: i64) -> Check {
    let mut head = [0u8; 16];
    let ok_head = std::fs::File::open(f).and_then(|mut h| std::io::Read::read_exact(&mut h, &mut head)).is_ok();
    if !ok_head || &head != MAGIC { return Check::NotABackup; }
    let r = (|| -> Result<Check> {
        let d = Connection::open_with_flags(f, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut st = d.prepare("SELECT name FROM sqlite_master WHERE type='table'")?;
        let tables: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let v: i64 = d.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        Ok(if !["sales", "items", "app_settings"].iter().all(|t| tables.iter().any(|x| x == t)) { Check::NotABackup } else if v > max_version { Check::TooNew } else { Check::Ok })
    })();
    r.unwrap_or(Check::NotABackup)
}

/// Validates `src`, then copies it page by page over the live database (same connection stays open) and brings an
/// older backup up to this app's schema. Nothing changes unless the file is a valid backup.
pub fn restore(live: &mut Connection, src: &Path, max_version: i64) -> Result<Check> {
    let c = check(src, max_version);
    if c != Check::Ok { return Ok(c); }
    let from = Connection::open_with_flags(src, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    { let b = rusqlite::backup::Backup::new(&from, live)?; b.run_to_completion(256, std::time::Duration::from_millis(0), None)?; }
    crate::data::db::migrate(live)?;
    Ok(Check::Ok)
}

pub fn schema_version() -> i64 { crate::data::db::MIGRATIONS.len() as i64 }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{db, repos};

    fn tmpdir() -> std::path::PathBuf { let d = std::env::temp_dir().join(format!("cajitard-bk-{}", crate::core::ids::uuid_v7())); std::fs::create_dir_all(&d).unwrap(); d }

    #[test] fn export_then_restore_brings_everything_back() {
        let d = tmpdir();
        let mut a = db::open(&d.join("a.db")).unwrap();
        repos::load_demo(&mut a).unwrap();
        repos::set_setting(&a, "receipt.footer", Some("¡Gracias!")).unwrap();
        let f = d.join(suggested_name("2026-11-20-0800"));
        export(&a, &f).unwrap();
        assert_eq!(Check::Ok, check(&f, schema_version()));
        let mut b = db::open(&d.join("b.db")).unwrap();
        assert_eq!(0, repos::items(&b).unwrap().len());
        assert_eq!(Check::Ok, restore(&mut b, &f, schema_version()).unwrap());
        assert_eq!(6, repos::items(&b).unwrap().len());
        assert_eq!(Some("¡Gracias!".to_string()), repos::setting(&b, "receipt.footer"));
    }
    #[test] fn not_a_backup_and_too_new_change_nothing() {
        let d = tmpdir();
        let junk = d.join("x.cajita"); std::fs::write(&junk, b"hola, no soy un respaldo").unwrap();
        let mut live = db::open(&d.join("live.db")).unwrap(); repos::load_demo(&mut live).unwrap();
        assert_eq!(Check::NotABackup, restore(&mut live, &junk, schema_version()).unwrap());
        // a SQLite file without the CajitaRD tables
        let other = d.join("other.db"); { let o = Connection::open(&other).unwrap(); o.execute_batch("CREATE TABLE t(x)").unwrap(); }
        assert_eq!(Check::NotABackup, check(&other, schema_version()));
        // a backup from a newer app version
        let newer = d.join("newer.cajita"); export(&live, &newer).unwrap();
        { let n = Connection::open(&newer).unwrap(); n.pragma_update(None, "user_version", schema_version() + 1).unwrap(); }
        assert_eq!(Check::TooNew, restore(&mut live, &newer, schema_version()).unwrap());
        assert_eq!(6, repos::items(&live).unwrap().len());
    }
}
