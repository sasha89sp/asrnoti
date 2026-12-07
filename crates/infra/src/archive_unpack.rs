use crate::atomic_fs::resolve_confined_path;
use crate::stt::SttError;
use bzip2_rs::DecoderReader;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Tar,
    TarBz2,
    Zip,
    RawBinary,
}

pub fn detect_archive_kind_from_url(url: &str) -> ArchiveKind {
    let clean = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if clean.ends_with(".tar.bz2") || clean.ends_with(".tbz2") {
        ArchiveKind::TarBz2
    } else if clean.ends_with(".tar") {
        ArchiveKind::Tar
    } else if clean.ends_with(".zip") {
        ArchiveKind::Zip
    } else {
        ArchiveKind::RawBinary
    }
}

pub fn detect_archive_kind_from_magic(path: &Path) -> Option<ArchiveKind> {
    let mut file = File::open(path).ok()?;
    let mut head = [0u8; 4];
    let n = io::Read::read(&mut file, &mut head).ok()?;
    if n >= 3 && &head[..3] == b"BZh" {
        return Some(ArchiveKind::TarBz2);
    }
    if n >= 4 && &head[..4] == b"PK\x03\x04" {
        return Some(ArchiveKind::Zip);
    }
    None
}

/// Unpacks `.tar`, `.tar.bz2`, or `.zip` safely inside `target_dir` and removes the archive file.
pub fn unpack_and_remove_archive(
    archive_path: &Path,
    target_dir: &Path,
    kind: ArchiveKind,
) -> Result<(), SttError> {
    match kind {
        ArchiveKind::RawBinary => return Ok(()),
        ArchiveKind::Tar => unpack_tar_reader(
            File::open(archive_path).map_err(|e| SttError::EngineFailure(e.to_string()))?,
            target_dir,
        )?,
        ArchiveKind::TarBz2 => {
            let f = File::open(archive_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
            unpack_tar_reader(DecoderReader::new(f), target_dir)?;
        }
        ArchiveKind::Zip => unpack_zip_safely(archive_path, target_dir)?,
    }
    let _ = fs::remove_file(archive_path);
    Ok(())
}

/// Repairs legacy downloads where a `.tar.bz2` or `.zip` archive was saved as `model.bin` unextracted.
pub fn repair_unextracted_model_bin(model_dir: &Path) -> Result<bool, SttError> {
    let legacy = model_dir.join("model.bin");
    if !legacy.is_file() {
        return Ok(false);
    }
    let Some(kind) = detect_archive_kind_from_magic(&legacy) else {
        return Ok(false);
    };
    unpack_and_remove_archive(&legacy, model_dir, kind)?;
    Ok(true)
}

fn unpack_tar_reader<R: io::Read>(reader: R, target_dir: &Path) -> Result<(), SttError> {
    let mut archive = tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|e| SttError::EngineFailure(format!("Ошибка чтения tar-архива модели: {e}")))?;
    let mut unpacked_files = 0usize;
    for entry_res in entries {
        let mut entry = entry_res
            .map_err(|e| SttError::EngineFailure(format!("Повреждённая запись в tar-архиве: {e}")))?;
        let rel = entry
            .path()
            .map_err(|e| SttError::EngineFailure(e.to_string()))?
            .to_path_buf();
        if let Ok(dest) = resolve_confined_path(target_dir, &rel) {
            if entry.header().entry_type().is_dir() {
                fs::create_dir_all(&dest).map_err(|e| SttError::EngineFailure(e.to_string()))?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(|e| SttError::EngineFailure(e.to_string()))?;
                }
                entry
                    .unpack(&dest)
                    .map_err(|e| SttError::EngineFailure(format!("Ошибка распаковки {}: {e}", dest.display())))?;
                unpacked_files += 1;
            }
        }
    }
    if unpacked_files == 0 {
        return Err(SttError::EngineFailure(
            "Архив модели не содержит распакованных файлов".into(),
        ));
    }
    Ok(())
}

fn unpack_zip_safely(zip_path: &Path, target_dir: &Path) -> Result<(), SttError> {
    let file = File::open(zip_path).map_err(|e| SttError::EngineFailure(e.to_string()))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| SttError::EngineFailure(format!("Ошибка открытия zip-архива модели: {e}")))?;
    let mut unpacked_files = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| SttError::EngineFailure(format!("Ошибка чтения zip-элемента: {e}")))?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let Ok(dest) = resolve_confined_path(target_dir, &rel) else {
            continue;
        };
        if entry.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| SttError::EngineFailure(e.to_string()))?;
        } else {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| SttError::EngineFailure(e.to_string()))?;
            }
            let mut out = File::create(&dest).map_err(|e| SttError::EngineFailure(e.to_string()))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| SttError::EngineFailure(format!("Ошибка распаковки {}: {e}", dest.display())))?;
            unpacked_files += 1;
        }
    }
    if unpacked_files == 0 {
        return Err(SttError::EngineFailure(
            "ZIP-архив модели не содержит распакованных файлов".into(),
        ));
    }
    Ok(())
}
