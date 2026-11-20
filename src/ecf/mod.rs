//! DGII e-CF: XML, XMLDSig, certificate in the OS keychain, transports, queue and the relay (ported from `com.listo.pos.ecf` / `relay` / `security`).
pub mod cert;
pub mod processor;
pub mod relay;
pub mod sign;
pub mod transport;
pub mod xml;
#[cfg(test)]
pub(crate) mod tests;
