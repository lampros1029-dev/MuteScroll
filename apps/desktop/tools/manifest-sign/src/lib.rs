//! Signing for MuteScroll Desktop's components and flags manifest (`components.json`, plan 7.5).
//!
//! The signature is a standard minisign file (pre-hashed Ed25519, `ED`): the app verifies it
//! with `minisign-verify` against the public key compiled into it, and `minisign -Vm` verifies
//! it too. The secret key file is minisign's own format without a password (`kdf` none), so a
//! key made with `minisign -G -W` works here as well.
//!
//! Key generation exists only as the explicit `keygen` subcommand (operator gate D16). Tests make
//! throw-away keys in memory with [`KeyPair::generate`]; nothing here writes a key by itself.

mod blake2b;
pub mod private_file;

pub use blake2b::blake2b;

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::Value;

const SIGALG_PREHASHED: &[u8; 2] = b"ED";
const SIGALG: &[u8; 2] = b"Ed";
const KDF_NONE: [u8; 2] = [0, 0];
const CHKALG: &[u8; 2] = b"B2";
/// Untrusted-comment prefix of every minisign line pair.
const UNTRUSTED: &str = "untrusted comment: ";
const TRUSTED: &str = "trusted comment: ";

/// An Ed25519 key with its minisign key id.
#[derive(Clone)]
pub struct KeyPair {
    pub key_id: [u8; 8],
    seed: [u8; 32],
    pub public: [u8; 32],
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the seed.
        f.debug_struct("KeyPair")
            .field("key_id", &key_id_hex(&self.key_id))
            .finish_non_exhaustive()
    }
}

fn key_id_hex(id: &[u8; 8]) -> String {
    // Minisign shows the id as a little-endian number in upper-case hex.
    id.iter().rev().map(|b| format!("{b:02X}")).collect()
}

impl KeyPair {
    /// A new random key (keygen, and throw-away keys in tests).
    pub fn generate() -> Result<Self, String> {
        let rng = SystemRandom::new();
        let mut seed = [0u8; 32];
        let mut key_id = [0u8; 8];
        rng.fill(&mut seed)
            .map_err(|_| "no random numbers".to_string())?;
        rng.fill(&mut key_id)
            .map_err(|_| "no random numbers".to_string())?;
        Self::from_seed(key_id, seed)
    }

    fn from_seed(key_id: [u8; 8], seed: [u8; 32]) -> Result<Self, String> {
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| "the secret key is not a valid Ed25519 key".to_string())?;
        let mut public = [0u8; 32];
        public.copy_from_slice(pair.public_key().as_ref());
        Ok(Self {
            key_id,
            seed,
            public,
        })
    }

    /// The minisign public key line (`RWS…`), for the app's compiled-in key slot.
    pub fn public_key_base64(&self) -> String {
        let mut bin = Vec::with_capacity(42);
        bin.extend_from_slice(SIGALG);
        bin.extend_from_slice(&self.key_id);
        bin.extend_from_slice(&self.public);
        base64_encode(&bin)
    }

    /// `minisign.pub` text.
    pub fn public_key_file(&self) -> String {
        format!(
            "{UNTRUSTED}minisign public key {}\n{}\n",
            key_id_hex(&self.key_id),
            self.public_key_base64()
        )
    }

    /// The secret key in minisign's format, without a password. Keep it offline.
    pub fn secret_key_file(&self) -> String {
        let mut sk = [0u8; 64];
        sk[..32].copy_from_slice(&self.seed);
        sk[32..].copy_from_slice(&self.public);
        let chk = checksum(&self.key_id, &sk);
        let mut bin = Vec::with_capacity(158);
        bin.extend_from_slice(SIGALG);
        bin.extend_from_slice(&KDF_NONE);
        bin.extend_from_slice(CHKALG);
        bin.extend_from_slice(&[0u8; 32]); // kdf salt (unused without a password)
        bin.extend_from_slice(&[0u8; 8]); // kdf opslimit
        bin.extend_from_slice(&[0u8; 8]); // kdf memlimit
        bin.extend_from_slice(&self.key_id);
        bin.extend_from_slice(&sk);
        bin.extend_from_slice(&chk);
        format!(
            "{UNTRUSTED}MuteScroll Desktop manifest secret key (no password, keep it offline)\n{}\n",
            base64_encode(&bin)
        )
    }

    /// Read a secret key file (minisign format, no password).
    pub fn from_secret_key_file(text: &str) -> Result<Self, String> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with(UNTRUSTED))
            .ok_or("the key file has no key line")?;
        let bin = base64_decode(line).ok_or("the key line is not base64")?;
        if bin.len() != 158 {
            return Err("this is not a minisign secret key".to_string());
        }
        if &bin[0..2] != SIGALG || &bin[4..6] != CHKALG {
            return Err("this is not an Ed25519 minisign secret key".to_string());
        }
        if bin[2..4] != KDF_NONE {
            return Err("the key has a password; decrypt it first (minisign -G -W makes one without a password)".to_string());
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&bin[54..62]);
        let mut sk = [0u8; 64];
        sk.copy_from_slice(&bin[62..126]);
        if checksum(&key_id, &sk)[..] != bin[126..158] {
            return Err("the key file is damaged (checksum)".to_string());
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&sk[..32]);
        let pair = Self::from_seed(key_id, seed)?;
        if pair.public[..] != sk[32..] {
            return Err("the key file is damaged (public half)".to_string());
        }
        Ok(pair)
    }

    fn sign_raw(&self, message: &[u8]) -> [u8; 64] {
        let pair = Ed25519KeyPair::from_seed_unchecked(&self.seed).expect("seed checked at load");
        let mut out = [0u8; 64];
        out.copy_from_slice(pair.sign(message).as_ref());
        out
    }

    /// A pre-hashed minisign signature (`.minisig` text) of `data`.
    pub fn sign(&self, data: &[u8], trusted_comment: &str) -> Result<String, String> {
        if trusted_comment.contains('\n') || trusted_comment.contains('\r') {
            return Err("the trusted comment must be one line".to_string());
        }
        let digest = blake2b(data, 64);
        let signature = self.sign_raw(&digest);
        let mut global = signature.to_vec();
        global.extend_from_slice(trusted_comment.as_bytes());
        let global_signature = self.sign_raw(&global);
        let mut line = Vec::with_capacity(74);
        line.extend_from_slice(SIGALG_PREHASHED);
        line.extend_from_slice(&self.key_id);
        line.extend_from_slice(&signature);
        Ok(format!(
            "{UNTRUSTED}signature from MuteScroll Desktop manifest key {}\n{}\n{TRUSTED}{trusted_comment}\n{}\n",
            key_id_hex(&self.key_id),
            base64_encode(&line),
            base64_encode(&global_signature)
        ))
    }
}

