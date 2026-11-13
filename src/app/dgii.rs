//! DGII on the desktop: the 13-step setup wizard (ui/DgiiWizard.kt + RelayStep), the background e-CF worker
//! (App.kt EcfWorker: prepare → submit → poll, and a wake at the end of the 30-min hold) and the CajitaRD Relay thread.
use super::*;
use crate::core::rnc::{self, Check};
use crate::ecf::cert::{platform_store, CertStore};
use crate::ecf::processor::{seq, DgiiConfig, EcfProcessor};
use crate::ecf::relay::{self, RelayState, SessionCtx};
use crate::ecf::transport::{DgiiEndpoints, TestResult};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

pub const STEPS: [&str; 13] = ["hola", "nombre", "rnc", "contacto", "itbis", "firma", "archivo", "clave", "numeros", "ambiente", "recibir", "prueba", "listo"];
const CLAVE: usize = 7;
const TINTS: [u32; 13] = [0x0F6E66, 0x3B5BDB, 0x3B5BDB, 0x3B5BDB, 0xC2410C, 0x7C3AED, 0x7C3AED, 0x7C3AED, 0xBE185D, 0x15803D, 0x0B524C, 0x15803D, 0x15803D];
const URL_KEYS: [&str; 5] = ["recepcion", "recepcionFc", "seed", "validateSeed", "trackStatus"];

/// Answers kept while the owner walks through the steps (WizState).
#[derive(Default)]
pub struct Wiz {
    pub i: usize, pub seen: BTreeSet<usize>, pub path: String, pub itbis: bool,
    pub p12: Option<Vec<u8>>, pub p12_name: String, pub pwd_err: String,
    pub seq_type: i64, pub seq_msg: String, pub seq_ok: bool, pub env: String, pub adv: bool,
    pub relay_msg: String, pub relay_busy: bool, pub test: Option<TestResult>, pub testing: bool,
}

/// Background threads. None of them exists in headless runs (tests / screenshots): there the queue is prepared inline.
#[derive(Default)]
pub struct Bg { pub db_path: Option<PathBuf>, wake: Option<mpsc::Sender<()>>, relay_stop: Option<Arc<AtomicBool>>, pub relay_state: Option<RelayState> }

pub fn certs() -> CertStore { CertStore::new(platform_store()) }

// ---------- run a closure on the UI thread with the App (from any thread) ----------
type Job = Box<dyn FnOnce(&mut App) + Send>;
thread_local! { static POST: RefCell<Option<Box<dyn Fn(Job)>>> = const { RefCell::new(None) }; }
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let job: Job = Box::new(f);
    let _ = slint::invoke_from_event_loop(move || POST.with(|p| if let Some(p) = p.borrow().as_ref() { p(job) }));
}

impl App {
    pub fn ecf(&self) -> EcfProcessor { EcfProcessor::new(self.certs.clone()) }
    pub fn setup_complete(&self) -> bool { self.ecf().setup_status(&self.conn).complete() }

    /// After a sale / void / refund / wizard change: number and sign now (worker), or inline when there is no worker.
    pub fn ecf_kick(&mut self) {
        match &self.bg.wake { Some(w) => { let _ = w.send(()); } None => { let _ = self.ecf().prepare_all(&mut self.conn); } }
    }

    /// Starts the e-CF worker and (if paired) the relay. Only for a real on-disk database.
    pub fn start_background(&mut self) {
        let Some(db) = self.bg.db_path.clone() else { return };
        let (tx, rx) = mpsc::channel::<()>();
        self.bg.wake = Some(tx);
        let certs = self.certs.clone();
        std::thread::Builder::new().name("ecf-worker".into()).spawn(move || worker(db, certs, rx)).ok();
        self.relay_start();
    }

