use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::rngs::OsRng;
use rand::RngCore;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

const NONCE_LEN: usize = 12;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("Key derivation failed: {0}")]
    Kdf(String),
    #[error("Invalid encryption key length")]
    InvalidKey,
    #[error("Encryption failed")]
    EncryptFailed,
    #[error("Decryption failed (wrong password or corrupted data)")]
    DecryptFailed,
    #[error("Ciphertext is too short")]
    MalformedCiphertext,
}

/// Derives a 256-bit master key using Argon2id (32 MiB memory, 2 iterations, 1 lane).
pub fn derive_master_key(password: &str, salt: &[u8]) -> Result<[u8; 32], CryptoError> {
    if salt.len() < 16 {
        return Err(CryptoError::Kdf("Salt must be at least 16 bytes".into()));
    }
    let params =
        Params::new(32_768, 2, 1, Some(32)).map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = [0u8; 32];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    Ok(key)
}

/// Generates a human-readable 128-bit Recovery Key formatted as `VN26-XXXX-XXXX-...`.
pub fn generate_recovery_key() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    let upper = hex::encode_upper(bytes);
    let mut groups = vec!["VN26".to_string()];
    for chunk in upper.as_bytes().chunks(4) {
        if let Ok(part) = std::str::from_utf8(chunk) {
            groups.push(part.to_string());
        }
    }
    groups.join("-")
}

/// In-memory AES-256-GCM vault whose key material is zeroized automatically on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct CryptoVault {
    key: [u8; 32],
}

impl CryptoVault {
    pub fn from_key(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn from_password(password: &str, salt: &[u8]) -> Result<Self, CryptoError> {
        let key = derive_master_key(password, salt)?;
        Ok(Self { key })
    }

    pub fn raw_key_hex(&self) -> String {
        hex::encode(self.key)
    }

    /// Encrypts plaintext into `nonce (12 bytes) || ciphertext || tag`.
    pub fn encrypt_bytes(&self, plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoError::InvalidKey)?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext)
            .map_err(|_| CryptoError::EncryptFailed)?;
        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Decrypts `nonce (12 bytes) || ciphertext || tag` in memory (used for audio, attachments, and WebDAV objects).
    pub fn decrypt_bytes(&self, payload: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if payload.len() <= NONCE_LEN {
            return Err(CryptoError::MalformedCiphertext);
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key).map_err(|_| CryptoError::InvalidKey)?;
        let nonce = Nonce::from_slice(&payload[..NONCE_LEN]);
        cipher
            .decrypt(nonce, &payload[NONCE_LEN..])
            .map_err(|_| CryptoError::DecryptFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_argon2id_and_aes_gcm() {
        let salt = b"voicenote-test-salt-1234";
        let vault = CryptoVault::from_password("master-pass-42", salt).unwrap();
        let secret = b"Encrypted voice note audio payload";
        let enc = vault.encrypt_bytes(secret).unwrap();
        assert_ne!(enc, secret);
        let dec = vault.decrypt_bytes(&enc).unwrap();
        assert_eq!(dec, secret);
    }

    #[test]
    fn formats_recovery_key() {
        let key = generate_recovery_key();
        assert!(key.starts_with("VN26-"));
        assert_eq!(key.split('-').count(), 9);
    }
}
