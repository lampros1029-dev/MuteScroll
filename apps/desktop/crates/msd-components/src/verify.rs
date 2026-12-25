//! SHA-256 checks against pinned hashes, in memory and streamed from disk.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

pub fn hash_matches(bytes: &[u8], expected_hex: &str) -> bool {
    sha256_hex(bytes).eq_ignore_ascii_case(expected_hex)
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Hash `len` bytes (or the whole file when `None`) into `hasher`, streaming 1 MiB at a time.
/// `keep_going` is polled between blocks so a cancel stops a long re-hash.
pub fn hash_file_into(
    path: &Path,
    len: Option<u64>,
    hasher: &mut Sha256,
    keep_going: &dyn Fn() -> bool,
) -> io::Result<u64> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if !keep_going() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        let want = match len {
            Some(limit) => {
                let left = limit.saturating_sub(done);
                if left == 0 {
                    break;
                }
                left.min(buf.len() as u64) as usize
            }
            None => buf.len(),
        };
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
    }
    Ok(done)
}

/// Streamed SHA-256 of a whole file, lowercase hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    hash_file_into(path, None, &mut hasher, &|| true)?;
    Ok(to_hex(&hasher.finalize()))
}

pub fn file_matches(path: &Path, expected_hex: &str) -> io::Result<bool> {
    Ok(sha256_file(path)?.eq_ignore_ascii_case(expected_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_known_empty_hash() {
        assert!(hash_matches(
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        ));
    }

    #[test]
    fn file_hash_equals_memory_hash() {
        let dir = crate::scratch_dir().join(format!("msd-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f.bin");
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_hex(&data));
        let mut h = Sha256::new();
        let n = hash_file_into(&path, Some(1000), &mut h, &|| true).unwrap();
        assert_eq!(n, 1000);
        assert_eq!(to_hex(&h.finalize()), sha256_hex(&data[..1000]));
        std::fs::remove_dir_all(&dir).ok();
    }
}