    pub fn relay_start(&mut self) {
        if self.bg.relay_stop.is_some() { return; }
        let (Some(db), Some(url), Some(tok)) = (self.bg.db_path.clone(), repos::setting(&self.conn, "relay.url"), self.certs.secret("relay.token")) else { self.bg.relay_state = None; return };
        let Ok(signer) = self.certs.signer() else { self.bg.relay_state = None; return };
        let stop = Arc::new(AtomicBool::new(false));
        self.bg.relay_stop = Some(stop.clone());
        std::thread::Builder::new().name("relay".into()).spawn(move || {
            let Ok(mut c) = db::open(&db) else { return };
            let my_rnc = repos::business(&c).map(|b| b.rnc);
            let mut ctx = SessionCtx { conn: &mut c, my_rnc, signer: &signer };
            relay::run(&url, &tok, &mut ctx, &stop, &|st| post(move |a| a.bg.relay_state = Some(st)));
        }).ok();
    }
    pub fn relay_stop(&mut self) { if let Some(s) = self.bg.relay_stop.take() { s.store(true, Ordering::Relaxed); } }
    pub fn relay_restart(&mut self) { self.relay_stop(); self.relay_start(); }
}

/// EcfWorker: prepare → submit → poll. Sleeps until the next due row (hold end, retry, status poll), at most 60 s,
/// or until the UI kicks it. Network calls happen here, never on the UI thread.
fn worker(db: PathBuf, certs: CertStore, rx: mpsc::Receiver<()>) {
    let Ok(mut c) = db::open(&db) else { return };
    let p = EcfProcessor::new(certs);
    loop {
        let before = EcfProcessor::counts(&c);
        let _ = p.prepare_all(&mut c);
        if let Some(t) = p.transport(&c) {
            let now = ids::now_ms();
            let _ = EcfProcessor::submit_due(&c, &*t, now);
            let _ = EcfProcessor::poll_status(&c, &*t, ids::now_ms());
        }
        if EcfProcessor::counts(&c) != before { post(|_| {}); } // repaint (receipt state, badges)
        let next = crate::data::rows::one(&c, "SELECT MIN(t) t FROM (SELECT MAX(COALESCE(next_attempt_at,''), COALESCE(hold_until,'')) t FROM e_cf_queue
            WHERE state IN ('SIGNED','BUILT','FAILED_RETRYABLE','SUBMITTED') AND encf IS NOT NULL)", []).ok().flatten().and_then(|r| r.str("t"))
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(&t).ok()).map(|d| d.timestamp_millis() - ids::now_ms());
        let wait = next.unwrap_or(60_000).clamp(1_000, 60_000) as u64;
        match rx.recv_timeout(std::time::Duration::from_millis(wait)) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => { while rx.try_recv().is_ok() {} }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn step_icons(ui: &AppWindow, i: usize) -> Vec<Image> {
    let c = ui.global::<Icons>();
    match i {
        0 => vec![c.get_storefront(), c.get_receipt_long(), c.get_account_balance()], 1 => vec![c.get_storefront(), c.get_badge()], 2 => vec![c.get_badge(), c.get_pin()],
        3 => vec![c.get_place(), c.get_call()], 4 => vec![c.get_receipt_long(), c.get_percent()], 5 => vec![c.get_draw(), c.get_verified_user()],
        6 => vec![c.get_upload_file(), c.get_key()], 7 => vec![c.get_key(), c.get_lock()], 8 => vec![c.get_menu_book(), c.get_numbers()],
        9 => vec![c.get_sports_soccer(), c.get_emoji_events()], 10 => vec![c.get_inbox(), c.get_link()], 11 => vec![c.get_wifi_tethering(), c.get_check_circle()],
        _ => vec![c.get_celebration(), c.get_task_alt()],
    }
}
fn rgb(c: u32) -> Color { Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8) }
fn https_err(a: &App, v: &str) -> String { if !v.is_empty() && !v.starts_with("https://") { a.t("wz_https") } else { String::new() } }

impl App {
    fn wz_env(&self) -> String { repos::business(&self.conn).map(|b| b.env).or_else(|| repos::setting(&self.conn, "dgii.env")).unwrap_or_else(|| "TESTECF".into()) }

