//! "Importar productos": port of `data/CatalogImport.kt`. A .zip with catalog.json plus the photos it names.
//! Safe to run more than once: products match by SKU and folders by name (case-insensitive). Sales are never touched.
use super::repos::{self, Category, Item};
use crate::core::{cart::TaxClass, ids};
use anyhow::{anyhow, Result};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportResult { pub folders_new: usize, pub folders_total: usize, pub added: usize, pub updated: usize, pub photos: usize }

#[derive(Debug)]
pub struct BadBundle(pub String);
impl std::fmt::Display for BadBundle { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "bad bundle: {}", self.0) } }
impl std::error::Error for BadBundle {}
fn bad(m: impl Into<String>) -> anyhow::Error { anyhow!(BadBundle(m.into())) }

pub fn read_zip<R: Read + std::io::Seek>(input: R) -> Result<HashMap<String, Vec<u8>>> {
    let mut z = zip::ZipArchive::new(input).map_err(|e| bad(format!("zip: {e}")))?;
    let mut files = HashMap::new();
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let name = e.name().replace('\\', "/").trim_start_matches('/').to_string();
        if e.is_dir() || name.contains("..") || name.starts_with("__MACOSX") { continue; }
        let mut buf = Vec::new(); e.read_to_end(&mut buf)?;
        files.insert(name, buf);
    }
    Ok(files)
}

pub fn import_zip_path(path: &Path, c: &mut Connection, img_dir: &Path) -> Result<ImportResult> {
    let f = std::fs::File::open(path)?;
    import_files(&read_zip(f)?, c, img_dir)
}

