//! Authenticated encryption for stateless LSTM/EntityAttention hidden-state tokens.
//!
//! Instead of keeping per-game recurrent `(h, c)` tensors in server RAM (which
//! breaks scale-to-zero and multi-replica load balancing), the inference server
//! seals `(model_id, num_layers, hidden_size, h, c)` into an opaque base64url
//! token returned to the browser. On the next AI decision the browser echoes
//! the token back; the server verifies the HMAC-SHA256 tag before decrypting
//! and refuses tampered or cross-model tokens.
//!
//! Construction: Encrypt-then-MAC using SHA-256 CTR keystream + RFC 2104
//! HMAC-SHA256 with domain-separated subkeys (`enc_key`, `mac_key`) and a
//! fresh 16-byte CSPRNG nonce per token. Zero external crypto dependencies
//! beyond `sha2`, `rand`, and `base64`.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};

const TOKEN_VERSION: u8 = 1;
const NONCE_LEN: usize = 16;
const TAG_LEN: usize = 32;

#[derive(Clone)]
pub struct StateSeal {
    enc_key: [u8; 32],
    mac_key: [u8; 32],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SealedHiddenState {
    pub num_layers: usize,
    pub hidden_size: usize,
    pub h: Vec<f32>,
    pub c: Vec<f32>,
}

impl StateSeal {
    pub fn from_secret(secret: &[u8]) -> Self {
        let mut enc_hasher = Sha256::new();
        enc_hasher.update(b"digimon-infer-state-enc-v1:");
        enc_hasher.update(secret);
        let enc_key: [u8; 32] = enc_hasher.finalize().into();

        let mut mac_hasher = Sha256::new();
        mac_hasher.update(b"digimon-infer-state-mac-v1:");
        mac_hasher.update(secret);
        let mac_key: [u8; 32] = mac_hasher.finalize().into();

        Self { enc_key, mac_key }
    }

    pub fn random() -> Self {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        Self::from_secret(&bytes)
    }

    pub fn seal(
        &self,
        model_id: &str,
        num_layers: usize,
        hidden_size: usize,
        h: &[f32],
        c: &[f32],
    ) -> Result<String, String> {
        let expected_elems = num_layers
            .checked_mul(hidden_size)
            .ok_or_else(|| "hidden state size overflow".to_string())?;
        if h.len() != expected_elems || c.len() != expected_elems {
            return Err(format!(
                "hidden state length mismatch: expected {expected_elems}, got h={} c={}",
                h.len(),
                c.len()
            ));
        }

        let id_bytes = model_id.as_bytes();
        let id_len = u16::try_from(id_bytes.len())
            .map_err(|_| "model_id too long for state token".to_string())?;

        let mut plaintext = Vec::with_capacity(2 + id_bytes.len() + 8 + expected_elems * 8);
        plaintext.extend_from_slice(&id_len.to_le_bytes());
        plaintext.extend_from_slice(id_bytes);
        plaintext.extend_from_slice(&(num_layers as u32).to_le_bytes());
        plaintext.extend_from_slice(&(hidden_size as u32).to_le_bytes());
        for &v in h {
            plaintext.extend_from_slice(&v.to_le_bytes());
        }
        for &v in c {
            plaintext.extend_from_slice(&v.to_le_bytes());
        }

        let mut nonce = [0u8; NONCE_LEN];
        rand::thread_rng().fill_bytes(&mut nonce);

        let mut ciphertext = plaintext;
        xor_keystream(&self.enc_key, &nonce, &mut ciphertext);

        let tag = compute_tag(&self.mac_key, TOKEN_VERSION, &nonce, &ciphertext);

        let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len() + TAG_LEN);
        out.push(TOKEN_VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        out.extend_from_slice(&tag);
        Ok(URL_SAFE_NO_PAD.encode(out))
    }

    pub fn open(
        &self,
        token: &str,
        expected_model_id: &str,
        expected_layers: usize,
        expected_hidden: usize,
    ) -> Result<SealedHiddenState, String> {
        let raw = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| "malformed hidden_state_token encoding".to_string())?;
        let min_len = 1 + NONCE_LEN + TAG_LEN + 10;
        if raw.len() < min_len {
            return Err("hidden_state_token truncated".to_string());
        }
        let version = raw[0];
        if version != TOKEN_VERSION {
            return Err(format!("unsupported hidden_state_token version {version}"));
        }
        let nonce = &raw[1..1 + NONCE_LEN];
        let tag_start = raw.len() - TAG_LEN;
        let ciphertext = &raw[1 + NONCE_LEN..tag_start];
        let tag = &raw[tag_start..];

