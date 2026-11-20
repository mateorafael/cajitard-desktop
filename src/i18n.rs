//! UI strings: generated from the Android app's I18n.kt (tools/i18n_from_kotlin.py). es-DO default, English toggle.
//! Unknown keys fall back to Spanish, then to the key itself — same rule as Android.
use std::collections::HashMap;
use std::sync::OnceLock;

fn maps() -> &'static (HashMap<String, String>, HashMap<String, String>) {
    static M: OnceLock<(HashMap<String, String>, HashMap<String, String>)> = OnceLock::new();
    M.get_or_init(|| {
        let mut es: HashMap<String, String> = serde_json::from_str(include_str!("../assets/i18n/es.json")).expect("es.json");
        let mut en: HashMap<String, String> = serde_json::from_str(include_str!("../assets/i18n/en.json")).expect("en.json");
        // Desktop-only strings (not in the Android app).
        for (k, e, n) in DESKTOP {
            es.entry((*k).into()).or_insert_with(|| (*e).into());
            en.entry((*k).into()).or_insert_with(|| (*n).into());
        }
        // Same keys as Android, reworded for a computer (no "tableta", keychain instead of Android Keystore).
        for (k, e, n) in DESKTOP_OVERRIDES { es.insert((*k).into(), (*e).into()); en.insert((*k).into(), (*n).into()); }
        (es, en)
    })
}

const DESKTOP: &[(&str, &str, &str)] = &[
    ("export_saved", "Guardado en %s", "Saved to %s"),
    ("bad_dates", "Revisa las fechas (AAAA-MM-DD)", "Check the dates (YYYY-MM-DD)"),
    ("photo_failed", "No se pudo usar esa foto", "Couldn't use that photo"),
    ("refund_done", "Devolución hecha", "Refund done"),
    ("refund_failed", "No se pudo hacer la devolución", "Couldn't do the refund"),
    ("folders", "Carpetas", "Folders"),
    ("products", "Productos", "Products"),
    ("no_printers", "No encontramos impresoras en esta computadora", "No printers found on this computer"),
    ("printers", "Impresoras", "Printers"),
    ("printer_how", "¿Cómo imprimir?", "How to print?"),
    ("printer_mode_system", "Impresora de la computadora", "Computer printer"),
    ("printer_mode_raw", "Térmica USB (ESC/POS)", "USB thermal (ESC/POS)"),
    ("printer_mode_net", "Térmica en red (IP)", "Network thermal (IP)"),
    ("printer_help_desktop", "Usa la impresora de la computadora, una térmica ESC/POS de 58/80 mm por USB o por la red, o una de etiquetas 4\" como la RP425 (USB o red, modo Térmica USB).", "Use the computer's printer, a 58/80 mm ESC/POS thermal over USB or the network, or a 4\" label printer like the RP425 (USB or network, USB thermal mode)."),
    ("printer_mode_system_help", "Imprime por la impresora que tiene instalada la computadora (Windows o Mac).", "Prints through a printer installed on the computer (Windows or Mac)."),
    ("printer_mode_raw_help", "Manda los datos directo (ESC/POS o etiquetas TSPL/ZPL) a una térmica USB instalada en la computadora.", "Sends the data straight (ESC/POS or TSPL/ZPL labels) to a USB thermal printer installed on the computer."),
    ("printer_mode_net_help", "Manda ESC/POS o etiquetas TSPL/ZPL a una térmica en la red por el puerto 9100.", "Sends ESC/POS or TSPL/ZPL labels to a network thermal printer on port 9100."),
    ("printer_ip", "Dirección IP de la impresora", "Printer IP address"),
    ("printer_ip_help", "Ej.: 192.168.1.50 (puerto 9100)", "E.g. 192.168.1.50 (port 9100)"),
    ("refresh", "Buscar otra vez", "Search again"),
    ("remove_photo", "Quitar foto", "Remove photo"),
    ("settings_dgii_note_desktop", "La factura electrónica (e-CF) se configura en Opciones → DGII.", "Electronic invoicing (e-CF) is set up in Options → DGII."),
    ("relay_device_name", "Computadora CajitaRD", "CajitaRD computer"),
    ("pick_p12_title", "Escoge tu firma digital (.p12 o .pfx)", "Choose your digital signature (.p12 or .pfx)"),
    ("ecf_security_code", "Código de seguridad", "Security code"),
    ("ecf_signed_at", "Fecha de firma", "Signed on"),
    ("ecf_qr_scan", "Escanea para verificar en la DGII", "Scan to verify at the DGII"),
    ("cert_remove", "Quitar certificado", "Remove certificate"),
    ("import_products", "Importar productos", "Import products"),
    ("import_pick", "Escoge el archivo .zip del catálogo", "Choose the catalog .zip file"),
    ("import_failed", "No se pudo importar ese archivo", "Couldn't import that file"),
    ("about", "Acerca de CajitaRD", "About CajitaRD"),
    ("copy_text", "Copiar texto", "Copy text"),
    ("copied", "Copiado. Pégalo donde quieras.", "Copied. Paste it anywhere."),
    ("soon", "Esto llega en la próxima versión de escritorio.", "This is coming in the next desktop version."),
    ("upd_new_badge", "Nueva", "New"),
    ("upd_checking", "Buscando actualizaciones…", "Checking for updates…"),
    ("upd_available_desktop", "Hay una versión nueva (%s). Ve a Opciones → Buscar actualizaciones.", "A new version (%s) is available. Go to Options → Check for updates."),
    ("upd_downloading_desktop", "Descargando la versión %s en tu navegador. Ábrela para instalar.", "Downloading version %s in your browser. Open it to install."),
    ("upd_uptodate_desktop", "Ya tienes la última versión.", "You have the latest version."),
    ("upd_offline_desktop", "No se pudo buscar. Revisa el internet.", "Couldn't check. Check the internet connection."),
    ("upd_new_title", "Hay una nueva versión", "There is a new version"),
    ("upd_new_body", "CajitaRD %s ya está lista. Tus ventas y productos se quedan como están. CajitaRD se cierra y se abre sola cuando termine.", "CajitaRD %s is ready. Your sales and products stay as they are. CajitaRD closes and reopens by itself when it finishes."),
    ("upd_now", "Actualizar ahora", "Update now"),
    ("upd_dl_desktop", "Descargando… %s", "Downloading… %s"),
    ("upd_installing_desktop", "Listo. Instalando: CajitaRD se abrirá sola en un momento.", "Done. Installing: CajitaRD will reopen by itself in a moment."),
    ("upd_err_dl_desktop", "No se pudo bajar la actualización. Revisa el internet e inténtalo otra vez.", "Couldn't download the update. Check the internet and try again."),
    ("upd_err_verify_desktop", "El archivo bajado no pasó la revisión de seguridad y se borró. No se instaló nada.", "The downloaded file failed the security check and was deleted. Nothing was installed."),
    ("upd_err_install_desktop", "No se pudo instalar la actualización. Tu app sigue igual; inténtalo otra vez.", "Couldn't install the update. Your app is unchanged; try again."),
    ("import_running", "Importando productos…", "Importing products…"),
];

