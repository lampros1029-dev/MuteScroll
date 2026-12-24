//! `manifest-sign`: sign MuteScroll Desktop's `components.json` (plan 7.5).
//!
//! ```text
//! manifest-sign sign   --key <secret key file> <components.json>   writes <components.json>.minisig
//! manifest-sign verify --pubkey <minisign.pub or RWS… line> <components.json>
//! manifest-sign keygen --out <folder>    writes manifest.key and manifest.pub (never overwrites)
//! ```
//!
//! `keygen` is the operator's step (D16). Nothing else here creates a key.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use manifest_sign::{trusted_comment, validate_manifest, KeyPair};

const USAGE: &str = "usage:\n  manifest-sign sign --key <secret key file> <components.json>\n  manifest-sign verify --pubkey <minisign.pub | public key line> <components.json>\n  manifest-sign keygen --out <folder>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("manifest-sign: {message}");
            ExitCode::FAILURE
        }
    }
}

/// `--name value` pairs plus one plain argument.
fn parse<'a>(args: &'a [String], flag: &str) -> Result<(&'a str, Option<&'a str>), String> {
    let mut value = None;
    let mut plain = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            value = Some(args.get(i + 1).ok_or(USAGE)?.as_str());
            i += 2;
        } else if args[i].starts_with("--") {
            return Err(format!("unknown option {}\n{USAGE}", args[i]));
        } else if plain.replace(args[i].as_str()).is_some() {
            return Err(USAGE.to_string());
        } else {
            i += 1;
            continue;
        }
    }
    Ok((value.ok_or(USAGE)?, plain))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn signature_path(manifest: &Path) -> PathBuf {
    let mut name = manifest.as_os_str().to_os_string();
    name.push(".minisig");
    PathBuf::from(name)
}

pub fn run(args: &[String]) -> Result<String, String> {
    let (command, rest) = args.split_first().ok_or(USAGE)?;
    match command.as_str() {
        "sign" => {
            let (key, manifest) = parse(rest, "--key")?;
            let manifest = Path::new(manifest.ok_or(USAGE)?);
            let key_text = std::fs::read_to_string(key)
                .map_err(|e| format!("cannot read the key file: {e}"))?;
            let pair = KeyPair::from_secret_key_file(&key_text)?;
            let bytes =
                std::fs::read(manifest).map_err(|e| format!("cannot read the manifest: {e}"))?;
            validate_manifest(&bytes)?;
            let name = manifest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let signature = pair.sign(&bytes, &trusted_comment(now_secs(), &name))?;
            let out = signature_path(manifest);
            std::fs::write(&out, signature).map_err(|e| format!("cannot write: {e}"))?;
            Ok(format!("signed: {}", out.display()))
        }
        "verify" => {
            let (pubkey, manifest) = parse(rest, "--pubkey")?;
            let manifest = Path::new(manifest.ok_or(USAGE)?);
            let key_text = if Path::new(pubkey).is_file() {
                std::fs::read_to_string(pubkey).map_err(|e| e.to_string())?
            } else {
                format!("untrusted comment: key\n{pubkey}\n")
            };
            let public = minisign_verify_key(&key_text)?;
            let bytes = std::fs::read(manifest).map_err(|e| e.to_string())?;
            let sig_text =
                std::fs::read_to_string(signature_path(manifest)).map_err(|e| e.to_string())?;
            public(&bytes, &sig_text)?;
            validate_manifest(&bytes)?;
            Ok("signature ok".to_string())
        }
        "keygen" => {
            let (out, extra) = parse(rest, "--out")?;
            if extra.is_some() {
                return Err(USAGE.to_string());
            }
            let dir = Path::new(out);
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let secret = dir.join("manifest.key");
            let public = dir.join("manifest.pub");
            if secret.exists() || public.exists() {
                return Err("manifest.key or manifest.pub exists already; nothing written".into());
            }
            let pair = KeyPair::generate()?;
            // Never over a file that appeared after the check; the secret key readable by its
            // owner only, whatever the folder passes on (R1-W3-09).
            manifest_sign::private_file::write_new(
                &secret,
                pair.secret_key_file().as_bytes(),
                true,
            )
            .map_err(|e| format!("{}: {e}", secret.display()))?;
            manifest_sign::private_file::write_new(
                &public,
                pair.public_key_file().as_bytes(),
                false,
            )
            .map_err(|e| format!("{}: {e}", public.display()))?;
            Ok(format!(
                "wrote {} (keep it offline) and {}\npublic key for the app: {}",
                secret.display(),
                public.display(),
                pair.public_key_base64()
            ))
        }
        _ => Err(USAGE.to_string()),
    }
}