        let expected_tag = compute_tag(&self.mac_key, version, nonce, ciphertext);
        if !ct_eq(tag, &expected_tag) {
            return Err("invalid hidden_state_token signature".to_string());
        }

        let mut plaintext = ciphertext.to_vec();
        xor_keystream(&self.enc_key, nonce, &mut plaintext);

        if plaintext.len() < 2 {
            return Err("corrupted hidden_state_token header".to_string());
        }
        let id_len = u16::from_le_bytes([plaintext[0], plaintext[1]]) as usize;
        let header_end = 2 + id_len + 8;
        if plaintext.len() < header_end {
            return Err("corrupted hidden_state_token body".to_string());
        }
        let model_id = std::str::from_utf8(&plaintext[2..2 + id_len])
            .map_err(|_| "non-UTF8 model_id in hidden_state_token".to_string())?;
        if model_id != expected_model_id {
            return Err("hidden_state_token belongs to a different model".to_string());
        }

        let layers_off = 2 + id_len;
        let num_layers = u32::from_le_bytes(
            plaintext[layers_off..layers_off + 4]
                .try_into()
                .map_err(|_| "invalid layers field")?,
        ) as usize;
        let hidden_size = u32::from_le_bytes(
            plaintext[layers_off + 4..layers_off + 8]
                .try_into()
                .map_err(|_| "invalid hidden_size field")?,
        ) as usize;
        if num_layers != expected_layers || hidden_size != expected_hidden {
            return Err("hidden_state_token shape mismatch".to_string());
        }

        let elems = num_layers
            .checked_mul(hidden_size)
            .ok_or_else(|| "hidden_state_token size overflow".to_string())?;
        let float_bytes = &plaintext[header_end..];
        if float_bytes.len() != elems * 8 {
            return Err("hidden_state_token payload length mismatch".to_string());
        }

        let mut h = Vec::with_capacity(elems);
        let mut c = Vec::with_capacity(elems);
        for chunk in float_bytes[..elems * 4].chunks_exact(4) {
            h.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        for chunk in float_bytes[elems * 4..].chunks_exact(4) {
            c.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }

        Ok(SealedHiddenState {
            num_layers,
            hidden_size,
            h,
            c,
        })
    }
}

fn xor_keystream(enc_key: &[u8; 32], nonce: &[u8], buf: &mut [u8]) {
    for (block_idx, chunk) in buf.chunks_mut(32).enumerate() {
        let mut hasher = Sha256::new();
        hasher.update(enc_key);
        hasher.update(nonce);
        hasher.update((block_idx as u32).to_le_bytes());
        let mask = hasher.finalize();
        for (b, m) in chunk.iter_mut().zip(mask.iter()) {
            *b ^= *m;
        }
    }
}

fn compute_tag(mac_key: &[u8; 32], version: u8, nonce: &[u8], ciphertext: &[u8]) -> [u8; 32] {
    // Standard RFC 2104 HMAC-SHA256 with 64-byte block size.
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= mac_key[i];
        opad[i] ^= mac_key[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update([version]);
    inner.update(nonce);
    inner.update(ciphertext);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper_checks() {
        let seal = StateSeal::from_secret(b"test-secret-key");
        let h = vec![0.25_f32, -1.5, 3.0, 0.0];
        let c = vec![1.0_f32, 0.5, -0.25, 2.0];
        let token = seal.seal("model-a", 1, 4, &h, &c).expect("seal");

        let opened = seal.open(&token, "model-a", 1, 4).expect("open");
        assert_eq!(opened.h, h);
        assert_eq!(opened.c, c);

        // Wrong model ID rejected
        assert!(seal.open(&token, "model-b", 1, 4).is_err());

        // Wrong key rejected
        let other = StateSeal::from_secret(b"different-secret");
        assert!(other.open(&token, "model-a", 1, 4).is_err());

        // Tampered byte rejected
        let mut raw = URL_SAFE_NO_PAD.decode(&token).unwrap();
        raw[20] ^= 0x01;
        let bad = URL_SAFE_NO_PAD.encode(&raw);
        assert!(seal.open(&bad, "model-a", 1, 4).is_err());
    }
}
