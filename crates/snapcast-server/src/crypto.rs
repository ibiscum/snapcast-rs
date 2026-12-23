//! ChaCha20-Poly1305 encryption for audio chunks.
//!
//! Derives a 256-bit key from a pre-shared key via HKDF-SHA256.
//! Each chunk is encrypted with a nonce derived from an internal counter.
//!
//! Nonce layout (12 bytes): `[counter_le_u64][0u8; 4]`.
//! This guarantees uniqueness per encryptor instance until the `u64` counter
//! wraps; callers should rotate session keys long before that bound.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use snapcast_proto::f32lz4::{CRYPTO_NONCE_LEN, derive_encryption_key, make_counter_nonce};
// CRYPTO_TAG_LEN is only referenced from the roundtrip tests (the server path
// encrypts and never inspects the tag length).
#[cfg(test)]
use snapcast_proto::f32lz4::{CRYPTO_TAG_LEN, split_encrypted_chunk};

/// Audio chunk encryptor.
pub struct ChunkEncryptor {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl ChunkEncryptor {
    /// Create from PSK and session salt.
    pub fn new(psk: &str, salt: &[u8]) -> Self {
        let key = derive_encryption_key(psk.as_bytes(), salt);
        Self {
            cipher: ChaCha20Poly1305::new(&key.into()),
            counter: 0,
        }
    }

    /// Encrypt a chunk. Returns `[nonce][ciphertext + tag]`.
    ///
    /// Nonce format: first 8 bytes are a little-endian counter, remaining
    /// bytes are zero.
    pub fn encrypt(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, chacha20poly1305::Error> {
        let nonce_bytes = make_counter_nonce(self.counter);
        self.counter = self.counter.wrapping_add(1);

        let nonce = Nonce::from(nonce_bytes);
        let ciphertext = self.cipher.encrypt(&nonce, plaintext)?;

        let mut out = Vec::with_capacity(CRYPTO_NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }
}

/// Audio chunk decryptor — see `snapcast-client` crate for the client-side implementation.
/// Kept here only for roundtrip tests.
#[cfg(test)]
pub struct ChunkDecryptor {
    cipher: ChaCha20Poly1305,
}

#[cfg(test)]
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
        let (nonce_bytes, ciphertext) =
            split_encrypted_chunk(data).ok_or(chacha20poly1305::Error)?;
        let nonce = Nonce::from(nonce_bytes);
        self.cipher.decrypt(&nonce, ciphertext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_salt() -> [u8; 16] {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).expect("OS RNG unavailable");
        salt
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("my-secret", &salt);
        let dec = ChunkDecryptor::new("my-secret", &salt);

        let plaintext = b"hello audio data";
        let encrypted = enc.encrypt(plaintext).unwrap();

        // nonce + plaintext + tag
        assert_eq!(
            encrypted.len(),
            CRYPTO_NONCE_LEN + plaintext.len() + CRYPTO_TAG_LEN
        );

        let decrypted = dec.decrypt(&encrypted).unwrap();
        assert_eq!(decrypted, plaintext);
    }

    #[test]
    fn wrong_key_fails() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("correct-key", &salt);
        let dec = ChunkDecryptor::new("wrong-key", &salt);

        let encrypted = enc.encrypt(b"secret audio").unwrap();
        assert!(dec.decrypt(&encrypted).is_err());
    }

    #[test]
    fn nonce_increments() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("key", &salt);

        let a = enc.encrypt(b"chunk1").unwrap();
        let b = enc.encrypt(b"chunk2").unwrap();

        // Nonces should differ (first CRYPTO_NONCE_LEN bytes)
        assert_ne!(&a[..CRYPTO_NONCE_LEN], &b[..CRYPTO_NONCE_LEN]);
    }

    #[test]
    fn short_ciphertext_is_rejected() {
        let salt = random_salt();
        let dec = ChunkDecryptor::new("key", &salt);
        let short = vec![0u8; CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN - 1];
        assert!(dec.decrypt(&short).is_err());
    }

    #[test]
    fn tampered_ciphertext_fails_authentication() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("key", &salt);
        let dec = ChunkDecryptor::new("key", &salt);
        let mut encrypted = enc.encrypt(b"audio-frame").unwrap();
        // Flip one ciphertext byte (after nonce).
        encrypted[CRYPTO_NONCE_LEN] ^= 0x01;
        assert!(dec.decrypt(&encrypted).is_err());
    }

    #[test]
    fn nonce_layout_uses_le_counter_and_zero_suffix() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("key", &salt);
        let first = enc.encrypt(b"a").unwrap();
        let second = enc.encrypt(b"b").unwrap();

        let n0 = &first[..CRYPTO_NONCE_LEN];
        let n1 = &second[..CRYPTO_NONCE_LEN];

        assert_eq!(&n0[8..], &[0, 0, 0, 0]);
        assert_eq!(&n1[8..], &[0, 0, 0, 0]);

        let c0 = u64::from_le_bytes(n0[..8].try_into().unwrap());
        let c1 = u64::from_le_bytes(n1[..8].try_into().unwrap());
        assert_eq!(c0, 0);
        assert_eq!(c1, 1);
    }

    #[test]
    fn empty_plaintext_roundtrip() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("key", &salt);
        let dec = ChunkDecryptor::new("key", &salt);

        let encrypted = enc.encrypt(&[]).unwrap();
        assert_eq!(encrypted.len(), CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN);
        let decrypted = dec.decrypt(&encrypted).unwrap();
        assert!(decrypted.is_empty());
    }

    #[test]
    fn counter_wraps_without_panicking_and_restarts_nonce_sequence() {
        let salt = random_salt();
        let mut enc = ChunkEncryptor::new("key", &salt);
        enc.counter = u64::MAX;

        let last = enc.encrypt(b"last-before-wrap").unwrap();
        let wrapped = enc.encrypt(b"first-after-wrap").unwrap();

        let last_counter = u64::from_le_bytes(last[..8].try_into().unwrap());
        let wrapped_counter = u64::from_le_bytes(wrapped[..8].try_into().unwrap());

        assert_eq!(last_counter, u64::MAX);
        assert_eq!(wrapped_counter, 0);
    }
}
