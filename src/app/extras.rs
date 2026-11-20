//! Opciones → Inventario, Envíos a la DGII, Ayuda, Facturas recibidas (Android OpsScreens.kt / DgiiWizard.kt HelpScreen / RecibidasScreen.kt).
use super::*;
use crate::data::rows::{query, Row};
use crate::ecf::relay::{received, RelayState};
use crate::fmt as f;

const REASONS: [&str; 4] = ["PURCHASE", "ADJUSTMENT", "WASTE", "INITIAL"];

#[derive(Default)]
pub struct ExState { pub stock_sel: Option<String>, pub reason: usize, pub rcv_id: Option<String> }

/// Products with "Controlar inventario" and what is on hand (StockRepo.levels).
pub fn stock_levels(c: &Connection) -> Vec<Row> {
    query(c, "SELECT i.id, i.name, i.unit, COALESCE(SUM(m.qty_milli),0) AS qty FROM items i LEFT JOIN stock_movements m ON m.item_id=i.id
        WHERE i.track_stock=1 AND i.is_active=1 GROUP BY i.id ORDER BY i.name", []).unwrap_or_default()
}
/// StockRepo.move: PURCHASE / ADJUSTMENT / WASTE / INITIAL (WASTE always takes out).
pub fn stock_move(c: &Connection, item_id: &str, qty_milli: i64, reason: &str, unit_cost: Option<i64>) -> Result<()> {
    anyhow::ensure!(REASONS.contains(&reason) && qty_milli != 0, "bad stock move");
    c.execute("INSERT INTO stock_movements(id,item_id,qty_milli,reason,unit_cost_minor,note,created_at) VALUES(?,?,?,?,?,?,?)",
        rusqlite::params![ids::uuid_v7(), item_id, qty_milli, reason, unit_cost, Option::<String>::None, ids::iso()])?;
    Ok(())
}
/// EcfProcessor.list: the queue with the sale total.
pub fn queue_list(c: &Connection) -> Vec<Row> {
    query(c, "SELECT q.*, s.total_minor + s.tip_minor total_minor FROM e_cf_queue q JOIN sales s ON s.id=q.sale_id ORDER BY q.created_at DESC LIMIT 200", []).unwrap_or_default()
}
use crate::fmt::rd;

impl App {
    pub fn sync_extras(&self, ui: &AppWindow) {
        let ex = ui.global::<Ex>(); let st = &self.ops.ex;
        match self.screen.as_str() {
            "stock" => {
                let levels = stock_levels(&self.conn);
                ex.set_stock(model(levels.iter().map(|r| { let q = r.l("qty"); StockV { id: ss(r.s("id")), label: ss(format!("{}: {} {}", r.s("name"), money::format_qty(q), r.s("unit"))),
                    low: q <= 0, on: st.stock_sel.as_deref() == Some(r.s("id").as_str()) } }).collect()));
                let sel = st.stock_sel.as_ref().and_then(|id| levels.iter().find(|r| &r.s("id") == id));
                ex.set_stock_sel_title(ss(sel.map(|r| format!("{}: {}", self.t("stock_move"), r.s("name"))).unwrap_or_default()));
                ex.set_stock_qty_label(ss(sel.map(|r| format!("{} ({})", self.t("quantity"), r.s("unit"))).unwrap_or_default()));
                ex.set_reason(st.reason as i32);
                ex.set_can_move(money::parse_qty_milli(ex.get_qty().as_str()).is_some_and(|q| q != 0));
            }
            "ecf_queue" => {
                let counts = crate::ecf::processor::EcfProcessor::counts(&self.conn);
                ex.set_q_counts(ss(if counts.is_empty() { self.t("queue_empty") } else { counts.iter().map(|(k, v)| format!("{}: {v}", self.t(&format!("q_{k}")))).collect::<Vec<_>>().join("  ·  ") }));
                ex.set_anecf(ss(crate::ecf::processor::EcfProcessor::pending_anecf(&self.conn).join("  ")));
                ex.set_queue(model(queue_list(&self.conn).iter().map(|r| { let state = r.s("state");
                    QueueV { id: ss(r.s("id")), title: ss(format!("{} · E{} · {}", r.str("encf").unwrap_or_else(|| "—".into()), r.l("ecf_type"), self.t(&format!("q_{state}")))),
                        sub: ss(format!("{} · {}: {}{}", r.s("created_at").chars().take(16).collect::<String>(), self.t("attempts"), r.l("attempts"), r.str("last_error").map(|e| format!(" · {e}")).unwrap_or_default())),
                        can_retry: ["FAILED_RETRYABLE", "DEAD", "REJECTED"].contains(&state.as_str()) } }).collect()));
            }
            "received" | "received_detail" => {
                let (txt, tone) = match self.bg.relay_state {
                    Some(RelayState::Online) => (self.t("relay_online"), 3), Some(RelayState::Connecting) => (self.t("relay_connecting"), 1),
                    Some(RelayState::Offline) => (self.t("relay_offline"), 4), Some(RelayState::Unauthorized) => (self.t("relay_unauthorized"), 2), None => (String::new(), 1) };
                ex.set_relay_text(ss(txt)); ex.set_relay_tone(tone); ex.set_relay_none(self.bg.relay_state.is_none());
                let list = received::list(&self.conn, 500);
                let month = chrono::Local::now().format("%Y-%m").to_string();
                let this: Vec<&Row> = list.iter().filter(|r| r.l("estado") == 0 && chrono::DateTime::parse_from_rfc3339(&r.s("received_at")).is_ok_and(|d| d.with_timezone(&chrono::Local).format("%Y-%m").to_string() == month)).collect();
                ex.set_rcv_month(ss(i18n::fmt(&self.t("rcv_month"), &[&this.len().to_string()])));
                ex.set_rcv_total(ss(rd(this.iter().map(|r| r.l("monto_total_minor")).sum())));
                ex.set_rcv(model(list.iter().map(|r| { let name = r.str("razon_social_emisor");
                    RcvV { id: ss(r.s("id")), initial: ss(name.clone().unwrap_or_else(|| "?".into()).trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())),
                        name: ss(name.unwrap_or_else(|| format!("{} {}", self.t("rcv_supplier"), r.str("rnc_emisor").unwrap_or_default()))),
                        sub: ss([r.str("encf"), Some(f::local_time(&r.s("received_at")))].into_iter().flatten().collect::<Vec<_>>().join(" · ")),
                        ok: r.l("estado") == 0, late: r.l("late") == 1, amount: ss(r.long("monto_total_minor").map(rd).unwrap_or_else(|| "—".into())) } }).collect()));
                if let Some(x) = st.rcv_id.as_ref().and_then(|id| list.iter().find(|r| &r.s("id") == id)) {
                    ex.set_d_title(ss(x.str("encf").unwrap_or_else(|| self.t("received_invoices"))));
                    ex.set_d_name(ss(x.str("razon_social_emisor").unwrap_or_else(|| "—".into())));
                    ex.set_d_ok(x.l("estado") == 0); ex.set_d_late(x.l("late") == 1);
                    ex.set_d_motivo(ss(self.t(&format!("rcv_motivo_{}", x.l("motivo")))));
                    let line = |l: String, v: Option<String>| L2 { l: ss(l), r: ss(v.unwrap_or_else(|| "—".into())), big: false, tone: 0 };
                    ex.set_d_lines(model(vec![line("RNC".into(), x.str("rnc_emisor")), line("e-NCF".into(), x.str("encf")), line(self.t("rcv_date"), x.str("fecha_emision")),
                        line(self.t("rcv_arrived"), Some(f::local_time(&x.s("received_at")))), line("ITBIS".into(), x.long("itbis_minor").map(money::format_rd))]));
                    ex.set_d_total(ss(x.long("monto_total_minor").map(rd).unwrap_or_else(|| "—".into())));
                }
            }
            _ => {}
        }
    }
}

pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    let w = ui.as_weak();
    macro_rules! on {
        ($setter:ident, |$a:ident, $ui:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<Ex>().$setter(move |$($arg: $ty),*| { let $ui = w.unwrap(); { #[allow(unused_mut)] let mut $a = app.borrow_mut(); let _ = &$ui; $body; } let mut s = app.borrow_mut(); s.sync(&$ui); });
        }};
    }
    on!(on_back, |a, ui| { a.ops.ex = Default::default(); a.back(); });
    on!(on_open_guide, |a, ui| { match &a.ops.sub.opener { Some(f) => f(GUIDE_URL), None => crate::update::open_url(GUIDE_URL) } });
    on!(on_pick_stock, |a, ui, id: SharedString| { a.ops.ex.stock_sel = Some(id.to_string()); });
    on!(on_set_reason, |a, ui, i: i32| { a.ops.ex.reason = (i.max(0) as usize).min(3); });
    on!(on_stock_edited, |a, ui| { let _ = &a; });
    on!(on_save_move, |a, ui| {
        let ex = ui.global::<Ex>();
        if let (Some(id), Some(q)) = (a.ops.ex.stock_sel.clone(), money::parse_qty_milli(ex.get_qty().as_str()).filter(|q| *q != 0)) {
            let reason = REASONS[a.ops.ex.reason];
            let signed = if reason == "WASTE" { -q.abs() } else { q };
            let cost = money::parse_minor(ex.get_cost().as_str());
            if let Err(e) = stock_move(&a.conn, &id, signed, reason, cost) { a.toast = e.to_string(); }
            ex.set_qty(ss("")); ex.set_cost(ss(""));
        }
    });
    on!(on_send_now, |a, ui| { a.ecf_kick(); });
    on!(on_retry, |a, ui, id: SharedString| { let _ = crate::ecf::processor::EcfProcessor::retry_now(&a.conn, &id); a.ecf_kick(); });
    { let w2 = w.clone(); on!(on_connect, |a, ui| { a.open_wizard(&w2.unwrap(), 10); }); }
    on!(on_open_rcv, |a, ui, id: SharedString| { a.ops.ex.rcv_id = Some(id.to_string()); a.go("received_detail"); });
    on!(on_d_back, |a, ui| { a.ops.ex.rcv_id = None; a.back(); });
    { let sv = plat.save_file.clone(); let app2 = app.clone(); ui.global::<Ex>().on_share_xml(move || {
        let a = app2.borrow();
        let Some(x) = a.ops.ex.rcv_id.as_ref().and_then(|id| received::list(&a.conn, 500).into_iter().find(|r| &r.s("id") == id)) else { return };
        let name = format!("{}{}.xml", x.str("rnc_emisor").unwrap_or_default(), x.str("encf").unwrap_or_default()); let xml = x.s("xml");
        drop(a);
        sv(&name, Box::new(move |f| { if let Some(f) = f { let ok = std::fs::write(&f, xml.as_bytes()).is_ok(); dgii::post(move |a| a.toast = if ok { a.t("saved") } else { a.t("backup_failed") }); } }));
    }); }
}