    /// Opens the wizard at `start` and fills the editable fields once (the UI owns them afterwards).
    pub fn open_wizard(&mut self, ui: &AppWindow, start: usize) {
        let w = ui.global::<Wz>();
        let b = repos::business(&self.conn);
        w.set_legal(ss(b.as_ref().map(|b| b.legal_name.clone()).unwrap_or_default())); w.set_trade(ss(b.as_ref().and_then(|b| b.trade_name.clone()).unwrap_or_default()));
        w.set_rnc(ss(b.as_ref().map(|b| b.rnc.clone()).unwrap_or_default())); w.set_addr(ss(b.as_ref().and_then(|b| b.address.clone()).unwrap_or_default()));
        w.set_phone(ss(b.as_ref().and_then(|b| b.phone.clone()).unwrap_or_default()));
        w.set_pwd(ss("")); w.set_pkey(ss("")); w.set_from(ss("")); w.set_to(ss("")); w.set_exp(ss("")); w.set_relay_code(ss(""));
        w.set_purl(ss(repos::setting(&self.conn, "dgii.provider.url").unwrap_or_default()));
        w.set_relay_url(ss(repos::setting(&self.conn, "relay.url").unwrap_or_default()));
        w.set_help_open(false); w.set_cert_help(false);
        let mode = repos::setting(&self.conn, "dgii.mode").unwrap_or_default();
        self.wz = Wiz { i: start.min(STEPS.len() - 1), path: if mode == "PROVIDER" { "PROVIDER".into() } else { "DIRECT".into() },
            itbis: repos::setting(&self.conn, "biz.itbis").as_deref() != Some("0"), seq_type: 32, env: self.wz_env(), ..Default::default() };
        self.load_urls(ui);
        self.go("dgii");
    }
    fn load_urls(&self, ui: &AppWindow) {
        let w = ui.global::<Wz>(); let env = &self.wz.env; let d = DgiiEndpoints::defaults(env);
        let dv = [d.recepcion, d.recepcion_fc, d.seed, d.validate_seed, d.track_status];
        let v: Vec<String> = URL_KEYS.iter().zip(dv).map(|(k, d)| repos::setting(&self.conn, &format!("dgii.url.{k}.{env}")).unwrap_or(d)).collect();
        w.set_u0(ss(&v[0])); w.set_u1(ss(&v[1])); w.set_u2(ss(&v[2])); w.set_u3(ss(&v[3])); w.set_u4(ss(&v[4]));
    }

    fn wz_done(&self, s: &crate::ecf::processor::SetupStatus, ui: &AppWindow) -> Vec<bool> {
        let w = ui.global::<Wz>(); let seen = |i: usize| self.wz.seen.contains(&i); let prov = s.mode == "PROVIDER";
        (0..STEPS.len()).map(|i| match i {
            0 => seen(0), 1 => s.business || (!w.get_legal().trim().is_empty() && seen(1)), 2 => s.business || (rnc::usable(&w.get_rnc()) && seen(2)),
            3 | 4 => s.business, 5 => seen(5) || s.certificate || prov, 6 | 7 => s.certificate || prov, 8 => s.ranges, 9 => s.environment,
            10 => self.bg.relay_state.is_some() || seen(10), 11 => s.tested, _ => s.complete(),
        }).collect()
    }

