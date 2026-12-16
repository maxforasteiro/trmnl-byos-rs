//! Screen image file storage (Shrine layout, spec jobs.md §6): `<public_root>/uploads/<hex32>.<ext>`, cache in `uploads/cache/`.
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rand::RngCore;

fn valid_ext(ext: &str) -> bool {
    !ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Ids are `<32 hex>.<ext>` only; anything else (path traversal) is rejected.
pub fn valid_id(id: &str) -> bool {
    id.split_once('.').is_some_and(|(h, e)| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()) && valid_ext(e))
}

fn dir(root: &Path, cache: bool) -> PathBuf {
    let d = root.join("uploads");
    if cache { d.join("cache") } else { d }
}

pub fn path(root: &Path, id: &str) -> Result<PathBuf> {
    if !valid_id(id) {
        bail!("invalid storage id: {id:?}");
    }
    Ok(dir(root, false).join(id))
}

fn put_in(root: &Path, bytes: &[u8], ext: &str, cache: bool) -> Result<String> {
    if !valid_ext(ext) {
        bail!("invalid extension: {ext:?}");
    }
    let mut raw = [0u8; 16];
    rand::rng().fill_bytes(&mut raw);
    let id = format!("{}.{}", hex::encode(raw), ext.to_ascii_lowercase());
    let d = dir(root, cache);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join(format!(".{id}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, d.join(&id))?;
    Ok(id)
}

/// Write to the store; returns the id.
pub fn put(root: &Path, bytes: &[u8], ext: &str) -> Result<String> {
    put_in(root, bytes, ext, false)
}

/// Write to the cache area (uploads in flight); promote with [`promote`].
pub fn put_cache(root: &Path, bytes: &[u8], ext: &str) -> Result<String> {
    put_in(root, bytes, ext, true)
}

/// Move a cached file to the store under a new id.
pub fn promote(root: &Path, cache_id: &str) -> Result<String> {
    if !valid_id(cache_id) {
        bail!("invalid storage id: {cache_id:?}");
    }
    let ext = cache_id.rsplit('.').next().unwrap_or("bin");
    let bytes = std::fs::read(dir(root, true).join(cache_id))?;
    put(root, &bytes, ext)
}

pub fn read(root: &Path, id: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(path(root, id)?)?)
}

/// Delete from store; missing file is fine.
pub fn delete(root: &Path, id: &str) -> Result<()> {
    match std::fs::remove_file(path(root, id)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

pub fn delete_cache(root: &Path, id: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("invalid storage id: {id:?}");
    }
    match std::fs::remove_file(dir(root, true).join(id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_guard() {
        let t = tempfile::tempdir().unwrap();
        let id = put(t.path(), b"abc", "PNG").unwrap();
        assert!(valid_id(&id) && id.ends_with(".png"));
        assert_eq!(read(t.path(), &id).unwrap(), b"abc");
        let c = put_cache(t.path(), b"x", "bmp").unwrap();
        let p = promote(t.path(), &c).unwrap();
        assert_eq!(read(t.path(), &p).unwrap(), b"x");
        delete_cache(t.path(), &c).unwrap();
        delete(t.path(), &id).unwrap();
        delete(t.path(), &id).unwrap();
        assert!(read(t.path(), &id).is_err());
        assert!(path(t.path(), "../etc/passwd").is_err());
        assert!(put(t.path(), b"", "a/b").is_err());
    }
}