const DESKTOP_OVERRIDES: &[(&str, &str, &str)] = &[
    ("faq_a8", "Instala la impresora en la computadora, elígela en Opciones → Impresora y usa Térmica USB (o Red, puerto 9100). Si es una RP425, escoge papel 4\". Cierra cualquier app de Rongta que esté usando el puerto.",
        "Install the printer on the computer, pick it in Options → Printer, and use USB thermal (or Network, port 9100). For an RP425, choose 4\" paper. Close any Rongta app that may be holding the port."),
    ("cert_privacy", "La llave privada se guarda en el llavero seguro de la computadora (Administrador de credenciales en Windows, Llavero en Mac). El archivo no se copia a ningún otro lugar.",
        "The private key is stored in the computer's secure keychain (Credential Manager on Windows, Keychain on Mac). The file is not copied anywhere else."),
    ("faq_a6", "En el llavero seguro de esta computadora (Administrador de credenciales en Windows, Llavero en Mac). Si cambias de computadora, vuelve a escoger tu certificado.",
        "In this computer's secure keychain (Credential Manager on Windows, Keychain on Mac). If you change computers, pick your certificate again."),
    ("help_guide_pdf", "La guía completa, con fotos y paso a paso, se abre en tu navegador:", "The full guide, with photos and step by step, opens in your browser:"),
    ("relay_connect", "Conectar esta computadora", "Connect this computer"),
    ("relay_disconnect", "Desconectar esta computadora", "Disconnect this computer"),
    ("relay_help", "Tus suplidores le mandan las facturas a la DGII y la DGII te las manda a ti. Con CajitaRD Relay esta computadora las recibe sin abrir nada en tu internet.",
        "Suppliers send invoices to the DGII and the DGII forwards them to you. With CajitaRD Relay this computer receives them without opening anything on your network."),
    ("relay_keep_open", "Deja CajitaRD abierto en horario de trabajo: si la computadora está apagada, la factura espera y te llega cuando la prendas.",
        "Keep CajitaRD open during business hours: if the computer is off, the invoice waits and arrives when you turn it on."),
    ("relay_need_cert", "Primero instala tu certificado digital: con él la computadora firma los acuses de recibo.", "Install your digital certificate first: the computer uses it to sign receipts."),
    ("relay_unauthorized", "Esta computadora fue desconectada del relay. Conéctala otra vez.", "This computer was disconnected from the relay. Connect it again."),
    ("relay_unverified", "Pendiente de confirmar con la DGII: qué pasa si la computadora está apagada cuando llega una factura.", "Pending DGII confirmation: what happens if the computer is off when an invoice arrives."),
    ("wz_archivo_q", "Cuando compras el certificado digital, te lo mandan por correo o lo descargas de la página de la empresa. Guárdalo en esta computadora y escógelo aquí. La llave se guarda en el llavero seguro de la computadora; nunca sale de este equipo.",
        "When you buy the certificate they email it or you download it. Save it on this computer and pick it here. The key is kept in the computer's secure keychain; it never leaves this device."),
];

pub fn t(lang: &str, k: &str) -> String {
    let (es, en) = maps();
    let primary = if lang == "en" { en } else { es };
    primary.get(k).or_else(|| es.get(k)).cloned().unwrap_or_else(|| k.to_string())
}

/// Kotlin-style "%s"/"%d" formatting, in order.
pub fn fmt(template: &str, args: &[&str]) -> String {
    let mut out = String::new(); let mut it = args.iter(); let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' { if let Some(&n) = chars.peek() { if n == 's' || n == 'd' { chars.next(); out.push_str(it.next().copied().unwrap_or("")); continue; } } }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn same_texts_as_android() {
        assert_eq!("COBRAR", t("es", "charge")); assert_eq!("Propina legal 10%", t("es", "tip_line")); assert_eq!("Service charge 10%", t("en", "tip_line"));
        assert_eq!("Quitar propina (para llevar)", t("es", "tip_waive")); assert_eq!("no_such_key", t("es", "no_such_key"));
        assert_eq!("11 productos", fmt(&t("es", "products_count"), &["11"]));
    }
}