    pub fn sync_wizard(&mut self, ui: &AppWindow) {
        let w = ui.global::<Wz>();
        let s = self.ecf().setup_status(&self.conn);
        let i = self.wz.i; let key = STEPS[i]; let n = STEPS.len();
        let done = self.wz_done(&s, ui);
        w.set_step(i as i32); w.set_key(ss(key)); w.set_tint(rgb(TINTS[i])); w.set_icons(model(step_icons(ui, i)));
        w.set_dots(model(done.iter().enumerate().map(|(k, d)| WzDot { done: *d, cur: k == i }).collect()));
        w.set_step_of(ss(i18n::fmt(&self.t("wz_step_of"), &[&(i + 1).to_string(), &n.to_string()])));
        w.set_done_n(ss(i18n::fmt(&self.t("wz_done_n"), &[&done.iter().filter(|d| **d).count().to_string(), &n.to_string()])));
        w.set_progress((i + 1) as f32 / n as f32);
        w.set_itbis(self.wz.itbis); w.set_path(ss(&self.wz.path));
        let has_cert = self.certs.has(); w.set_has_cert(has_cert); w.set_has_p12(self.wz.p12.is_some()); w.set_p12_name(ss(&self.wz.p12_name));
        w.set_pwd_err(ss(&self.wz.pwd_err));
        let (mut show, mut can, mut next_t, mut note, mut note_tone, mut after, mut after_tone) = (true, true, self.t("wz_next"), String::new(), 0, String::new(), 0);
        let (legal, r, addr, phone) = (w.get_legal().to_string(), w.get_rnc().to_string(), w.get_addr().to_string(), w.get_phone().to_string());
        w.set_legal_err(ss(if !legal.is_empty() && legal.trim().chars().count() < 3 { self.t("wz_name_short") } else { String::new() }));
        let rc = rnc::check(&r);
        w.set_rnc_err(ss(match rc { Check::TooShort => i18n::fmt(&self.t("wz_rnc_short"), &[&r.len().to_string()]), Check::BadLength => self.t("wz_rnc_10"), Check::TooLong => self.t("wz_rnc_long"), _ => String::new() }));
        let addr_ok = addr.trim().chars().count() >= 5;
        w.set_addr_err(ss(if !addr.is_empty() && !addr_ok { self.t("wz_addr_need") } else { String::new() }));
        w.set_phone_err(ss(if !phone.is_empty() && phone.chars().filter(|c| c.is_ascii_digit()).count() != 10 { self.t("wz_phone_bad") } else { String::new() }));
        match key {
            "hola" => show = false,
            "nombre" => can = legal.trim().chars().count() >= 3,
            "rnc" => { can = rnc::usable(&r);
                match rc { Check::Ok => { note = format!("✓ {}", self.t(if r.len() == 9 { "wz_rnc_ok9" } else { "wz_rnc_ok11" })); note_tone = 1; }
                    Check::CheckDigitWarn => { note = format!("⚠ {}", self.t("wz_rnc_digit")); note_tone = 2; } _ => {} } }
            "contacto" => { can = addr_ok; if !addr_ok { note = self.t("wz_addr_need"); note_tone = 2; } }
            "itbis" => { next_t = self.t("wz_save_next"); can = !legal.trim().is_empty() && rnc::usable(&r);
                if !can { after = self.t("wz_need_name_rnc"); after_tone = 2; } }
            "archivo" if self.wz.path == "PROVIDER" => {
                let (u, k) = (w.get_purl().to_string(), w.get_pkey().to_string());
                w.set_purl_err(ss(https_err(self, &u)));
                next_t = self.t("wz_save_next"); can = u.starts_with("https://") && u.len() > 10 && !k.trim().is_empty();
                after = self.t("provider_unverified"); after_tone = 2; }
            "archivo" => {
                let mut lines = vec![];
                if let Some(ci) = self.certs.info() { lines.push(format!("✓ {}: {} · {} {}", self.t("cert_installed"), ci.subject, self.t("expires"), ci.expires_ymd())); note_tone = 1; }
                if let Some(b) = &self.wz.p12 {
                    let nm = self.wz.p12_name.to_lowercase();
                    if !(nm.ends_with(".p12") || nm.ends_with(".pfx") || nm.is_empty()) { lines.push(format!("⚠ {}", self.t("wz_p12_ext"))); note_tone = 2; }
                    if b.len() < 500 { lines.push(format!("⚠ {}", self.t("wz_p12_small"))); note_tone = 2; }
                }
                note = lines.join("\n"); can = self.wz.p12.is_some() || has_cert; }
            "clave" => {
                if self.wz.p12.is_none() && has_cert { note = format!("✓ {}", self.t("cert_ok")); note_tone = 1; }
                else if self.wz.p12.is_none() { note = self.t("wz_pick_first"); note_tone = 2; show = false; }
                else { show = false; } }
            "numeros" => {
                let env = self.wz_env();
                w.set_ranges(model(seq::list(&self.conn, &env).iter().map(|r| ss(format!("✓ E{}: {}–{} · {} {}{}", r.l("ecf_type"), r.l("range_from"), r.l("range_to"), self.t("next"), r.l("next_value"),
                    r.str("expires_on").map(|e| format!(" · {} {e}", self.t("expires"))).unwrap_or_default()))).collect()));
                w.set_seq_type(self.wz.seq_type as i32);
                let (f, t) = (w.get_from().parse::<i64>().ok(), w.get_to().parse::<i64>().ok());
                w.set_to_err(ss(if matches!((f, t), (Some(a), Some(b)) if b < a) { self.t("wz_range_order") } else { String::new() }));
                let e = w.get_exp().to_string();
                let exp_ok = e.is_empty() || regex::Regex::new(r"^(\d{4}-\d{2}-\d{2}|\d{2}-\d{2}-\d{4})$").unwrap().is_match(&e);
                w.set_exp_err(ss(if exp_ok { String::new() } else { self.t("wz_date_bad") }));
                w.set_can_add(matches!((f, t), (Some(a), Some(b)) if b >= a) && exp_ok);
                w.set_seq_msg(ss(&self.wz.seq_msg)); w.set_seq_ok(self.wz.seq_ok); }
            "ambiente" => {
                next_t = self.t("wz_save_next"); w.set_env(ss(&self.wz.env)); w.set_adv(self.wz.adv);
                w.set_u_err(model([w.get_u0(), w.get_u1(), w.get_u2(), w.get_u3(), w.get_u4()].iter().map(|u| ss(https_err(self, u))).collect())); }
            "recibir" => {
                next_t = self.t(if self.bg.relay_state.is_some() { "wz_next" } else { "wz_skip" });
                let urls = repos::setting(&self.conn, "relay.urls").and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).map(|v| relay::parse_urls(&v)).unwrap_or_default();
                let u = w.get_relay_url().to_string();
                w.set_paired(!urls.is_empty());
                w.set_relay_url_err(ss(if !u.is_empty() && !relay::allowed_url(&u) { self.t("relay_url_https") } else { String::new() }));
                w.set_relay_can(relay::allowed_url(&u) && w.get_relay_code().len() == 8);
                w.set_relay_busy(self.wz.relay_busy); w.set_relay_msg(ss(&self.wz.relay_msg));
                let name = repos::setting(&self.conn, "relay.name").unwrap_or(u);
                w.set_relay_line(ss(format!("✓ {}", i18n::fmt(&self.t("relay_connected"), &[&name]))));
                let env = self.wz_env();
                w.set_relay_env(ss(format!("{}: {}", self.t("env_label"), self.t(&format!("env_{env}")))));
                w.set_relay_urls(model(urls.get(&env.to_lowercase()).map(|x| vec![WzUrl { label: ss(self.t("ep_relay_rec")), value: ss(&x.recepcion) },
                    WzUrl { label: ss(self.t("ep_relay_apr")), value: ss(&x.aprobacion_comercial) }, WzUrl { label: ss(self.t("ep_relay_auth")), value: ss(&x.autenticacion) }]).unwrap_or_default()));
                let (st, tone) = match self.bg.relay_state { Some(RelayState::Online) => (self.t("relay_online"), 1), Some(RelayState::Connecting) => (self.t("relay_connecting"), 0),
                    Some(RelayState::Offline) => (self.t("relay_offline"), 2), Some(RelayState::Unauthorized) => (self.t("relay_unauthorized"), 3), None => (String::new(), 0) };
                w.set_relay_state(ss(st)); w.set_relay_tone(tone); }
            "prueba" => {
                w.set_testing(self.wz.testing); w.set_has_test(self.wz.test.is_some());
                let t = self.wz.test.clone();
                w.set_test_ok(t.as_ref().is_some_and(|r| r.ok));
                w.set_test_lines(model(t.as_ref().map(|r| r.steps.iter().map(|(k, ok)| ss(format!("{} {}", if *ok { "✓" } else { "✕" }, self.t(&format!("ts_{k}"))))).collect()).unwrap_or_default()));
                w.set_test_detail(ss(t.map(|r| r.detail).unwrap_or_default())); }
            _ => { show = false;
                w.set_all(s.complete());
                w.set_rows(model(STEPS[1..n - 1].iter().enumerate().map(|(k, st)| WzRow { title: ss(self.t(&format!("wz_{st}_t"))), done: done[k + 1] }).collect())); }
        }
        w.set_show_next(show); w.set_can_next(can); w.set_next_text(ss(next_t)); w.set_note(ss(note)); w.set_note_tone(note_tone); w.set_after(ss(after)); w.set_after_tone(after_tone);
    }

    // ---------- actions ----------
    fn wz_advance(&mut self) {
        self.wz.seen.insert(self.wz.i);
        if self.wz.i < STEPS.len() - 1 { self.wz.i += 1; }
        if self.wz.path == "PROVIDER" && self.wz.i == CLAVE { self.wz.i += 1; } // provider path has no file/password steps
    }
    pub fn wz_back(&mut self) {
        if self.wz.i == 0 { self.back(); return; }
        self.wz.i -= 1;
        if self.wz.path == "PROVIDER" && self.wz.i == CLAVE { self.wz.i -= 1; }
    }
    fn save_biz(&mut self, ui: &AppWindow) -> Result<()> {
        let w = ui.global::<Wz>();
        let opt = |s: SharedString| Some(s.trim().to_string()).filter(|v| !v.is_empty());
        let env = repos::business(&self.conn).map(|b| b.env).unwrap_or_else(|| "TESTECF".into());
        repos::save_business(&self.conn, &repos::Business { legal_name: w.get_legal().trim().into(), trade_name: opt(w.get_trade()), rnc: w.get_rnc().to_string(),
            address: opt(w.get_addr()), phone: opt(w.get_phone()), env })?;
        repos::set_setting(&self.conn, "biz.itbis", Some(if self.wz.itbis { "1" } else { "0" }))
    }
    pub fn wz_next(&mut self, ui: &AppWindow) {
        let w = ui.global::<Wz>();
        let r: Result<()> = match STEPS[self.wz.i] {
            "itbis" => self.save_biz(ui),
            "archivo" if self.wz.path == "PROVIDER" => (|| {
                repos::set_setting(&self.conn, "dgii.provider.url", Some(w.get_purl().trim()))?;
                self.certs.put_secret("dgii.provider.key", w.get_pkey().trim())?; // OS keychain, never the database
                w.set_pkey(ss(""));
                repos::set_setting(&self.conn, "dgii.mode", Some("PROVIDER"))
            })(),
            "ambiente" => (|| {
                let e = self.wz.env.clone();
                if let Some(mut b) = repos::business(&self.conn) { b.env = e.clone(); repos::save_business(&self.conn, &b)?; }
                repos::set_setting(&self.conn, "dgii.env", Some(&e))?; repos::set_setting(&self.conn, "dgii.env.confirmed", Some("1"))?;
                for (k, v) in URL_KEYS.iter().zip([w.get_u0(), w.get_u1(), w.get_u2(), w.get_u3(), w.get_u4()]) {
                    repos::set_setting(&self.conn, &format!("dgii.url.{k}.{e}"), Some(v.trim()).filter(|s| !s.is_empty()))?;
                }
                Ok(())
            })(),
            _ => Ok(()),
        };
        match r { Ok(()) => { self.ecf_kick(); self.wz_advance(); } Err(e) => self.toast = e.to_string() }
    }
    pub fn wz_pick(&mut self, path: &Path) {
        match std::fs::read(path) {
            Ok(b) => { self.wz.p12 = Some(b); self.wz.p12_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(); self.wz.pwd_err.clear(); }
            Err(e) => self.toast = e.to_string(),
        }
    }
    pub fn wz_try_pwd(&mut self, ui: &AppWindow) {
        let w = ui.global::<Wz>();
        let Some(b) = self.wz.p12.clone() else { return };
        match self.certs.import(&b, w.get_pwd().to_string(), ids::now_ms()) {
            Ok(_) => {
                w.set_pwd(ss("")); self.wz.p12 = None; self.wz.pwd_err.clear(); self.toast = self.t("cert_ok");
                let _ = repos::set_setting(&self.conn, "dgii.mode", Some("DIRECT"));
                self.relay_restart(); self.ecf_kick(); self.wz_advance();
            }
            Err(e) => self.wz.pwd_err = self.t(&format!("wz_{}", e.key)),
        }
    }
    pub fn wz_add_range(&mut self, ui: &AppWindow) {
        let w = ui.global::<Wz>();
        let (Ok(f), Ok(t)) = (w.get_from().parse::<i64>(), w.get_to().parse::<i64>()) else { return };
        let exp = w.get_exp().trim().to_string();
        match seq::add(&self.conn, &self.wz_env(), self.wz.seq_type, f, t, Some(exp.as_str()).filter(|s| !s.is_empty()), None) {
            Ok(()) => { self.wz.seq_msg = format!("✓ {}", self.t("range_added")); self.wz.seq_ok = true; w.set_from(ss("")); w.set_to(ss("")); w.set_exp(ss("")); self.ecf_kick(); }
            Err(k) => { self.wz.seq_msg = self.t(k); self.wz.seq_ok = false; }
        }
    }
    pub fn wz_relay_connect(&mut self, ui: &AppWindow) {
        let w = ui.global::<Wz>();
        let (url, code) = (w.get_relay_url().trim().to_string(), w.get_relay_code().to_string());
        if !relay::allowed_url(&url) || code.len() != 8 { return; }
        self.wz.relay_busy = true; self.wz.relay_msg.clear();
        let name = self.t("relay_device_name");
        let (e_code, e_net) = (self.t("relay_err_code"), self.t("relay_err_net"));
        std::thread::spawn(move || {
            let r = relay::pair(&url, &code, &name);
            post(move |a| {
                a.wz.relay_busy = false;
                match r {
                    Ok(p) => {
                        let ok = a.certs.put_secret("relay.token", &p.token).is_ok(); // OS keychain
                        let _ = repos::set_setting(&a.conn, "relay.url", Some(&url));
                        let _ = repos::set_setting(&a.conn, "relay.name", Some(&p.name));
                        let _ = repos::set_setting(&a.conn, "relay.urls", Some(&relay::urls_to_json(&p.urls)));
                        if !ok { a.wz.relay_msg = e_net; }
                        a.relay_restart();
                    }
                    Err(e) => a.wz.relay_msg = if e.downcast_ref::<relay::HttpError>().is_some_and(|h| h.code == 400) { e_code } else { e_net },
                }
            });
        });
    }
    pub fn wz_relay_disconnect(&mut self) {
        self.relay_stop(); self.bg.relay_state = None;
        for k in ["relay.url", "relay.name", "relay.urls"] { let _ = repos::set_setting(&self.conn, k, None); }
        self.certs.delete_secret("relay.token");
    }
    pub fn wz_test(&mut self) {
        let env = DgiiConfig::load(&self.conn, &self.certs).env;
        let Some(t) = self.ecf().transport(&self.conn) else {
            self.wz.test = Some(TestResult { ok: false, steps: vec![("mode_missing".into(), false)], detail: String::new() }); return;
        };
        self.wz.testing = true; self.wz.test = None;
        std::thread::spawn(move || {
            let r = t.test_connection();
            post(move |a| {
                a.wz.testing = false;
                let _ = repos::set_setting(&a.conn, &format!("dgii.tested.{env}"), Some(if r.ok { "1" } else { "0" }));
                if r.ok { a.ecf_kick(); }
                a.wz.test = Some(r);
            });
        });
    }
}