pub fn import_files(files: &HashMap<String, Vec<u8>>, c: &mut Connection, img_dir: &Path) -> Result<ImportResult> {
    let (json_name, json_bytes) = files.get_key_value("catalog.json")
        .or_else(|| files.iter().find(|(k, _)| k.ends_with("/catalog.json")))
        .ok_or_else(|| bad("no catalog.json"))?;
    let root: serde_json::Value = serde_json::from_slice(json_bytes).map_err(|e| bad(format!("json: {e}")))?;
    if root.get("format").and_then(|v| v.as_str()) != Some("cajitard-catalog") { return Err(bad("format")); }
    let base = json_name.strip_suffix("catalog.json").unwrap_or("").to_string();
    std::fs::create_dir_all(img_dir)?;
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
    let tx = c.transaction()?;
    // ---- folders: reuse one with the same name, else create it at the end
    let existing = repos::categories(&tx)?;
    let mut next_sort = existing.iter().map(|c| c.sort).max().unwrap_or(-1) + 1;
    let mut folder_ids: HashMap<String, String> = HashMap::new(); let mut folders_new = 0;
    for f in root.get("folders").and_then(|v| v.as_array()).cloned().unwrap_or_default() {
        let name = s(&f, "name").ok_or_else(|| bad("folder name"))?;
        let key = f.get("key").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| name.clone());
        let id = match existing.iter().find(|c| c.name.trim().to_lowercase() == name.to_lowercase()) {
            Some(hit) => hit.id.clone(),
            None => {
                let id = ids::uuid_v7();
                repos::upsert_category(&tx, &Category { id: id.clone(), name: name.clone(), name_en: s(&f, "nameEn"), color: None, sort: next_sort, art: s(&f, "art") })?;
                next_sort += 1; folders_new += 1; id
            }
        };
        folder_ids.insert(key, id);
    }
    // ---- products
    let (mut added, mut updated, mut photos) = (0, 0, 0);
    let mut per_folder: HashMap<Option<String>, i64> = HashMap::new();
    let products = root.get("products").and_then(|v| v.as_array()).ok_or_else(|| bad("products"))?;
    for p in products {
        let sku = s(p, "sku").ok_or_else(|| bad("sku"))?;
        let name = s(p, "name").ok_or_else(|| bad(format!("name {sku}")))?;
        let folder = match s(p, "folder") { Some(k) => Some(folder_ids.get(&k).cloned().ok_or_else(|| bad(format!("folder {k}")))?), None => None };
        let price = p.get("priceMinor").and_then(|v| v.as_i64()).ok_or_else(|| bad(format!("price {sku}")))?;
        if price < 0 { return Err(bad(format!("price {sku}"))); }
        let prev: Option<(String, Option<String>)> = tx.query_row("SELECT id, image_path FROM items WHERE sku=?", [&sku], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let id = prev.as_ref().map(|p| p.0.clone()).unwrap_or_else(ids::uuid_v7);
        let mut image = prev.as_ref().and_then(|p| p.1.clone());
        if let Some(ph) = s(p, "photo") {
            let bytes = files.get(&format!("{base}{ph}")).or_else(|| files.get(&ph)).ok_or_else(|| bad(format!("photo {ph}")))?;
            let hash: String = Sha256::digest(bytes).iter().take(6).map(|b| format!("{b:02x}")).collect();
            let out = img_dir.join(format!("{id}-{hash}.jpg"));
            if !out.exists() { let tmp = img_dir.join(format!("{id}-{hash}.jpg.tmp")); std::fs::write(&tmp, bytes)?; std::fs::rename(&tmp, &out)?; }
            image = Some(out.to_string_lossy().into_owned()); photos += 1;
        }
        let e = per_folder.entry(folder.clone()).or_insert(0); let sort = *e; *e += 1;
        let tc = s(p, "taxClass").and_then(|t| TaxClass::parse(&t)).unwrap_or(TaxClass::ItbisStandard);
        repos::upsert_item(&tx, &Item { id: id.clone(), category_id: folder, name, name_en: s(p, "nameEn"), kind: s(p, "kind").unwrap_or_else(|| "PRODUCT".into()),
            unit: s(p, "unit").unwrap_or_else(|| "UND".into()), price_minor: price, price_includes_tax: p.get("priceIncludesTax").and_then(|v| v.as_bool()).unwrap_or(true),
            cost_minor: None, tax_class: tc, track_stock: false, sort, image, art: None, description: s(p, "description") })?;
        tx.execute("UPDATE items SET sku=?, is_active=1, updated_at=? WHERE id=?", params![sku, ids::iso(), id])?;
        if prev.is_none() { added += 1 } else { updated += 1 }
    }
    let total: std::collections::HashSet<&String> = folder_ids.values().collect();
    let r = ImportResult { folders_new, folders_total: total.len(), added, updated, photos };
    tx.commit()?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::db;
    use std::io::Write;

    fn bundle(json: &str, photos: &[(&str, &[u8])]) -> HashMap<String, Vec<u8>> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("catalog.json", o).unwrap(); z.write_all(json.as_bytes()).unwrap();
            for (n, b) in photos { z.start_file(*n, o).unwrap(); z.write_all(b).unwrap(); }
            z.finish().unwrap();
        }
        buf.set_position(0);
        read_zip(buf).unwrap()
    }

    /// CatalogImportTest.twice_no_duplicates_reuses_folder_by_name_and_keeps_sales (ported, same expectations).
    #[test] fn twice_no_duplicates_reuses_folder_by_name_and_keeps_sales() {
        let mut c = db::open_memory().unwrap();
        repos::load_demo(&mut c).unwrap();
        repos::upsert_category(&c, &Category { id: "mine".into(), name: "Bebidas Frías".into(), name_en: None, color: None, sort: 9, art: None }).unwrap();
        let json = r#"{"format":"cajitard-catalog","folders":[{"key":"b","name":"bebidas frías","art":"drinks"},{"key":"n","name":"Nuevos"}],
            "products":[{"sku":"X-1","name":"Jugo","folder":"b","priceMinor":11800,"priceIncludesTax":true,"photo":"fotos/a.jpg","description":"Natural"},
                        {"sku":"X-2","name":"Té","folder":"n","priceMinor":5000}]}"#;
        let dir = tempfile::tempdir().unwrap(); let img = dir.path().join("img");
        let r1 = import_files(&bundle(json, &[("fotos/a.jpg", &[1, 2, 3])]), &mut c, &img).unwrap();
        assert_eq!(2, r1.added); assert_eq!(1, r1.folders_new); assert_eq!(1, r1.photos);
        let r2 = import_files(&bundle(json, &[("fotos/a.jpg", &[1, 2, 3])]), &mut c, &img).unwrap();
        assert_eq!(0, r2.added); assert_eq!(2, r2.updated); assert_eq!(0, r2.folders_new);
        let n: i64 = c.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap(); assert_eq!(8, n);
        let n: i64 = c.query_row("SELECT COUNT(*) FROM categories WHERE name='Nuevos'", [], |r| r.get(0)).unwrap(); assert_eq!(1, n);
        let jugo = repos::items(&c).unwrap().into_iter().find(|i| i.name == "Jugo").unwrap();
        assert_eq!(Some("mine".to_string()), jugo.category_id); assert_eq!(Some("Natural".to_string()), jugo.description);
        assert!(Path::new(jugo.image.as_ref().unwrap()).exists());
        assert_eq!(1, std::fs::read_dir(&img).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(&jugo.id)).count());
        // corrected price updates the same product by SKU
        let fixed = json.replace(r#""priceMinor":11800,"priceIncludesTax":true"#, r#""priceMinor":10000,"priceIncludesTax":false"#);
        let r3 = import_files(&bundle(&fixed, &[("fotos/a.jpg", &[1, 2, 3])]), &mut c, &img).unwrap();
        assert_eq!(0, r3.added); assert_eq!(2, r3.updated);
        let jugo2 = repos::items(&c).unwrap().into_iter().find(|i| i.name == "Jugo").unwrap();
        assert_eq!(jugo.id, jugo2.id); assert_eq!(10000, jugo2.price_minor); assert!(!jugo2.price_includes_tax);
    }

    #[test] fn bad_bundle_changes_nothing() {
        let mut c = db::open_memory().unwrap();
        let json = r#"{"format":"cajitard-catalog","folders":[{"key":"b","name":"B"}],"products":[{"sku":"Y","name":"Y","folder":"b","priceMinor":1,"photo":"fotos/missing.jpg"}]}"#;
        let dir = tempfile::tempdir().unwrap();
        let e = import_files(&bundle(json, &[]), &mut c, dir.path()).unwrap_err();
        assert!(e.downcast_ref::<BadBundle>().is_some());
        let n: i64 = c.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0)).unwrap(); assert_eq!(0, n);
    }

    /// The real Mala Noche No! bundle (when present on the box): 8 folders, 44 products, Frozen 7, Sin alcohol 4.
    #[test] fn real_malanoche_bundle() {
        let p = Path::new("/workspace/malanoche/malanocheno-catalogo.zip");
        if !p.exists() { return; }
        let mut c = db::open_memory().unwrap(); let dir = tempfile::tempdir().unwrap();
        let r = import_zip_path(p, &mut c, dir.path()).unwrap();
        assert_eq!(44, r.added); assert_eq!(8, r.folders_new);
        let cats = repos::categories(&c).unwrap(); let items = repos::items(&c).unwrap();
        let count = |n: &str| { let id = &cats.iter().find(|c| c.name == n).unwrap().id; items.iter().filter(|i| i.category_id.as_ref() == Some(id)).count() };
        assert_eq!(7, count("Frozen")); assert_eq!(4, count("Sin alcohol"));
        assert!(items.iter().all(|i| !i.price_includes_tax && i.image.is_some()));
    }
}
