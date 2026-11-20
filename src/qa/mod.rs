//! QA A/B/C — Rust ports of the APK's QA suite (listo-pos app/src/test/java/com/listo/pos/qa, docs/QA-funcionalidades.md).
//! Same test ids as Android (f01_1, v06, r05, d01…) so docs/QA-ABC.md can list A (APK) / B (Mac) / C (Windows) per test.
//! These run in CI on macos-latest (B) and windows-latest (C) — the same code paths the desktop app uses (App, repos, sales, cash,
//! reports, receipt, e-CF). UI-level checks (c01–c04, e01–e02, v12–v14, v19) live in `src/bin/qa_ui.rs`.
#![cfg(test)]
mod cart;
mod flow;
mod vm;
