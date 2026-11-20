//! CajitaRD desktop (Windows / macOS). Logic is a careful port of the Android app; UI is Slint.
pub mod core;
pub mod data;
pub mod ecf;
pub mod export;
pub mod fmt;
pub mod i18n;
pub mod print;
pub mod sub;
pub mod update;
pub mod ui {
    #![allow(clippy::all)]
    slint::include_modules!();
}
pub mod app;
mod qa;
