//! ChaCha20-Poly1305 decryption for audio chunks.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use snapcast_proto::f32lz4::{derive_encryption_key, split_encrypted_chunk};
#[cfg(test)]
use snapcast_proto::f32lz4::{CRYPTO_KEY_LEN, CRYPTO_NONCE_LEN, CRYPTO_TAG_LEN};

/// Audio chunk decryptor.
pub struct ChunkDecryptor {
    cipher: ChaCha20Poly1305,
}

impl ChunkDecryptor {
    /// Create from PSK and session salt.
    pub fn new(psk: &str, salt: &[u8]) -> Self {
        let key = derive_encryption_key(psk.as_bytes(), salt);
        Self {
            cipher: ChaCha20Poly1305::new(&key.into()),
        }
    }

    /// Decrypt a chunk. Input: `[nonce][ciphertext + tag]`.
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, chacha20poly1305::Error> {
        let (nonce_bytes, ciphertext) = split_encrypted_chunk(data).ok_or(chacha20poly1305::Error)?;
        let nonce = Nonce::from(nonce_bytes);
        self.cipher.decrypt(&nonce, ciphertext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn random_salt() -> [u8; 16] {
        static SALT_COUNTER: AtomicU64 = AtomicU64::new(0);
        let counter = SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let lo = counter.to_le_bytes();
        let hi = counter.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_le_bytes();
        std::array::from_fn(|idx| if idx < 8 { lo[idx] } else { hi[idx - 8] })
    }

    fn random_nonce() -> [u8; CRYPTO_NONCE_LEN] {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut nonce = [0u8; CRYPTO_NONCE_LEN];
        nonce[..8].copy_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        nonce
    }

    fn encrypt_chunk(
        psk: &str,
        salt: &[u8],
        nonce: [u8; CRYPTO_NONCE_LEN],
        plaintext: &[u8],
    ) -> Vec<u8> {
        let key = derive_encryption_key(psk.as_bytes(), salt);
        let cipher = ChaCha20Poly1305::new(&key.into());
        let ciphertext = cipher
            .encrypt(&Nonce::from(nonce), plaintext)
            .expect("test encryption should succeed");
        let mut out = Vec::with_capacity(CRYPTO_NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        out
    }

    #[test]
    fn derive_key_is_deterministic_and_salt_sensitive() {
        let psk = b"my-psk";
        let salt_a = random_salt();
        let salt_b = random_salt();
        let key1 = derive_encryption_key(psk, &salt_a);
        let key2 = derive_encryption_key(psk, &salt_a);
        let key3 = derive_encryption_key(psk, &salt_b);
        assert_eq!(key1, key2);
        assert_ne!(key1, key3);
    }

    #[test]
    fn derive_key_has_expected_length() {
        let salt = random_salt();
        let key = derive_encryption_key(b"my-psk", &salt);
        assert_eq!(key.len(), CRYPTO_KEY_LEN);
    }

    #[test]
    fn decrypt_roundtrip_succeeds() {
        let psk = "key";
        let salt = random_salt();
        let nonce = random_nonce();
        let plaintext = b"snapcast-audio-frame";
        let chunk = encrypt_chunk(psk, &salt, nonce, plaintext);

        let dec = ChunkDecryptor::new(psk, &salt);
        let out = dec.decrypt(&chunk).unwrap();
        assert_eq!(out, plaintext);
    }

    #[test]
    fn decrypt_roundtrip_empty_plaintext_succeeds() {
        let psk = "key";
        let salt = random_salt();
        let nonce = [3u8; CRYPTO_NONCE_LEN];
        let chunk = encrypt_chunk(psk, &salt, nonce, b"");

        let dec = ChunkDecryptor::new(psk, &salt);
        let out = dec.decrypt(&chunk).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn decrypt_short_input_fails() {
        let salt = random_salt();
        let dec = ChunkDecryptor::new("key", &salt);
        for len in [
            0,
            CRYPTO_NONCE_LEN - 1,
            CRYPTO_NONCE_LEN,
            CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN - 1,
        ] {
            assert!(
                dec.decrypt(&vec![0u8; len]).is_err(),
                "length {len} should be rejected"
            );
        }
    }

    #[test]
    fn decrypt_exact_minimum_length_is_rejected() {
        let salt = random_salt();
        let dec = ChunkDecryptor::new("key", &salt);
        let frame = vec![0u8; CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN];
        assert!(dec.decrypt(&frame).is_err());
    }

    #[test]
    fn decrypt_with_tampered_nonce_fails() {
        let psk = "key";
        let salt = random_salt();
        let nonce = random_nonce();
        let plaintext = b"hello";
        let mut chunk = encrypt_chunk(psk, &salt, nonce, plaintext);
        chunk[0] ^= 0x01;

        let dec = ChunkDecryptor::new(psk, &salt);
        assert!(dec.decrypt(&chunk).is_err());
    }

    #[test]
    fn decrypt_with_tampered_ciphertext_fails() {
        let psk = "key";
        let salt = random_salt();
        let nonce = [9u8; CRYPTO_NONCE_LEN];
        let plaintext = b"hello";
        let mut chunk = encrypt_chunk(psk, &salt, nonce, plaintext);
        chunk[CRYPTO_NONCE_LEN] ^= 0x01;

        let dec = ChunkDecryptor::new(psk, &salt);
        assert!(dec.decrypt(&chunk).is_err());
    }

    #[test]
    fn decrypt_with_tampered_tag_fails() {
        let psk = "key";
        let salt = random_salt();
        let nonce = [8u8; CRYPTO_NONCE_LEN];
        let plaintext = b"tag-check";
        let mut chunk = encrypt_chunk(psk, &salt, nonce, plaintext);
        let last = chunk.len() - 1;
        chunk[last] ^= 0x01;

        let dec = ChunkDecryptor::new(psk, &salt);
        assert!(dec.decrypt(&chunk).is_err());
    }

    #[test]
    fn wrong_key_fails() {
        let salt = random_salt();
        let nonce = random_nonce();
        let plaintext = b"authentic-frame";
        let chunk = encrypt_chunk("right-key", &salt, nonce, plaintext);
        let dec = ChunkDecryptor::new("wrong-key", &salt);
        assert!(dec.decrypt(&chunk).is_err());
    }

    #[test]
    fn wrong_salt_fails() {
        let right_salt = random_salt();
        let wrong_salt = random_salt();
        let nonce = random_nonce();
        let plaintext = b"authentic-frame";
        let chunk = encrypt_chunk("same-key", &right_salt, nonce, plaintext);
        let dec = ChunkDecryptor::new("same-key", &wrong_salt);
        assert!(dec.decrypt(&chunk).is_err());
    }

    #[test]
    fn empty_psk_does_not_share_key_with_nonempty_psk() {
        let salt = random_salt();
        let empty_key = derive_encryption_key(b"", &salt);
        let nonempty_key = derive_encryption_key(b"key", &salt);
        assert_ne!(empty_key, nonempty_key);

        let nonce = random_nonce();
        let plaintext = b"empty-key-check";
        let chunk = encrypt_chunk("", &salt, nonce, plaintext);
        let empty_dec = ChunkDecryptor::new("", &salt);
        assert_eq!(empty_dec.decrypt(&chunk).unwrap(), plaintext);

        let wrong_dec = ChunkDecryptor::new("key", &salt);
        assert!(wrong_dec.decrypt(&chunk).is_err());
    }
}
