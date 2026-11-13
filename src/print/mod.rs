//! Receipts: the same blocks as `print/Receipt.kt`, rendered as plain text, ESC/POS, or TSPL+ZPL for label printers.
pub mod escpos;
pub mod job;
pub mod label;
pub mod receipt;
pub mod transport;
pub mod tspl;
pub mod zpl;
