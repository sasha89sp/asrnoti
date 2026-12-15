use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Sensitive user credentials and local DB key encrypted with Windows DPAPI or Android Keystore.
#[derive(Debug, Default, Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct StoredSecrets {
    pub gemini_api_key: String,
    pub webdav_password: String,
    #[serde(default)]
    pub local_llm_api_key: String,
    #[serde(default)]
    pub sqlcipher_key_hex: String,
    #[serde(default)]
    pub vault_master_hex: String,
    #[serde(default)]
    pub github_token: String,
}

#[derive(Clone, Copy)]
pub struct ExternalSecretHooks {
    pub put: fn(&str, &str) -> Result<(), String>,
    pub get: fn(&str) -> String,
}

static EXTERNAL_SECRET_HOOKS: OnceLock<ExternalSecretHooks> = OnceLock::new();

pub fn register_external_secret_hooks(hooks: ExternalSecretHooks) {
    let _ = EXTERNAL_SECRET_HOOKS.set(hooks);
}

/// Saves secrets encrypted via Windows DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`) or Android Keystore.
/// Never writes plaintext credentials to disk on any platform.
pub fn save_dpapi_secrets(path: &Path, secrets: &StoredSecrets) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let mut json = serde_json::to_vec(secrets).map_err(|e| e.to_string())?;
        let protected = dpapi_protect(&json);
        json.zeroize();
        let ciphertext = protected?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("dpapi.tmp");
        fs::write(&tmp, &ciphertext).map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(target_os = "android")]
    {
        let _ = path;
        let Some(hooks) = EXTERNAL_SECRET_HOOKS.get() else {
            return Err("Android Keystore JNI hooks are not initialized".into());
        };
        (hooks.put)("gemini_api_key", &secrets.gemini_api_key)?;
        (hooks.put)("webdav_password", &secrets.webdav_password)?;
        (hooks.put)("local_llm_api_key", &secrets.local_llm_api_key)?;
        (hooks.put)("sqlcipher_key_hex", &secrets.sqlcipher_key_hex)?;
        (hooks.put)("vault_master_hex", &secrets.vault_master_hex)?;
        (hooks.put)("github_token", &secrets.github_token)?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "android")))]
    {
        if let Some(hooks) = EXTERNAL_SECRET_HOOKS.get() {
            (hooks.put)("gemini_api_key", &secrets.gemini_api_key)?;
            (hooks.put)("webdav_password", &secrets.webdav_password)?;
            (hooks.put)("local_llm_api_key", &secrets.local_llm_api_key)?;
            (hooks.put)("sqlcipher_key_hex", &secrets.sqlcipher_key_hex)?;
            (hooks.put)("vault_master_hex", &secrets.vault_master_hex)?;
            (hooks.put)("github_token", &secrets.github_token)?;
        }
        let _ = path;
        Ok(())
    }
}

/// Loads secrets decrypted via Windows DPAPI (`CryptUnprotectData`) or Android Keystore.
pub fn load_dpapi_secrets(path: &Path) -> StoredSecrets {
    #[cfg(target_os = "windows")]
    {
        let Ok(ciphertext) = fs::read(path) else {
            return StoredSecrets::default();
        };
        let Ok(mut plaintext) = dpapi_unprotect(&ciphertext) else {
            return StoredSecrets::default();
        };
        let parsed = serde_json::from_slice::<StoredSecrets>(&plaintext).unwrap_or_default();
        plaintext.zeroize();
        parsed
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        if let Some(hooks) = EXTERNAL_SECRET_HOOKS.get() {
            return StoredSecrets {
                gemini_api_key: (hooks.get)("gemini_api_key"),
                webdav_password: (hooks.get)("webdav_password"),
                local_llm_api_key: (hooks.get)("local_llm_api_key"),
                sqlcipher_key_hex: (hooks.get)("sqlcipher_key_hex"),
                vault_master_hex: (hooks.get)("vault_master_hex"),
                github_token: (hooks.get)("github_token"),
            };
        }
        StoredSecrets::default()
    }
}

#[cfg(target_os = "windows")]
fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: plaintext.len() as u32,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err("Windows DPAPI CryptProtectData failed".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(result)
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err("Windows DPAPI CryptUnprotectData failed".into());
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(result)
}
