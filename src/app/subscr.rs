//! Suscripción on the desktop: state, background calls to the relay and the Slint wiring.
//! The desktop twin of the subscription part of `ui/Vm.kt`. The ONLY lock is `sub_gate().blocked`, and only the
//! new-sale path (`start_checkout` / `finish`) asks for it. Data, reports, cuadre, devoluciones and supplier e-CF never do.
use super::*;
use crate::ecf::sign::RsaSigner;
use crate::sub::{self, Gate, Reason, SubClient, SubError, SubProof};
use chrono::TimeZone;

#[derive(Default)]
pub struct SubState {
    pub snap: sub::Snap,
    pub busy: bool,
    /// i18n key of a friendly message for the Suscripción screen
    pub msg: Option<String>,
    /// The owner is paying in the browser: keep re-checking until it shows up.
    pub pay_pending: bool,
    pub pay_pending_since: i64,
    pub launch: bool,
    pub launch_checked: bool,
    pub annual: bool,
    /// The wizard's "Pagar con HandyPay": once the HandyPay page opens, go back to Suscripción (it refreshes on return).
    pub wz_back_on_open: bool,
    /// RNC + name typed next to the promo code before any RNC was saved: saved only when the code works.
    pub pending_manual: Option<(String, String)>,
    /// Opens a URL in the browser (None = the OS default). Tests capture it.
    pub opener: Option<Box<dyn Fn(&str)>>,
    /// "Mis facturas": the paid charges (cached in settings so the list also shows offline)
    pub invoices: Vec<sub::InvRow>,
    pub plat: Option<Plat>,
}

#[derive(Clone, Debug)]
pub enum SubJob { Status { force: bool }, Redeem(String), Checkout(bool), Portal, Invoices, InvoicePdf(String) }

/// Ownership proof without login: the relay token of this paired computer (only when it belongs to the RNC) or the DGII certificate in the OS keychain.
pub struct DeskProof { token: Option<String>, signer: Option<RsaSigner> }
impl SubProof for DeskProof {
    fn token(&self, rnc: &str) -> Option<String> { self.token.clone().filter(|t| t.starts_with(&format!("{rnc}."))) }
    fn cert_der_b64(&self) -> Option<String> { use base64::Engine; self.signer.as_ref().map(|s| base64::engine::general_purpose::STANDARD.encode(s.cert_der())) }
    fn sign(&self, msg: &[u8]) -> Option<Vec<u8>> { self.signer.as_ref().map(|s| s.sign_raw(msg)) }
}

