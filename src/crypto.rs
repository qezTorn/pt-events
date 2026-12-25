use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use anyhow::{Result, anyhow, bail};
use rand::RngCore;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Symmetric cipher wrapper for encrypting opt-in event API keys at rest (AES-256-GCM).
#[derive(Clone)]
pub struct KeyCipher {
    key: [u8; 32],
}

impl KeyCipher {
    pub fn new(key: [u8; 32]) -> Self {
        Self { key }
    }

    /// Encrypts plaintext into `nonce (12 bytes) || ciphertext || tag (16 bytes)`.
    pub fn encrypt(&self, plaintext: &str) -> Result<Vec<u8>> {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow!("AES-256-GCM encryption failed: {e}"))?;
        let mut out = Vec::with_capacity(12 + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Decrypts a blob produced by `encrypt` into a zeroizing string buffer.
    pub fn decrypt(&self, blob: &[u8]) -> Result<Zeroizing<String>> {
        if blob.len() < 12 + 16 {
            bail!("Encrypted key payload is truncated or corrupt");
        }
        let (nonce_bytes, ciphertext) = blob.split_at(12);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let nonce = Nonce::from_slice(nonce_bytes);
        let pt = cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| anyhow!("Failed to decrypt API key (wrong master key or corrupted data)"))?;
        let s = String::from_utf8(pt).map_err(|_| anyhow!("Decrypted API key is not valid UTF-8"))?;
        Ok(Zeroizing::new(s))
    }
}

/// Generates a 256-bit cryptographically random session token (hex) and its SHA-256 digest.
pub fn generate_session_token() -> (String, String) {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let hash = hash_session_token(&token);
    (token, hash)
}

pub fn hash_session_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

/// Generates a scoped PT Events Automation / Bot bearer token (`pte_<64 hex chars>`),
/// returning `(raw_token_shown_once, safe_prefix, sha256_hash_for_db)`.
pub fn generate_api_token() -> (String, String, String) {
    let mut raw = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw);
    let token = format!("pte_{}", hex::encode(raw));
    let prefix = token.chars().take(12).collect();
    let hash = hash_session_token(&token);
    (token, prefix, hash)
}

/// Returns a safe masked preview (last 4 characters) of a Torn API key.
pub fn key_last4(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.len() <= 4 {
        "****".to_string()
    } else {
        trimmed[trimmed.len() - 4..].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_aes_256_gcm() {
        let cipher = KeyCipher::new([42u8; 32]);
        let secret = "AbCdEfGh12345678";
        let enc1 = cipher.encrypt(secret).unwrap();
        let enc2 = cipher.encrypt(secret).unwrap();
        assert_ne!(enc1, enc2, "Each encryption must use a fresh random nonce");
        assert_eq!(cipher.decrypt(&enc1).unwrap().as_str(), secret);
        assert_eq!(cipher.decrypt(&enc2).unwrap().as_str(), secret);
    }

    #[test]
    fn wrong_master_key_fails_decryption() {
        let c1 = KeyCipher::new([1u8; 32]);
        let c2 = KeyCipher::new([2u8; 32]);
        let enc = c1.encrypt("SecretTornApiKey").unwrap();
        assert!(c2.decrypt(&enc).is_err());
    }
}
