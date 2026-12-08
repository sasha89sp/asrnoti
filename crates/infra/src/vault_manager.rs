use crate::atomic_fs::{load_json_or_default, save_json_atomic, FsError};
use crate::crypto::{derive_master_key, generate_recovery_key, CryptoError, CryptoVault};
use base64::Engine;
use chrono::Utc;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use voicenote_core::{generate_joplin_id, IntegritySummary};

const VERIFIER_PLAINTEXT: &[u8] = b"VOICENOTE_VAULT_OK_V1";

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("Filesystem error: {0}")]
    Fs(#[from] FsError),
    #[error("Crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("Мастер-пароль слишком короткий (минимум 4 символа)")]
    WeakPassword,
    #[error("Хранилище ещё не инициализировано")]
    NotInitialized,
    #[error("Неверный мастер-пароль или ключ восстановления")]
    WrongCredentials,
    #[error("Некорректный формат vault.meta: {0}")]
    MalformedMeta(String),
}

/// Persisted cryptographic metadata stored in `UserData/db/vault.meta` (and synced to WebDAV).
/// Never stores plaintext master passwords or unwrapped master keys.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultHeader {
    pub vault_id: String,
    pub rev: u64,
    pub seq: u64,
    pub kdf_salt_hex: String,
    pub recovery_salt_hex: String,
    pub verifier_enc_b64: String,
    pub recovery_wrapped_key_b64: String,
    #[serde(default)]
    pub password_wrapped_key_b64: String,
    #[serde(default)]
    pub integrity_enc_b64: String,
    #[serde(default)]
    pub integrity_plain: Option<IntegritySummary>,
    pub updated_at_ms: i64,
}

/// Encodes an `IntegritySummary` into a `VaultHeader` (AES-256-GCM encrypted when a vault key is available).
pub fn encode_integrity_into_header(
    header: &mut VaultHeader,
    summary: &IntegritySummary,
    vault: Option<&CryptoVault>,
) {
    if let Some(v) = vault {
        if let Ok(raw) = serde_json::to_vec(summary) {
            if let Ok(enc) = v.encrypt_bytes(&raw) {
                header.integrity_enc_b64 = base64::engine::general_purpose::STANDARD.encode(enc);
                header.integrity_plain = None;
                return;
            }
        }
    }
    header.integrity_enc_b64.clear();
    header.integrity_plain = Some(summary.clone());
}

/// Decodes an `IntegritySummary` from a `VaultHeader` (decrypts `integrity_enc_b64` if present).
pub fn decode_integrity_from_header(
    header: &VaultHeader,
    vault: Option<&CryptoVault>,
) -> Option<IntegritySummary> {
    if !header.integrity_enc_b64.trim().is_empty() {
        let v = vault?;
        let enc = base64::engine::general_purpose::STANDARD
            .decode(header.integrity_enc_b64.trim())
            .ok()?;
        let plain = v.decrypt_bytes(&enc).ok()?;
        return serde_json::from_slice::<IntegritySummary>(&plain).ok();
    }
    header.integrity_plain.clone()
}

impl VaultHeader {
    pub fn is_initialized(&self) -> bool {
        !self.vault_id.is_empty() && !self.verifier_enc_b64.is_empty()
    }
}

/// Manages local E2EE vault setup, master-password unlock, and Recovery Key recovery.
pub struct VaultManager {
    meta_path: PathBuf,
    header: VaultHeader,
    unlocked_vault: Option<Arc<CryptoVault>>,
}

