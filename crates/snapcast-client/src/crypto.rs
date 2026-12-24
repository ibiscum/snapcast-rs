//! ChaCha20-Poly1305 decryption for audio chunks.

#[cfg(test)]
use chacha20poly1305::aead::Aead;
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};
#[cfg(test)]
use snapcast_proto::f32lz4::CRYPTO_KEY_LEN;
use snapcast_proto::f32lz4::{
    CRYPTO_NONCE_LEN, CRYPTO_TAG_LEN, derive_encryption_key, split_encrypted_chunk,
};

const MIN_ENCRYPTED_CHUNK_LEN: usize = CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN;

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
    #[cfg(test)]
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>, chacha20poly1305::Error> {
        let mut out = Vec::with_capacity(data.len().saturating_sub(MIN_ENCRYPTED_CHUNK_LEN));
        self.decrypt_into(data, &mut out)?;
        Ok(out)
    }

    /// Decrypt a chunk into a caller-provided output buffer.
    ///
    /// Input layout: `[nonce][ciphertext + tag]`.
    pub fn decrypt_into(
        &self,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), chacha20poly1305::Error> {
        if data.len() < MIN_ENCRYPTED_CHUNK_LEN {
            return Err(chacha20poly1305::Error);
        }
        let (nonce_bytes, ciphertext_and_tag) =
            split_encrypted_chunk(data).ok_or(chacha20poly1305::Error)?;
        let ciphertext_len = ciphertext_and_tag.len() - CRYPTO_TAG_LEN;
        let (ciphertext, tag_bytes) = ciphertext_and_tag.split_at(ciphertext_len);
        let tag: Tag = tag_bytes.try_into().map_err(|_| chacha20poly1305::Error)?;
        let nonce = Nonce::from(nonce_bytes);
        out.clear();
        out.reserve(ciphertext.len());
        out.extend_from_slice(ciphertext);
        self.cipher
            .decrypt_inout_detached(&nonce, b"", out.as_mut_slice().into(), &tag)?;
        Ok(())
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

    fn random_nonce() -> [u8; CRYPTO_NONCE_LEN] {
        let mut nonce = [0u8; CRYPTO_NONCE_LEN];
        getrandom::fill(&mut nonce).expect("OS RNG unavailable");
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
        let nonce = random_nonce();
        let chunk = encrypt_chunk(psk, &salt, nonce, b"");
        assert_eq!(chunk.len(), CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN);

        let dec = ChunkDecryptor::new(psk, &salt);
        let out = dec.decrypt(&chunk).unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn decrypt_short_input_fails() {
        let salt = random_salt();
        let dec = ChunkDecryptor::new("key", &salt);
        let input = [0u8; MIN_ENCRYPTED_CHUNK_LEN];
        for len in [
            0,
            CRYPTO_NONCE_LEN - 1,
            CRYPTO_NONCE_LEN,
            CRYPTO_NONCE_LEN + CRYPTO_TAG_LEN - 1,
        ] {
            assert!(
                dec.decrypt(&input[..len]).is_err(),
                "length {len} should be rejected"
            );
        }
    }

    #[test]
    fn decrypt_exact_minimum_length_invalid_frame_is_rejected() {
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
        let nonce = random_nonce();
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
        let nonce = random_nonce();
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

    #[test]
    fn decrypt_into_reuses_output_buffer_and_matches_decrypt() {
        let psk = "key";
        let salt = random_salt();
        let nonce = random_nonce();
        let plaintext = b"decrypt-into-reuse";
        let chunk = encrypt_chunk(psk, &salt, nonce, plaintext);
        let dec = ChunkDecryptor::new(psk, &salt);

        let mut out = vec![0xAA; 64];
        dec.decrypt_into(&chunk, &mut out).unwrap();
        let cap_after_first = out.capacity();
        assert_eq!(out, plaintext);
        assert_eq!(dec.decrypt(&chunk).unwrap(), out);

        let nonce_2 = random_nonce();
        let chunk_2 = encrypt_chunk(psk, &salt, nonce_2, b"tiny");
        dec.decrypt_into(&chunk_2, &mut out).unwrap();
        assert_eq!(out, b"tiny");
        assert!(out.capacity() >= cap_after_first);
    }
}