const INV_CACHE: &str = "sub.invoices";
const MONTHS_ES: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
pub fn sub_date(lang: &str, ms: i64) -> String {
    let d = crate::fmt::DR.timestamp_millis_opt(ms).single().unwrap_or_else(|| chrono::Utc::now().with_timezone(&crate::fmt::DR));
    use chrono::Datelike;
    if lang == "en" { format!("{} {}, {}", MONTHS_EN[d.month0() as usize], d.day(), d.year()) } else { format!("{} de {} de {}", d.day(), MONTHS_ES[d.month0() as usize], d.year()) }
}
pub fn sub_date_short(lang: &str, ms: i64) -> String {
    let d = crate::fmt::DR.timestamp_millis_opt(ms).single().unwrap_or_else(|| chrono::Utc::now().with_timezone(&crate::fmt::DR));
    use chrono::Datelike;
    let m = if lang == "en" { &MONTHS_EN[d.month0() as usize][..3] } else { &MONTHS_ES[d.month0() as usize][..3] };
    format!("{} {} {}", d.day(), m, d.year())
}
pub fn sub_date_time(lang: &str, ms: i64) -> String {
    let d = crate::fmt::DR.timestamp_millis_opt(ms).single().unwrap_or_else(|| chrono::Utc::now().with_timezone(&crate::fmt::DR));
    use chrono::{Datelike, Timelike};
    let (h12, ap) = (if d.hour() % 12 == 0 { 12 } else { d.hour() % 12 }, if d.hour() < 12 { "a. m." } else { "p. m." });
    if lang == "en" { format!("{} {}, {}:{:02} {}", &MONTHS_EN[d.month0() as usize][..3], d.day(), h12, d.minute(), if d.hour() < 12 { "AM" } else { "PM" }) }
    else { format!("{} {}, {}:{:02} {}", d.day(), &MONTHS_ES[d.month0() as usize][..3], h12, d.minute(), ap) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Show { Active, Until, None, Free, Overdue, Unknown }

impl App {
    pub fn sub_gate(&self) -> Gate { self.ops.sub.snap.gate(ids::now_ms()) }
    pub fn sub_load(&mut self) {
        let now = ids::now_ms(); sub::touch(&self.conn, now);
        self.ops.sub.snap = sub::load(&self.conn);
    }
    fn sub_base(&self) -> String { repos::setting(&self.conn, "sub.base").filter(|b| !b.is_empty()).unwrap_or_else(|| sub::DEFAULT_BASE.to_string()) }
    fn sub_proof(&self) -> DeskProof {
        let base = self.sub_base();
        let same = repos::setting(&self.conn, "relay.url").is_some_and(|u| u.trim_end_matches('/') == base.trim_end_matches('/'));
        DeskProof { token: if same { self.certs.secret("relay.token") } else { None }, signer: if self.certs.has() { self.certs.signer().ok() } else { None } }
    }
    pub fn sub_show(&self) -> Show {
        let s = &self.ops.sub.snap; let now = ids::now_ms().max(s.max_seen_ms);
        match &s.view {
            None => Show::Unknown,
            Some(v) if v.state == "free" => Show::Free,
            Some(v) if sub::access(v, now) == "ok" => if v.cancel_at_period_end { Show::Until } else { Show::Active },
            Some(v) if v.state == "none" => Show::None,
            _ => Show::Overdue,
        }
    }
    /// Opening Suscripción: clear the message and look again right now.
    pub fn sub_enter(&mut self) { self.ops.sub.msg = None; self.ops.sub.launch = false; self.sub_load(); self.sub_check(true); }

    /// "Mis facturas": show what we have (cache) right away and ask the relay for the current list.
    pub fn sub_open_invoices(&mut self) {
        self.ops.sub.msg = None;
        if self.ops.sub.invoices.is_empty() { if let Some(r) = repos::setting(&self.conn, INV_CACHE).and_then(|j| sub::parse_invoices(&j)) { self.ops.sub.invoices = r; } }
        self.go("sub_invoices"); self.sub_run(SubJob::Invoices);
    }
    /// Tap on a row: download the PDF, then ask where to save it (native dialog).
    pub fn sub_open_invoice(&mut self, id: &str) { if self.ops.sub.invoices.iter().any(|i| i.id == id) { self.sub_run(SubJob::InvoicePdf(id.to_string())); } }
    fn sub_pdf_done(&mut self, r: Result<(String, Vec<u8>), SubError>) {
        self.ops.sub.busy = false;
        match r {
            Ok((name, bytes)) => match self.ops.sub.plat.clone() { Some(p) => self.save_export(&p, &name, Ok(bytes)), None => self.ops.sub.msg = Some("sub_err_generic".into()) },
            Err(e) => self.ops.sub.msg = Some(sub::err_key(&e).into()),
        }
    }

    /// On launch (force = false) and then once a day; never blocks the UI and stays silent offline unless the owner asked.
    pub fn sub_check(&mut self, force: bool) {
        if self.ops.sub.busy { return; }
        self.sub_load();
        let now = ids::now_ms();
        if !sub::needs_check(now, &self.ops.sub.snap, force) { self.sub_after_check(); return; }
        let (Some(rnc), name) = sub::identity(&self.conn) else { self.sub_after_check(); return };
        let _ = (rnc, name);
        self.sub_spawn(SubJob::Status { force });
    }
    fn sub_after_check(&mut self) {
        if !self.ops.sub.launch_checked { self.ops.sub.launch_checked = true; if self.sub_gate().warn { self.ops.sub.launch = true; } }
    }
    pub fn sub_run(&mut self, job: SubJob) {
        self.ops.sub.msg = None;
        let rnc_ok = sub::identity(&self.conn).0.is_some_and(|r| sub::valid_rnc(&r));
        if !rnc_ok { self.ops.sub.msg = Some("sub_err_rnc".into()); return; }
        self.sub_spawn(job);
    }
    fn sub_spawn(&mut self, job: SubJob) {
        let (Some(rnc), name) = sub::identity(&self.conn) else { return };
        self.sub_spawn_as(job, rnc, name);
    }
    /// "Tengo un código" with no RNC saved yet: use the RNC typed on the screen (must be 9 or 11 digits).
    pub fn sub_redeem(&mut self, code: &str, rnc_in: &str, name_in: &str) {
        self.ops.sub.msg = None;
        match self.sub_redeem_ident(rnc_in, name_in) { Err(k) => self.ops.sub.msg = Some(k.into()), Ok((r, n)) => self.sub_spawn_as(SubJob::Redeem(code.to_string()), r, n) }
    }
    pub fn sub_redeem_ident(&mut self, rnc_in: &str, name_in: &str) -> Result<(String, Option<String>), &'static str> {
        let (r, n) = sub::identity(&self.conn);
        if let Some(r) = r.filter(|r| sub::valid_rnc(r)) { self.ops.sub.pending_manual = None; return Ok((r, n)); }
        let typed: String = rnc_in.chars().filter(|c| c.is_ascii_digit()).take(11).collect();
        if !sub::valid_rnc(&typed) { return Err("sub_err_rnc"); }
        let name = name_in.trim().to_string();
        self.ops.sub.pending_manual = Some((typed.clone(), name.clone()));
        Ok((typed, Some(name).filter(|n| !n.is_empty())))
    }
    fn sub_spawn_as(&mut self, job: SubJob, rnc: String, name: Option<String>) {
        let (base, proof) = (self.sub_base(), self.sub_proof());
        self.ops.sub.busy = true;
        if let SubJob::InvoicePdf(id) = job.clone() {
            std::thread::spawn(move || {
                let http = |m: &str, u: &str, b: Option<&str>, t: Option<&str>| sub::net_http(m, u, b, t);
                let cl = SubClient { base, proof: &proof, http: &http };
                let r = cl.invoice_pdf(&rnc, name.as_deref(), &id);
                dgii::post(move |a| a.sub_pdf_done(r));
            });
            return;
        }
        std::thread::spawn(move || {
            let http = |m: &str, u: &str, b: Option<&str>, t: Option<&str>| sub::net_http(m, u, b, t);
            let cl = SubClient { base, proof: &proof, http: &http };
            let n = name.as_deref();
            let r = match &job {
                SubJob::Status { .. } => cl.status_json(&rnc, n),
                SubJob::Redeem(c) => cl.redeem_json(&rnc, n, c),
                SubJob::Checkout(annual) => cl.checkout_url(&rnc, n, *annual),
                SubJob::Portal => cl.portal_url(&rnc, n),
                SubJob::Invoices => cl.invoices_json(&rnc, n),
                SubJob::InvoicePdf(_) => unreachable!("handled above"),
            };
            dgii::post(move |a| a.sub_done(&job, r));
        });
    }
    /// Back on the UI thread with the relay's answer.
    pub fn sub_done(&mut self, job: &SubJob, r: Result<String, SubError>) {
        self.ops.sub.busy = false;
        let now = ids::now_ms();
        match (job, r) {
            (SubJob::Status { force }, Ok(j)) if sub::SubView::parse(&j).is_some() => { let _ = force; sub::save_ok(&self.conn, &j, now); }
            (SubJob::Status { force }, Ok(_)) => { sub::save_try(&self.conn, now); if *force { self.ops.sub.msg = Some("sub_err_generic".into()); } }
            (SubJob::Status { force }, Err(e)) => { sub::save_try(&self.conn, now); if *force { self.ops.sub.msg = Some(sub::err_key(&e).into()); } }
            (SubJob::Redeem(_), Ok(j)) => { if sub::SubView::parse(&j).is_some() { if let Some((r, n)) = self.ops.sub.pending_manual.take() { sub::save_manual(&self.conn, &r, &n); } sub::save_ok(&self.conn, &j, now); self.ops.sub.msg = Some("sub_code_ok".into()); } else { self.ops.sub.msg = Some("sub_err_generic".into()); } }
            (SubJob::Checkout(_) | SubJob::Portal, Ok(url)) => {
                if sub::url_ok(&url) { if std::mem::take(&mut self.ops.sub.wz_back_on_open) && self.screen == "sub_wizard" { self.back(); } self.ops.sub.pay_pending = true; self.ops.sub.pay_pending_since = now; match &self.ops.sub.opener { Some(f) => f(&url), None => crate::update::open_url(&url) } } else { self.ops.sub.msg = Some("sub_err_generic".into()); }
            }
            (SubJob::Invoices, Ok(j)) => match sub::parse_invoices(&j) {
                Some(rows) => { let _ = repos::set_setting(&self.conn, INV_CACHE, Some(&j)); self.ops.sub.invoices = rows; }
                None => self.ops.sub.msg = Some("sub_err_generic".into()),
            },
            (_, Err(e)) => { self.ops.sub.msg = Some(sub::err_key(&e).into()); }
            (SubJob::InvoicePdf(_), Ok(_)) => {}
        }
        if matches!(job, SubJob::Redeem(_)) { self.ops.sub.pending_manual = None; }
        self.sub_load();
        // paid and visible: stop the "waiting for the payment" re-checks
        if self.ops.sub.pay_pending && (self.sub_show() == Show::Active || now - self.ops.sub.pay_pending_since > 30 * 60_000) { self.ops.sub.pay_pending = false; }
        self.sub_after_check();
    }

    fn days_text(&self, days: i64) -> String { if days == 1 { self.t("sub_alert_day") } else { i18n::fmt(&self.t("sub_alert_days"), &[&days.to_string()]) } }

    pub fn sync_sub(&self, ui: &AppWindow) {
        let sb = ui.global::<Sb>(); let st = &self.ops.sub; let snap = &st.snap; let v = snap.view.as_ref();
        let g = self.sub_gate(); let show = self.sub_show();
        let unpaid_block = g.blocked && g.reason == Reason::Unpaid;
        sb.set_banner(g.warn || (unpaid_block && self.screen == "sub"));
        sb.set_banner_days(ss(self.days_text(if g.blocked { 0 } else { sub::days_left(g.remaining_ms) })));
        sb.set_launch(st.launch && g.warn);
        sb.set_block_offline(g.reason == Reason::Offline);
        sb.set_block_body(ss(if g.reason == Reason::Offline { i18n::fmt(&self.t("sub_blocked_offline_body"), &[&v.map(|v| v.offline_days).unwrap_or(7).to_string()]) } else { self.t("sub_blocked_body") }));
        let red = g.warn || g.blocked || show == Show::Overdue;
        let (chip, tone) = match show {
            Show::Active => (self.t("sub_status_active"), 0),
            Show::Until => (i18n::fmt(&self.t("sub_status_until"), &[&v.and_then(|v| v.period_end).map(|p| sub_date(&self.lang, p)).unwrap_or_default()]), 1),
            Show::Free => (self.t("sub_status_free"), 0),
            Show::None | Show::Unknown => (self.t("sub_status_none"), if red { 2 } else { 3 }),
            Show::Overdue => (self.t("sub_status_overdue"), 2),
        };
        sb.set_status(ss(chip)); sb.set_tone(tone);
        let (rnc, name) = sub::identity(&self.conn);
        let rnc = rnc.or_else(|| v.and_then(|v| v.rnc.clone()));
        sb.set_explain(ss(self.t(match show { Show::Active => "sub_explain_active", Show::Until => "sub_explain_until", Show::Free => "sub_explain_free", Show::None => "sub_explain_none", Show::Overdue => "sub_explain_overdue",
            Show::Unknown => if rnc.is_none() { "sub_explain_no_rnc" } else { "sub_explain_unknown" } })));
        sb.set_red(red);
        sb.set_need_rnc(rnc.is_none());
        sb.set_business(ss(name.or_else(|| v.and_then(|v| v.name.clone())).unwrap_or_else(|| "—".into())));
        sb.set_rnc(ss(rnc.unwrap_or_default()));
        // monthly plan only (no annual option, same as Android)
        let monthly = v.map(|v| v.monthly_cents).filter(|c| *c > 0).unwrap_or(100_000);
        sb.set_price_month(ss(i18n::fmt(&self.t("sub_price_month"), &[&money::format_rd(monthly)])));
        sb.set_wz_pay_known(v.is_some());
        sb.set_wz_step_text(ss(i18n::fmt(&self.t("sub_wz_step"), &[&sb.get_wz_step().to_string(), "3"])));
        sb.set_wz_rnc_locked(ss(sub::dgii_rnc(&self.conn).unwrap_or_default()));
        sb.set_next(ss(match (show, v.and_then(|v| v.period_end)) { (Show::Free, _) => self.t("sub_next_free"), (Show::Active | Show::Until, Some(p)) => sub_date(&self.lang, p), _ => "—".into() }));
        sb.set_free(show == Show::Free); sb.set_active(show == Show::Active);
        sb.set_pay_ok(v.is_some_and(|v| v.payments_available));
        let key = st.msg.as_deref();
        sb.set_msg(ss(key.map(|k| self.t(k)).unwrap_or_default())); sb.set_msg_ok(key == Some("sub_code_ok")); sb.set_msg_cert(key == Some("sub_err_cert"));
        sb.set_checked(ss(match snap.last_ok_ms { Some(ms) => i18n::fmt(&self.t("sub_checked"), &[&sub_date_time(&self.lang, ms)]), None => self.t("sub_never_checked") }));
        sb.set_busy(st.busy);
        let rows: Vec<SubInvV> = st.invoices.iter().map(|i| SubInvV { id: ss(&i.id), number: ss(&i.number), date: ss(sub_date_short(&self.lang, i.paid_at)),
            period: ss(i18n::fmt(&self.t("sub_inv_period"), &[&sub_date_short(&self.lang, i.period_start), &sub_date_short(&self.lang, i.period_end)])), amount: ss(money::format_rd(i.amount_cents)) }).collect();
        sb.set_invoices(slint::ModelRc::new(slint::VecModel::from(rows)));
        sb.set_inv_empty(st.invoices.is_empty() && !st.busy);
    }
}

pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    app.borrow_mut().ops.sub.plat = Some(plat);
    let w = ui.as_weak();
    macro_rules! on {
        ($setter:ident, |$a:ident, $ui:ident| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<Sb>().$setter(move || {
                let $ui = w.unwrap();
                #[allow(unused_mut, unused_variables)] { let mut $a = app.borrow_mut(); let _ = &$ui; $body; }
                let mut s = app.borrow_mut(); s.sync(&$ui);
            });
        }};
    }
    on!(on_back, |a, ui| { a.back(); });
    on!(on_open_invoices, |a, ui| { a.sub_open_invoices(); });
    on!(on_inv_back, |a, ui| { a.back(); });
    { let app = app.clone(); let w = w.clone(); ui.global::<Sb>().on_open_invoice(move |id| {
        let Some(ui) = w.upgrade() else { return };
        { let mut a = app.borrow_mut(); a.sub_open_invoice(&id); }
        let mut s = app.borrow_mut(); s.sync(&ui);
    }); }
    on!(on_pay_now, |a, ui| { a.go("sub"); a.sub_enter(); });
    on!(on_launch_close, |a, ui| { a.ops.sub.launch = false; });
    on!(on_subscribe, |a, ui| { a.ops.sub.annual = false; a.sub_run(SubJob::Checkout(false)); });
    // "Suscribirse" step by step (SubWizardScreen): 1 lo que vas a pagar · 2 tu negocio y RNC · 3 pagar con HandyPay
    on!(on_start, |a, ui| {
        let sb = ui.global::<Sb>(); a.ops.sub.msg = None;
        let (rnc, name) = sub::identity(&a.conn);
        sb.set_wz_step(1);
        sb.set_wz_rnc(ss(sub::dgii_rnc(&a.conn).or(rnc).unwrap_or_default()));
        sb.set_wz_name(ss(name.unwrap_or_default()));
        a.go("sub_wizard");
    });
    on!(on_wz_back, |a, ui| { let sb = ui.global::<Sb>(); a.ops.sub.msg = None; if sb.get_wz_step() > 1 { sb.set_wz_step(sb.get_wz_step() - 1); } else { a.back(); } });
    on!(on_wz_next, |a, ui| {
        let sb = ui.global::<Sb>();
        if sb.get_wz_step() == 1 { sb.set_wz_step(2); }
        else if sb.get_wz_step() == 2 {
            // With a DGII setup the RNC is that one (the relay checks the subscription against the RNC of the certificate).
            let rnc: String = sub::dgii_rnc(&a.conn).unwrap_or_else(|| sb.get_wz_rnc().chars().filter(|c| c.is_ascii_digit()).take(11).collect());
            if !sub::valid_rnc(&rnc) { a.ops.sub.msg = Some("sub_err_rnc".into()); } else {
                let name = sb.get_wz_name().trim().to_string();
                let (ir, inn) = sub::identity(&a.conn);
                if ir.as_deref() != Some(rnc.as_str()) || inn.as_deref().unwrap_or("") != name { sub::save_manual(&a.conn, &rnc, &name); a.ops.sub.msg = None; a.sub_check(true); }
                sb.set_wz_rnc(ss(rnc)); sb.set_wz_step(3);
            }
        }
    });
    on!(on_wz_pay, |a, ui| { a.ops.sub.annual = false; a.ops.sub.wz_back_on_open = true; a.sub_run(SubJob::Checkout(false)); });
    on!(on_manage, |a, ui| {
        let v = a.ops.sub.snap.view.clone();
        match v { Some(v) if v.payments_available && v.can_manage => a.sub_run(SubJob::Portal), Some(v) if !v.payments_available => a.ops.sub.msg = Some("sub_soon".into()), _ => a.ops.sub.msg = Some("sub_err_nomanage".into()) }
    });
    on!(on_redeem, |a, ui| { let sb = ui.global::<Sb>(); let code = sb.get_code().trim().to_uppercase();
        if code.chars().count() >= 4 { a.sub_redeem(&code, &sb.get_rnc_in(), &sb.get_name_in()); } });
    on!(on_refresh, |a, ui| { a.ops.sub.msg = None; a.sub_check(true); });
    on!(on_save_manual, |a, ui| {
        let sb = ui.global::<Sb>(); let rnc: String = sb.get_rnc_in().chars().filter(|c| c.is_ascii_digit()).take(11).collect();
        if sub::valid_rnc(&rnc) { sub::save_manual(&a.conn, &rnc, sb.get_name_in().trim()); a.ops.sub.msg = None; a.sub_check(true); } else { a.ops.sub.msg = Some("sub_err_rnc".into()); }
    });
    { let w2 = w.clone(); on!(on_go_dgii, |a, ui| { a.open_wizard(&w2.unwrap(), 0); }); }
    // Every 15 s: the daily/retry check (cheap when nothing is due), re-checks while a payment is pending, and a refresh of the countdown.
    let (t_app, t_w) = (app.clone(), w.clone());
    let timer = Box::leak(Box::new(slint::Timer::default()));
    timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(15), move || {
        if let (Some(ui), Ok(mut a)) = (t_w.upgrade(), t_app.try_borrow_mut()) {
            let pending = a.ops.sub.pay_pending; a.sub_check(pending); a.sync(&ui);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::cash;
    use crate::ecf::sign::{Signed, XmlSigner};
    use crate::ecf::relay;

    fn view_json(state: &str, period_end: i64, grace_ends: Option<i64>, enforce: bool) -> String {
        serde_json::json!({"rnc": "131234567", "name": "Colmado", "state": state, "period_end": period_end, "grace_ends": grace_ends, "enforce": enforce,
            "payments_available": true, "can_manage": false, "grace_days": 5, "offline_days": 7,
            "prices": {"monthly": {"amount_cents": 149000}, "annual": {"amount_cents": 1490000}, "currency": "dop"}}).to_string()
    }
    fn app() -> App {
        let tmp = std::env::temp_dir().join(format!("cajitard-subtest-{}-{}", std::process::id(), ids::uuid_v7()));
        let mut a = App::with_conn(crate::data::db::open_memory().unwrap(), &tmp).unwrap();
        repos::load_demo(&mut a.conn).unwrap(); a.reload().unwrap(); a
    }
    fn sell(a: &mut App) -> String {
        let id = a.items[0].id.clone(); a.add_item(&id, 1000); if let Some(k) = a.cart.first().map(|l| l.key.clone()) { a.set_line_tax(&k, crate::core::cart::TaxClass::ItbisStandard); } a.start_checkout(); a.quick(0); a.finish().unwrap()
    }
    fn set(a: &mut App, json: &str) { sub::save_ok(&a.conn, json, ids::now_ms()); a.sub_load(); }
    struct Stub;
    impl XmlSigner for Stub { fn sign(&self, xml: &str, _root: &str) -> Result<Signed> { Ok(Signed { xml: xml.to_string(), signature_value: String::new(), security_code: String::new() }) } }

    #[test] fn blocked_stops_only_new_sales_everything_else_keeps_working() {
        let mut a = app();
        let sold = sell(&mut a);            // a sale made while paid
        let sold2 = sell(&mut a);
        let now = ids::now_ms();
        set(&mut a, &view_json("past_due", now - 6 * sub::DAY, Some(now - sub::DAY), true));
        assert!(a.sub_gate().blocked);
        // new sale: red block screen, nothing is charged
        let id = a.items[0].id.clone(); a.add_item(&id, 1000); if let Some(k) = a.cart.first().map(|l| l.key.clone()) { a.set_line_tax(&k, crate::core::cart::TaxClass::ItbisStandard); } a.start_checkout();
        assert_eq!(a.screen, "subblock");
        a.screen = "checkout".into();       // even if the checkout screen were reached, finishing a NEW sale is refused
        assert!(a.finish().is_err()); assert_eq!(a.screen, "subblock");
        a.clear_cart(); a.home();
        // devoluciones, anulaciones, cuadre de caja, historial, recepción de e-CF de suplidores: all untouched
        assert_eq!(a.refund_sale(&sold), a.t("refund_done"));
        assert!(!a.void_sale(&sold2).is_empty());
        assert!(cash::open_with(&mut a.conn, 100_000, &chrono::Local).is_ok());
        assert!(a.cuadre_view().is_ok());
        assert!(!a.invoices_xlsx().unwrap().is_empty());
        let ack = relay::on_ecf(&mut a.conn, Some("131234567"), &Stub, "testecf", "<no-es-ecf/>", false, now).unwrap();
        assert_eq!(ack.estado, 1);          // answered and stored (rejected for form, not for the subscription)
        assert_eq!(relay::received::list(&a.conn, 10).len(), 1);
    }
    #[test] fn grace_and_enforcement_off_never_block() {
        let mut a = app(); let now = ids::now_ms();
        set(&mut a, &view_json("past_due", now - 2 * sub::DAY, Some(now + 3 * sub::DAY), true));
        let g = a.sub_gate(); assert!(g.warn && !g.blocked);
        sell(&mut a);
        set(&mut a, &view_json("expired", now - 30 * sub::DAY, None, false));
        assert_eq!(a.sub_gate(), Gate::default()); sell(&mut a);
        set(&mut a, &view_json("free", 0, None, true)); sell(&mut a);
    }
    #[test] fn never_checked_is_open() { let mut a = app(); assert_eq!(a.sub_gate(), Gate::default()); sell(&mut a); }
    #[test] fn only_the_new_sale_path_asks_the_gate() {
        // static guard: the gate is consulted ONLY by checkout start/finish; reports, cuadre, devoluciones, e-CF reception never see it
        let mut hits = vec![];
        fn walk(d: &std::path::Path, hits: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { if p.file_name().is_some_and(|n| n != "qa") { walk(&p, hits); } } // src/qa = the A/B/C QA tests
                else if p.extension().is_some_and(|x| x == "rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    let n = s.matches("sub_gate()").count();
                    if n > 0 { hits.push(format!("{}:{n}", p.file_name().unwrap().to_string_lossy())); }
                }
            }
        }
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut hits);
        hits.sort(); let files: Vec<&str> = hits.iter().map(|h| h.split(':').next().unwrap()).collect();
        assert_eq!(files, vec!["app.rs", "subscr.rs"], "unexpected callers of sub_gate: {hits:?}");
        assert!(hits[0] == "app.rs:3", "app.rs: start_checkout + finish + menu badge only, got {hits:?}");
    }
    #[test] fn done_handler_saves_view_and_maps_errors_without_network() {
        let mut a = app(); let now = ids::now_ms();
        a.ops.sub.busy = true;
        a.sub_done(&SubJob::Status { force: true }, Ok(view_json("active", now + 20 * sub::DAY, None, true)));
        assert!(!a.ops.sub.busy); assert_eq!(a.sub_show(), Show::Active); assert!(a.ops.sub.snap.last_ok_ms.is_some());
        a.sub_done(&SubJob::Status { force: true }, Err(SubError { code: "sin_red".into(), http: 0 }));
        assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_err_offline")); assert_eq!(a.sub_show(), Show::Active); // an offline check never un-pays you
        a.sub_done(&SubJob::Redeem("X".into()), Err(SubError { code: "codigo_invalido".into(), http: 403 }));
        assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_err_code"));
        a.sub_done(&SubJob::Redeem("X".into()), Ok(view_json("free", 0, None, true)));
        assert_eq!((a.ops.sub.msg.as_deref(), a.sub_show()), (Some("sub_code_ok"), Show::Free));
        // checkout URL opens only if https
        let opened = std::rc::Rc::new(RefCell::new(Vec::<String>::new())); let o = opened.clone();
        a.ops.sub.opener = Some(Box::new(move |u| o.borrow_mut().push(u.to_string())));
        a.sub_done(&SubJob::Checkout(false), Ok("https://pay.example/x".into()));
        a.sub_done(&SubJob::Portal, Ok("http://evil.example/".into()));
        assert_eq!(*opened.borrow(), vec!["https://pay.example/x".to_string()]); assert!(a.ops.sub.pay_pending);
    }
    #[test] fn red_copy_is_exactly_what_rafael_asked() {
        let a = app();
        assert_eq!(a.t("sub_alert_title"), "PAGAR SUSCRIPCIÓN"); assert_eq!(a.t("sub_alert_lose"), "PERDERÁS ACCESO A LA DGII"); assert_eq!(a.t("sub_pay_now"), "Pagar ahora");
        assert_eq!((a.days_text(5), a.days_text(1), a.days_text(0)), ("5 DÍAS".to_string(), "1 DÍA".to_string(), "0 DÍAS".to_string()));
    }
    #[test] fn code_without_saved_rnc_uses_the_typed_rnc_and_saves_it_only_when_the_code_works() {
        let mut a = app();
        assert_eq!(sub::identity(&a.conn), (None, None));
        // invalid RNC: clear message, nothing prepared, nothing saved
        for bad in ["", "1234", "13123456", "1312345678"] { assert_eq!(a.sub_redeem_ident(bad, "Colmado"), Err("sub_err_rnc"), "{bad}"); }
        a.sub_redeem("CODIGO", "1234", "Colmado");
        assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_err_rnc")); assert!(!a.ops.sub.busy && a.ops.sub.pending_manual.is_none());
        assert_eq!(sub::identity(&a.conn), (None, None));
        // valid (dashes are ignored): uses the typed RNC and name
        assert_eq!(a.sub_redeem_ident("131-234-567", " Colmado La Esquina "), Ok(("131234567".into(), Some("Colmado La Esquina".into()))));
        // wrong code: the RNC is NOT saved
        a.sub_done(&SubJob::Redeem("NOPE".into()), Err(SubError { code: "codigo_invalido".into(), http: 403 }));
        assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_err_code")); assert_eq!(sub::identity(&a.conn), (None, None));
        // right code: RNC + name saved and the business is free forever, in one step
        a.sub_redeem_ident("131234567", "Colmado La Esquina").unwrap();
        a.sub_done(&SubJob::Redeem("OK".into()), Ok(view_json("free", 0, None, true)));
        assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_code_ok")); assert_eq!(a.sub_show(), Show::Free);
        assert_eq!(sub::identity(&a.conn), (Some("131234567".into()), Some("Colmado La Esquina".into())));
        // with an RNC already saved, the saved one wins
        assert_eq!(a.sub_redeem_ident("999999999", "Otro").unwrap().0, "131234567");
    }

    const INV_JSON: &str = r#"{"invoices":[{"id":"hp:1","number":"CP-000001","paid_at":1700000000000,"period_start":1700000000000,"period_end":1702592000000,"amount_cents":100000,"itbis_cents":15254},
        {"id":"hp:2","number":"CP-000002","paid_at":1702600000000,"period_start":1702600000000,"period_end":1705192000000,"amount_cents":100000,"itbis_cents":15254}]}"#;
    #[test] fn mis_facturas_list_is_loaded_cached_and_shown_offline() {
        let mut a = app();
        a.sub_done(&SubJob::Invoices, Ok(INV_JSON.into()));
        assert_eq!(a.ops.sub.invoices.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["hp:2", "hp:1"], "newest first");
        a.sub_done(&SubJob::Invoices, Ok("garbage".into())); assert_eq!(a.ops.sub.invoices.len(), 2, "a bad answer keeps the list"); assert_eq!(a.ops.sub.msg.as_deref(), Some("sub_err_generic"));
        // reopen the app: the cached list is there before the network answers (and with no RNC the job just reports it)
        let mut b = app(); repos::set_setting(&b.conn, "sub.invoices", Some(INV_JSON)).unwrap();
        b.sub_open_invoices(); assert_eq!(b.screen, "sub_invoices"); assert_eq!(b.ops.sub.invoices.len(), 2);
        b.back(); assert_ne!(b.screen, "sub_invoices");
    }
    #[test] fn mis_facturas_pdf_goes_through_the_native_save_dialog() {
        let mut a = app(); a.sub_done(&SubJob::Invoices, Ok(INV_JSON.into()));
        let asked = Rc::new(RefCell::new(Vec::<String>::new())); let asked2 = asked.clone();
        let mut p = Plat::headless(); p.save_file = Rc::new(move |n, _cb| asked2.borrow_mut().push(n.to_string()));   // the dialog is open: nobody answers yet
        a.ops.sub.plat = Some(p);
        a.sub_pdf_done(Ok(("comprobante-CP-000002.pdf".into(), b"%PDF-1.4\n%%EOF".to_vec())));
        assert_eq!(asked.borrow().as_slice(), ["comprobante-CP-000002.pdf"]); assert!(!a.ops.sub.busy);
        // the user picked a place: the exact bytes are written there
        let dest = std::env::temp_dir().join(format!("cp-{}.pdf", ids::uuid_v7()));
        a.write_export(&dest, b"%PDF-1.4\n%%EOF".to_vec()); assert_eq!(std::fs::read(&dest).unwrap(), b"%PDF-1.4\n%%EOF"); let _ = std::fs::remove_file(&dest);
        // errors are friendly, nothing is asked
        a.sub_pdf_done(Err(SubError { code: "no_encontrada".into(), http: 404 })); assert!(a.ops.sub.msg.is_some()); assert_eq!(asked.borrow().len(), 1);
        // unknown row ids never reach the network
        a.ops.sub.msg = None; a.sub_open_invoice("hp:nope"); assert!(a.ops.sub.msg.is_none() && !a.ops.sub.busy);
    }
}
