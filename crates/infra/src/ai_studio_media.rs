use crate::crypto::CryptoVault;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::GenericImageView;
use sha2::{Digest, Sha256};

const MAX_UNCOMPRESSED_IMAGE_BYTES: usize = 1_200_000;

/// Computes a deterministic SHA-256 hex digest for attachment session caching.
pub fn attachment_sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Downscales large JPEG/PNG images (e.g. receipt photos) to `max_dim` (default 1600px)
/// and re-encodes as compact JPEG (quality 82) before sending to Gemini or Local Vision.
/// Originals saved in E2EE blobs remain completely lossless and untouched.
pub fn compress_image_for_ai(bytes: &[u8], mime: &str, max_dim: u32) -> (Vec<u8>, String) {
    let low = mime.to_ascii_lowercase();
    if !low.starts_with("image/jpeg") && !low.starts_with("image/jpg") && !low.starts_with("image/png")
    {
        return (bytes.to_vec(), mime.to_string());
    }
    let Ok(img) = image::load_from_memory(bytes) else {
        return (bytes.to_vec(), mime.to_string());
    };
    let (w, h) = img.dimensions();
    if w <= max_dim && h <= max_dim && bytes.len() <= MAX_UNCOMPRESSED_IMAGE_BYTES {
        return (bytes.to_vec(), mime.to_string());
    }
    let resized = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let mut out = Vec::with_capacity(bytes.len().min(320_000));
    let mut enc = JpegEncoder::new_with_quality(&mut out, 82);
    if enc.encode_image(&rgb).is_ok() && !out.is_empty() && out.len() < bytes.len() {
        return (out, "image/jpeg".to_string());
    }
    (bytes.to_vec(), mime.to_string())
}

/// Encrypts an offline-queued AI Studio request payload with AES-256-GCM when E2EE vault is unlocked.
pub fn encrypt_queued_payload_e2ee(vault: Option<&CryptoVault>, plain_json: &[u8]) -> Vec<u8> {
    match vault {
        Some(v) => v.encrypt_bytes(plain_json).unwrap_or_else(|_| plain_json.to_vec()),
        None => plain_json.to_vec(),
    }
}

/// Decrypts an offline-queued AI Studio request payload (with graceful fallback for plaintext items).
pub fn decrypt_queued_payload_e2ee(vault: Option<&CryptoVault>, stored: &[u8]) -> Vec<u8> {
    match vault {
        Some(v) => v.decrypt_bytes(stored).unwrap_or_else(|_| stored.to_vec()),
        None => stored.to_vec(),
    }
}
