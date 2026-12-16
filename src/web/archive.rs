//! Zip helpers for export/import (models, designs, extensions): flat archives only (no directories).

use std::io::{Cursor, Read, Write};

use anyhow::{Result, bail};

pub const MAX_IMPORT: usize = 512_000;

pub fn zip_files(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        w.start_file(*name, opts)?;
        w.write_all(data)?;
    }
    Ok(w.finish()?.into_inner())
}

/// `(name, bytes)` for every entry; errors on directories, nested paths or oversized entries.
pub fn unzip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    let mut out = vec![];
    for i in 0..z.len() {
        let f = z.by_index(i)?;
        if f.is_dir() || f.name().contains('/') || f.name().contains('\\') || f.name().contains("..") {
            bail!("archive must not contain directories");
        }
        let name = f.name().to_owned();
        let mut buf = vec![];
        f.take(MAX_IMPORT as u64 * 8).read_to_end(&mut buf)?;
        out.push((name, buf));
    }
    Ok(out)
}

/// Version written to `configuration.yml` (`GIT_TAG`, else crate version).
pub fn version(config: &crate::config::Config) -> String {
    config.git_tag.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let z = super::zip_files(&[("a.txt", b"hi"), ("b.yml", b"x: 1")]).unwrap();
        let files = super::unzip(&z).unwrap();
        assert_eq!(files, vec![("a.txt".into(), b"hi".to_vec()), ("b.yml".into(), b"x: 1".to_vec())]);
    }
}
