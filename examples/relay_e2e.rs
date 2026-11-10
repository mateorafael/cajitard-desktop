//! Desktop side of tools/relay-e2e.mjs: pair with a one-time code, hold a relay session, answer suppliers with a
//! signed ARECF (test-only fixture cert), then print what was stored. Usage: relay_e2e <base> <code> <rnc>; "stop" on stdin ends it.
use cajitard::{data::db, ecf::{cert::CertStore, relay}};
use std::{io::BufRead, sync::{atomic::{AtomicBool, Ordering}, Arc}};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (base, code, rnc) = (&a[1], &a[2], &a[3]);
    let p = relay::pair(base, code, "Computadora de prueba")?;
    println!("PAIRED {} {}", p.rnc, p.urls.get("testecf").map(|u| u.recepcion.as_str()).unwrap_or(""));
    let info = relay::info(base, &p.token)?; println!("INFO {}", info.len());
    let certs = CertStore::memory();
    let p12 = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tablet.p12"))?;
    certs.import(&p12, "testpass".into(), cajitard::core::ids::now_ms()).map_err(|e| anyhow::anyhow!(e.key))?;
    let signer = certs.signer()?;
    let stop = Arc::new(AtomicBool::new(false));
    { let s = stop.clone(); std::thread::spawn(move || { for l in std::io::stdin().lock().lines() { if l.map(|l| l.trim() == "stop").unwrap_or(true) { break; } } s.store(true, Ordering::Relaxed); }); }
    let mut conn = db::open_memory()?;
    {
        let mut ctx = relay::SessionCtx { conn: &mut conn, my_rnc: Some(rnc.clone()), signer: &signer };
        relay::run(base, &p.token, &mut ctx, &stop, &|s| println!("STATE {s:?}"));
    }
    let rows = relay::received::list(&conn, 10);
    println!("RESULT {}", serde_json::json!({"received": rows.len(), "acecf": relay::received::count_acecf(&conn),
        "encf": rows.first().and_then(|r| r.str("encf")), "estado": rows.first().and_then(|r| r.long("estado"))}));
    Ok(())
}