impl VaultManager {
    pub fn load(meta_path: PathBuf) -> Self {
        let header = load_json_or_default::<VaultHeader>(&meta_path).unwrap_or_default();
        Self {
            meta_path,
            header,
            unlocked_vault: None,
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.header.is_initialized()
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked_vault.is_some()
    }

    pub fn header(&self) -> &VaultHeader {
        &self.header
    }

    pub fn vault(&self) -> Option<&CryptoVault> {
        self.unlocked_vault.as_deref()
    }

    pub fn vault_arc(&self) -> Option<Arc<CryptoVault>> {
        self.unlocked_vault.clone()
    }

    pub fn lock(&mut self) {
        self.unlocked_vault = None;
    }

    pub fn bump_revision(&mut self, new_rev: u64, new_seq: u64) -> Result<(), VaultError> {
        self.header.rev = new_rev;
        self.header.seq = new_seq;
        self.header.updated_at_ms = Utc::now().timestamp_millis();
        save_json_atomic(&self.meta_path, &self.header)?;
        Ok(())
    }

    pub fn update_integrity(&mut self, summary: &IntegritySummary) -> Result<(), VaultError> {
        let vault_ref = self.unlocked_vault.as_deref();
        encode_integrity_into_header(&mut self.header, summary, vault_ref);
        self.header.updated_at_ms = Utc::now().timestamp_millis();
        save_json_atomic(&self.meta_path, &self.header)?;
        Ok(())
    }

    pub fn decoded_integrity(&self) -> Option<IntegritySummary> {
        decode_integrity_from_header(&self.header, self.unlocked_vault.as_deref())
    }

    /// Initializes a brand-new E2EE vault with Argon2id + AES-256-GCM and returns a one-time Recovery Key.
    pub fn initialize_with_password(&mut self, password: &str) -> Result<String, VaultError> {
        if password.trim().len() < 4 {
            return Err(VaultError::WeakPassword);
        }
        let mut salt = [0u8; 24];
        let mut recovery_salt = [0u8; 24];
        OsRng.fill_bytes(&mut salt);
        OsRng.fill_bytes(&mut recovery_salt);

        let master_key = derive_master_key(password, &salt)?;
        let vault = CryptoVault::from_key(master_key);
        let verifier = vault.encrypt_bytes(VERIFIER_PLAINTEXT)?;

        let recovery_key = generate_recovery_key();
        let recovery_wrap_vault = CryptoVault::from_password(&recovery_key, &recovery_salt)?;
        let wrapped_master = recovery_wrap_vault.encrypt_bytes(&master_key)?;

        let b64 = base64::engine::general_purpose::STANDARD;
        self.header = VaultHeader {
            vault_id: generate_joplin_id(),
            rev: self.header.rev.max(1),
            seq: self.header.seq.max(1),
            kdf_salt_hex: hex::encode(salt),
            recovery_salt_hex: hex::encode(recovery_salt),
            verifier_enc_b64: b64.encode(verifier),
            recovery_wrapped_key_b64: b64.encode(wrapped_master),
            password_wrapped_key_b64: String::new(),
            integrity_enc_b64: String::new(),
            integrity_plain: None,
            updated_at_ms: Utc::now().timestamp_millis(),
        };
        save_json_atomic(&self.meta_path, &self.header)?;
        self.unlocked_vault = Some(Arc::new(vault));
        Ok(recovery_key)
    }

    /// Verifies the master password against the authenticated AES-256-GCM verifier tag.
    pub fn unlock_with_password(&mut self, password: &str) -> Result<(), VaultError> {
        if !self.is_initialized() {
            return Err(VaultError::NotInitialized);
        }
        let salt = hex::decode(&self.header.kdf_salt_hex)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let verifier_bytes = base64::engine::general_purpose::STANDARD
            .decode(&self.header.verifier_enc_b64)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;

        let candidate = if !self.header.password_wrapped_key_b64.is_empty() {
            let wrap_vault = CryptoVault::from_password(password, &salt)?;
            let wrapped = base64::engine::general_purpose::STANDARD
                .decode(&self.header.password_wrapped_key_b64)
                .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
            let raw_key = wrap_vault
                .decrypt_bytes(&wrapped)
                .map_err(|_| VaultError::WrongCredentials)?;
            let key_arr: [u8; 32] = raw_key
                .try_into()
                .map_err(|_| VaultError::MalformedMeta("Invalid master key length".into()))?;
            CryptoVault::from_key(key_arr)
        } else {
            CryptoVault::from_password(password, &salt)?
        };
        let decrypted = candidate
            .decrypt_bytes(&verifier_bytes)
            .map_err(|_| VaultError::WrongCredentials)?;
        if decrypted != VERIFIER_PLAINTEXT {
            return Err(VaultError::WrongCredentials);
        }
        self.unlocked_vault = Some(Arc::new(candidate));
        Ok(())
    }

    /// Unwraps the master key using the Recovery Key (`VN26-...`) and unlocks the vault.
    pub fn unlock_with_recovery_key(&mut self, recovery_key: &str) -> Result<(), VaultError> {
        if !self.is_initialized() {
            return Err(VaultError::NotInitialized);
        }
        let rec_salt = hex::decode(&self.header.recovery_salt_hex)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let wrapped = base64::engine::general_purpose::STANDARD
            .decode(&self.header.recovery_wrapped_key_b64)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;

        let wrap_vault = CryptoVault::from_password(recovery_key.trim(), &rec_salt)?;
        let raw_key = wrap_vault
            .decrypt_bytes(&wrapped)
            .map_err(|_| VaultError::WrongCredentials)?;
        let key_arr: [u8; 32] = raw_key
            .try_into()
            .map_err(|_| VaultError::MalformedMeta("Invalid master key length".into()))?;
        let candidate = CryptoVault::from_key(key_arr);

        let verifier_bytes = base64::engine::general_purpose::STANDARD
            .decode(&self.header.verifier_enc_b64)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let decrypted = candidate
            .decrypt_bytes(&verifier_bytes)
            .map_err(|_| VaultError::WrongCredentials)?;
        if decrypted != VERIFIER_PLAINTEXT {
            return Err(VaultError::WrongCredentials);
        }
        self.unlocked_vault = Some(Arc::new(candidate));
        Ok(())
    }

    pub fn master_key_hex(&self) -> Option<String> {
        self.unlocked_vault.as_ref().map(|v| v.raw_key_hex())
    }

    pub fn unlock_with_raw_key_hex(&mut self, hex_key: &str) -> Result<(), VaultError> {
        if !self.is_initialized() {
            return Err(VaultError::NotInitialized);
        }
        let raw = hex::decode(hex_key.trim())
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let key_arr: [u8; 32] = raw
            .try_into()
            .map_err(|_| VaultError::WrongCredentials)?;
        let candidate = CryptoVault::from_key(key_arr);
        let verifier_bytes = base64::engine::general_purpose::STANDARD
            .decode(&self.header.verifier_enc_b64)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let decrypted = candidate
            .decrypt_bytes(&verifier_bytes)
            .map_err(|_| VaultError::WrongCredentials)?;
        if decrypted != VERIFIER_PLAINTEXT {
            return Err(VaultError::WrongCredentials);
        }
        self.unlocked_vault = Some(Arc::new(candidate));
        Ok(())
    }

    pub fn adopt_remote_header(&mut self, remote_bytes: &[u8]) -> Result<bool, VaultError> {
        let remote: VaultHeader = serde_json::from_slice(remote_bytes)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        if !remote.is_initialized() {
            return Ok(false);
        }
        if !self.is_initialized() {
            self.header = remote;
            self.unlocked_vault = None;
            save_json_atomic(&self.meta_path, &self.header)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn change_password(&mut self, new_password: &str) -> Result<String, VaultError> {
        if !self.is_initialized() {
            return Err(VaultError::NotInitialized);
        }
        if new_password.trim().len() < 4 {
            return Err(VaultError::WeakPassword);
        }
        let Some(current) = self.unlocked_vault.as_ref() else {
            return Err(VaultError::WrongCredentials);
        };
        let master_hex = current.raw_key_hex();
        let raw_vec = hex::decode(master_hex)
            .map_err(|e| VaultError::MalformedMeta(e.to_string()))?;
        let master_key: [u8; 32] = raw_vec
            .try_into()
            .map_err(|_| VaultError::MalformedMeta("Invalid master key".into()))?;

        let mut salt = [0u8; 24];
        let mut recovery_salt = [0u8; 24];
        OsRng.fill_bytes(&mut salt);
        OsRng.fill_bytes(&mut recovery_salt);

        let pw_wrap_vault = CryptoVault::from_password(new_password, &salt)?;
        let pw_wrapped_master = pw_wrap_vault.encrypt_bytes(&master_key)?;
        let same_vault = CryptoVault::from_key(master_key);
        let verifier = same_vault.encrypt_bytes(VERIFIER_PLAINTEXT)?;

        let recovery_key = generate_recovery_key();
        let recovery_wrap_vault = CryptoVault::from_password(&recovery_key, &recovery_salt)?;
        let wrapped_master = recovery_wrap_vault.encrypt_bytes(&master_key)?;

        let b64 = base64::engine::general_purpose::STANDARD;
        self.header.rev = self.header.rev.saturating_add(1);
        self.header.seq = self.header.seq.saturating_add(1);
        self.header.kdf_salt_hex = hex::encode(salt);
        self.header.recovery_salt_hex = hex::encode(recovery_salt);
        self.header.verifier_enc_b64 = b64.encode(verifier);
        self.header.recovery_wrapped_key_b64 = b64.encode(wrapped_master);
        self.header.password_wrapped_key_b64 = b64.encode(pw_wrapped_master);
        self.header.updated_at_ms = Utc::now().timestamp_millis();
        save_json_atomic(&self.meta_path, &self.header)?;
        self.unlocked_vault = Some(Arc::new(same_vault));
        Ok(recovery_key)
    }

    pub fn meta_path(&self) -> &Path {
        &self.meta_path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn initializes_verifies_password_and_recovers_via_recovery_key() {
        let dir = env::temp_dir().join(format!("vn_vault_test_{}", generate_joplin_id()));
        let mut mgr = VaultManager::load(dir.join("vault.meta"));
        let recovery_key = mgr.initialize_with_password("Secret#2026").unwrap();
        assert!(recovery_key.starts_with("VN26-"));
        assert!(mgr.is_unlocked());

        mgr.lock();
        assert!(!mgr.is_unlocked());
        assert!(mgr.unlock_with_password("wrong-pass").is_err());
        assert!(mgr.unlock_with_password("Secret#2026").is_ok());

        mgr.lock();
        assert!(mgr.unlock_with_recovery_key(&recovery_key).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