pub fn wire(ui: &AppWindow, app: Rc<RefCell<App>>, plat: Plat) {
    let w = ui.as_weak();
    { let app = app.clone(); let w = w.clone(); POST.with(|p| *p.borrow_mut() = Some(Box::new(move |job: Job| {
        let Some(ui) = w.upgrade() else { return };
        let Ok(mut a) = app.try_borrow_mut() else { let _ = slint::invoke_from_event_loop(move || POST.with(|p| if let Some(p) = p.borrow().as_ref() { p(job) })); return }; // busy: try again next turn
        job(&mut a); a.sync(&ui);
    }))); }
    macro_rules! on {
        ($setter:ident, |$a:ident, $ui:ident $(, $arg:ident : $ty:ty)*| $body:block) => {{
            let app = app.clone(); let w = w.clone();
            ui.global::<Wz>().$setter(move |$($arg: $ty),*| {
                let $ui = w.unwrap();
                #[allow(unused_mut, unused_variables)] { let mut $a = app.borrow_mut(); let _ = &$ui; $body; }
                let mut s = app.borrow_mut(); s.sync(&$ui);
            });
        }};
    }
    on!(on_back, |a, ui| { a.wz_back(); });
    on!(on_jump, |a, ui, k: i32| { a.wz.i = (k.max(0) as usize).min(STEPS.len() - 1); });
    on!(on_next, |a, ui| { a.wz_next(&ui); });
    on!(on_changed, |a, ui| {
        let w = ui.global::<Wz>();
        let r: String = w.get_rnc().chars().filter(|c| c.is_ascii_digit()).take(11).collect(); if r != w.get_rnc().as_str() { w.set_rnc(ss(r)); }
        let p: String = w.get_phone().chars().filter(|c| c.is_ascii_digit() || *c == '-' || *c == ' ').take(16).collect(); if p != w.get_phone().as_str() { w.set_phone(ss(p)); }
        let c: String = w.get_relay_code().to_uppercase().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect(); if c != w.get_relay_code().as_str() { w.set_relay_code(ss(c)); }
        for (g, s) in [(w.get_from(), 0), (w.get_to(), 1)] { let d: String = g.chars().filter(|c| c.is_ascii_digit()).take(10).collect(); if d != g.as_str() { if s == 0 { w.set_from(ss(d)) } else { w.set_to(ss(d)) } } }
        if !w.get_pwd().is_empty() { a.wz.pwd_err.clear(); }
    });
    on!(on_demo, |a, ui, on: bool| {
        if on { let _ = repos::set_setting(&a.conn, "dgii.mode", Some("DEMO")); }
        else if repos::setting(&a.conn, "dgii.mode").as_deref() == Some("DEMO") { let _ = repos::set_setting(&a.conn, "dgii.mode", Some("NONE")); }
        a.ecf_kick();
    });
    on!(on_set_itbis, |a, ui, v: bool| { a.wz.itbis = v; });
    on!(on_set_path, |a, ui, v: SharedString| { a.wz.path = v.to_string(); });
    { let p = plat.clone(); on!(on_pick_p12, |a, ui| { (p.pick_p12)(Box::new(move |f| { if let Some(f) = f { post(move |a| a.wz_pick(&f)); } })); }); }
    on!(on_try_pwd, |a, ui| { a.wz_try_pwd(&ui); });
    on!(on_set_type, |a, ui, t: i32| { a.wz.seq_type = t as i64; a.wz.seq_msg.clear(); });
    on!(on_add_range, |a, ui| { a.wz_add_range(&ui); });
    on!(on_set_env, |a, ui, e: SharedString| { a.wz.env = e.to_string(); a.load_urls(&ui); });
    on!(on_toggle_adv, |a, ui| { a.wz.adv = !a.wz.adv; });
    on!(on_relay_connect, |a, ui| { a.wz_relay_connect(&ui); });
    on!(on_relay_disconnect, |a, ui| { a.wz_relay_disconnect(); });
    { let c = plat.copy.clone(); on!(on_copy, |a, ui, v: SharedString| { c(&v); a.toast = a.t("copied"); }); }
    on!(on_test, |a, ui| { a.wz_test(); });
    on!(on_finish, |a, ui| { a.back(); });
}