fn checksum(key_id: &[u8; 8], sk: &[u8; 64]) -> Vec<u8> {
    let mut input = Vec::with_capacity(74);
    input.extend_from_slice(SIGALG);
    input.extend_from_slice(key_id);
    input.extend_from_slice(sk);
    blake2b(&input, 32)
}

/// The trusted comment the CLI writes: when, which file, pre-hashed.
pub fn trusted_comment(unix_secs: u64, file_name: &str) -> String {
    let name: String = file_name
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    format!("timestamp:{unix_secs}\tfile:{name}\tprehashed")
}

/// `YYYY-MM-DDTHH:MM:SSZ`.
pub fn is_utc_timestamp(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

/// Checks the manifest before it is signed (plan 7.5 fields). The app applies the rules; this
/// only refuses a file the app would ignore.
pub fn validate_manifest(bytes: &[u8]) -> Result<(), String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("components.json is not JSON: {e}"))?;
    let obj = value
        .as_object()
        .ok_or("components.json must be an object")?;
    if obj.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err("\"schema\" must be 1".to_string());
    }
    let issued = obj
        .get("issued_at")
        .and_then(Value::as_str)
        .filter(|s| is_utc_timestamp(s))
        .ok_or("\"issued_at\" must be a UTC time like 2026-12-24T09:00:00Z")?;
    let expires = obj
        .get("expires")
        .and_then(Value::as_str)
        .filter(|s| is_utc_timestamp(s))
        .ok_or("\"expires\" must be a UTC time like 2027-03-24T09:00:00Z")?;
    if expires <= issued {
        return Err("\"expires\" must be after \"issued_at\"".to_string());
    }
    for list in [
        "blocked_versions",
        "components",
        "blocked_components",
        "gpu_denylist",
    ] {
        if let Some(v) = obj.get(list) {
            if !v.is_array() {
                return Err(format!("\"{list}\" must be a list"));
            }
        }
    }
    if let Some(versions) = obj.get("blocked_versions").and_then(Value::as_array) {
        if versions.iter().any(|v| !v.is_string()) {
            return Err("\"blocked_versions\" holds version strings".to_string());
        }
    }
    if let Some(v) = obj.get("min_supported") {
        if !v.is_string() {
            return Err("\"min_supported\" must be a version string".to_string());
        }
    }
    if let Some(flags) = obj.get("flags") {
        let flags = flags.as_object().ok_or("\"flags\" must be an object")?;
        for (name, value) in flags {
            if name == "gpu_backend" {
                if !value.is_string() && !value.is_boolean() {
                    return Err("\"flags.gpu_backend\" must be a string or true/false".to_string());
                }
            } else if !value.is_boolean() {
                return Err(format!("\"flags.{name}\" must be true or false"));
            }
        }
    }
    Ok(())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Standard base64 with padding; `None` on anything else.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim().as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| B64.iter().position(|b| *b == c).map(|p| p as u32);
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    for (i, chunk) in text.chunks(4).enumerate() {
        let last = i == text.len() / 4 - 1;
        let pad = chunk.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (j, c) in chunk.iter().enumerate() {
            let v = if j >= 4 - pad { 0 } else { value(*c)? };
            n = (n << 6) | v;
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z","blocked_versions":["0.1.0"],"flags":{"reranker":false}}"#;

    #[test]
    fn base64_round_trips() {
        for len in 0..40 {
            let bytes: Vec<u8> = (0..len as u8).map(|b| b.wrapping_mul(37)).collect();
            let text = base64_encode(&bytes);
            assert_eq!(base64_decode(&text).unwrap(), bytes, "{len}");
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert!(base64_decode("Zm8").is_none());
        assert!(base64_decode("Zm==Zm9v").is_none());
    }

    #[test]
    fn signatures_verify_with_minisign_verify() {
        let key = KeyPair::generate().unwrap();
        let sig = key
            .sign(
                MANIFEST.as_bytes(),
                &trusted_comment(1_766_566_800, "components.json"),
            )
            .unwrap();
        let public = minisign_verify::PublicKey::from_base64(&key.public_key_base64()).unwrap();
        let parsed = minisign_verify::Signature::decode(&sig).unwrap();
        // Pre-hashed: verifies without allowing legacy signatures.
        public.verify(MANIFEST.as_bytes(), &parsed, false).unwrap();
        assert!(parsed.trusted_comment().contains("file:components.json"));
        // A changed byte fails.
        let changed = MANIFEST.replace("0.1.0", "0.1.1");
        assert!(public.verify(changed.as_bytes(), &parsed, false).is_err());
        // Another key fails.
        let other = KeyPair::generate().unwrap();
        let other_public =
            minisign_verify::PublicKey::from_base64(&other.public_key_base64()).unwrap();
        assert!(other_public
            .verify(MANIFEST.as_bytes(), &parsed, false)
            .is_err());
        // The public key file parses too.
        minisign_verify::PublicKey::decode(&key.public_key_file()).unwrap();
        assert!(!format!("{key:?}").contains(&base64_encode(&key.seed)));
    }

    #[test]
    fn secret_key_files_round_trip_and_refuse_damage() {
        let key = KeyPair::generate().unwrap();
        let file = key.secret_key_file();
        let back = KeyPair::from_secret_key_file(&file).unwrap();
        assert_eq!(back.public, key.public);
        assert_eq!(back.key_id, key.key_id);
        let line = file.lines().nth(1).unwrap();
        let mut bin = base64_decode(line).unwrap();
        bin[100] ^= 1;
        let damaged = format!("{UNTRUSTED}x\n{}\n", base64_encode(&bin));
        assert!(KeyPair::from_secret_key_file(&damaged)
            .unwrap_err()
            .contains("damaged"));
        let mut locked = base64_decode(line).unwrap();
        locked[2..4].copy_from_slice(b"Sc");
        let locked = format!("{UNTRUSTED}x\n{}\n", base64_encode(&locked));
        assert!(KeyPair::from_secret_key_file(&locked)
            .unwrap_err()
            .contains("password"));
        assert!(KeyPair::from_secret_key_file("nothing").is_err());
    }

    #[test]
    fn manifests_are_checked_before_signing() {
        validate_manifest(MANIFEST.as_bytes()).unwrap();
        assert!(validate_manifest(b"[]").is_err());
        assert!(validate_manifest(br#"{"schema":2}"#).is_err());
        let bad_time = MANIFEST.replace("2026-12-24T09:00:00Z", "yesterday");
        assert!(validate_manifest(bad_time.as_bytes())
            .unwrap_err()
            .contains("issued_at"));
        let backwards = MANIFEST.replace("2027-03-24", "2026-01-01");
        assert!(validate_manifest(backwards.as_bytes())
            .unwrap_err()
            .contains("after"));
        let bad_flag = MANIFEST.replace(r#""reranker":false"#, r#""reranker":"yes""#);
        assert!(validate_manifest(bad_flag.as_bytes()).is_err());
        assert!(is_utc_timestamp("2026-12-24T09:00:00Z"));
        assert!(!is_utc_timestamp("2026-12-24 09:00:00Z"));
        assert!(key_id_hex(&[1, 0, 0, 0, 0, 0, 0, 0x0a]).starts_with("0A"));
    }
}
