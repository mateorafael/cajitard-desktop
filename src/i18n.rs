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
        (es, en)
    })
}

const DESKTOP: &[(&str, &str, &str)] = &[
    ("import_products", "Importar productos", "Import products"),
    ("import_pick", "Escoge el archivo .zip del catálogo", "Choose the catalog .zip file"),
    ("import_failed", "No se pudo importar ese archivo", "Couldn't import that file"),
    ("about", "Acerca de CajitaRD", "About CajitaRD"),
    ("copy_text", "Copiar texto", "Copy text"),
    ("copied", "Copiado. Pégalo donde quieras.", "Copied. Paste it anywhere."),
    ("soon", "Esto llega en la próxima versión de escritorio.", "This is coming in the next desktop version."),
    ("upd_new_badge", "Nueva", "New"),
    ("upd_checking", "Buscando actualizaciones…", "Checking for updates…"),
    ("upd_available_desktop", "Hay una versión nueva (%s). Ve a Menú → Buscar actualizaciones.", "A new version (%s) is available. Go to Menu → Check for updates."),
    ("upd_downloading_desktop", "Descargando la versión %s en tu navegador. Ábrela para instalar.", "Downloading version %s in your browser. Open it to install."),
    ("upd_uptodate_desktop", "Ya tienes la última versión.", "You have the latest version."),
    ("upd_offline_desktop", "No se pudo buscar. Revisa el internet.", "Couldn't check. Check the internet connection."),
    ("import_running", "Importando productos…", "Importing products…"),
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