/// The tool's own check of a pre-hashed minisign signature, with ring (the app uses
/// `minisign-verify`; the tests check that both accept the same files).
fn minisign_verify_key(
    key_text: &str,
) -> Result<impl Fn(&[u8], &str) -> Result<(), String>, String> {
    let line = key_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .ok_or("no public key line")?;
    let bin = manifest_sign::base64_decode(line).ok_or("the public key is not base64")?;
    if bin.len() != 42 || &bin[..2] != b"Ed" {
        return Err("this is not a minisign Ed25519 public key".to_string());
    }
    let key_id = bin[2..10].to_vec();
    let public = bin[10..42].to_vec();
    Ok(move |data: &[u8], sig_text: &str| {
        let mut lines = sig_text.lines();
        let _untrusted = lines.next().ok_or("empty signature file")?;
        let sig = manifest_sign::base64_decode(lines.next().ok_or("no signature line")?)
            .ok_or("signature is not base64")?;
        let trusted = lines
            .next()
            .and_then(|l| l.strip_prefix("trusted comment: "))
            .ok_or("no trusted comment")?;
        let global = manifest_sign::base64_decode(lines.next().ok_or("no global signature")?)
            .ok_or("global signature is not base64")?;
        if sig.len() != 74 || &sig[..2] != b"ED" || sig[2..10] != key_id[..] {
            return Err("the signature was made with another key or is not pre-hashed".into());
        }
        let verifier = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &public);
        verifier
            .verify(&manifest_sign::blake2b(data, 64), &sig[10..])
            .map_err(|_| "signature does not match the file".to_string())?;
        let mut message = sig[10..].to_vec();
        message.extend_from_slice(trusted.as_bytes());
        verifier
            .verify(&message, &global)
            .map_err(|_| "trusted comment signature does not match".to_string())?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("MSD_TEST_SCRATCH")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(format!(
            "manifest-sign-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn sign_then_verify_through_the_cli() {
        let dir = scratch("cli");
        std::fs::create_dir_all(&dir).unwrap();
        // A throw-away key for this test only (never the product key, D16).
        let pair = KeyPair::generate().unwrap();
        let key = dir.join("test.key");
        std::fs::write(&key, pair.secret_key_file()).unwrap();
        let manifest = dir.join("components.json");
        std::fs::write(
            &manifest,
            r#"{"schema":1,"issued_at":"2026-12-24T09:00:00Z","expires":"2027-03-24T09:00:00Z"}"#,
        )
        .unwrap();
        let out = run(&s(&[
            "sign",
            "--key",
            key.to_str().unwrap(),
            manifest.to_str().unwrap(),
        ]))
        .unwrap();
        assert!(out.contains("components.json.minisig"));
        let sig = std::fs::read_to_string(dir.join("components.json.minisig")).unwrap();
        // minisign-verify (what the app uses) accepts it.
        let public = minisign_verify::PublicKey::from_base64(&pair.public_key_base64()).unwrap();
        public
            .verify(
                &std::fs::read(&manifest).unwrap(),
                &minisign_verify::Signature::decode(&sig).unwrap(),
                false,
            )
            .unwrap();
        let ok = run(&s(&[
            "verify",
            "--pubkey",
            &pair.public_key_base64(),
            manifest.to_str().unwrap(),
        ]))
        .unwrap();
        assert_eq!(ok, "signature ok");
        std::fs::write(&manifest, r#"{"schema":1}"#).unwrap();
        assert!(run(&s(&[
            "verify",
            "--pubkey",
            &pair.public_key_base64(),
            manifest.to_str().unwrap(),
        ]))
        .is_err());
        // An invalid manifest is never signed.
        assert!(run(&s(&[
            "sign",
            "--key",
            key.to_str().unwrap(),
            manifest.to_str().unwrap(),
        ]))
        .unwrap_err()
        .contains("issued_at"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keygen_never_overwrites_and_needs_its_folder() {
        let dir = scratch("keygen");
        assert!(run(&s(&["keygen"])).is_err());
        let first = run(&s(&["keygen", "--out", dir.to_str().unwrap()])).unwrap();
        assert!(first.contains("public key for the app: RW"));
        let pair = KeyPair::from_secret_key_file(
            &std::fs::read_to_string(dir.join("manifest.key")).unwrap(),
        )
        .unwrap();
        assert!(std::fs::read_to_string(dir.join("manifest.pub"))
            .unwrap()
            .contains(&pair.public_key_base64()));
        assert!(run(&s(&["keygen", "--out", dir.to_str().unwrap()]))
            .unwrap_err()
            .contains("nothing written"));
        assert!(run(&s(&["unknown"])).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
