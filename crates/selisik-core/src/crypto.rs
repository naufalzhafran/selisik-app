//! Encrypts saved passwords. The format is the Electron app's `simple-encryptor`:
//! hex HMAC-SHA256, hex IV, then base64 AES-256-CBC of the value as JSON.

use crate::{Error, IoContext, Result};
use aes::Aes256;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

/// Not a secret: the Electron app wraps its `.key` file with this fixed value.
const ELECTRON_KEY_FILE_PASSPHRASE: &str =
    "38782F413F442A472D4B6150645367566B59703373367639792442264529482B";

const MAC_LENGTH: usize = 64;
const IV_LENGTH: usize = 32;

#[derive(Clone)]
pub struct Encryptor([u8; 32]);

impl Encryptor {
    pub fn new(passphrase: &str) -> Self {
        Self(Sha256::digest(passphrase).into())
    }

    /// Reads the key file, creating it with a random key if it doesn't exist.
    pub fn open(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(key) => {
                let key = key.trim();
                if key.len() != 64 || from_hex(key).is_none() {
                    return Err(Error::InvalidKey(path.into()));
                }
                Ok(Self::new(key))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let key = to_hex(&random::<32>());
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let mut file = options.open(path).at(path)?;
                file.write_all(key.as_bytes()).at(path)?;
                Ok(Self::new(&key))
            }
            Err(error) => Err(error).at(path),
        }
    }

    /// Reads the Electron app's `.key` file.
    pub fn open_electron(path: &Path) -> Result<Self> {
        let invalid = || Error::InvalidKey(path.into());
        let file = fs::read_to_string(path).at(path)?;
        let key = Self::new(ELECTRON_KEY_FILE_PASSPHRASE)
            .decrypt_json(file.trim())
            .map_err(|_| invalid())?;
        let key = key["encryptionKey"].as_str().ok_or_else(invalid)?;
        Ok(Self::new(key))
    }

    pub fn encrypt(&self, value: &str) -> String {
        let iv = random::<16>();
        let json = serde_json::Value::from(value).to_string();
        let encrypted = cbc::Encryptor::<Aes256>::new(&self.0.into(), &iv.into())
            .encrypt_padded_vec::<Pkcs7>(json.as_bytes());
        let body = to_hex(&iv) + &BASE64.encode(encrypted);
        to_hex(&self.mac(&body).finalize().into_bytes()) + &body
    }

    pub fn decrypt(&self, value: &str) -> Result<String> {
        match self.decrypt_json(value)? {
            serde_json::Value::String(text) => Ok(text),
            serde_json::Value::Null => Ok(String::new()),
            other => Ok(other.to_string()),
        }
    }

    fn decrypt_json(&self, value: &str) -> Result<serde_json::Value> {
        let decrypt = || {
            let (mac, body) = value.split_at_checked(MAC_LENGTH)?;
            self.mac(body).verify_slice(&from_hex(mac)?).ok()?;
            let (iv, encrypted) = body.split_at_checked(IV_LENGTH)?;
            let iv: [u8; 16] = from_hex(iv)?.try_into().ok()?;
            let json = cbc::Decryptor::<Aes256>::new(&self.0.into(), &iv.into())
                .decrypt_padded_vec::<Pkcs7>(&BASE64.decode(encrypted).ok()?)
                .ok()?;
            serde_json::from_slice(&json).ok()
        };
        decrypt().ok_or(Error::Decrypt)
    }

    fn mac(&self, body: &str) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC takes any key length");
        mac.update(body.as_bytes());
        mac
    }
}

/// Keeps the key out of debug output.
impl std::fmt::Debug for Encryptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Encryptor")
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system provides random data");
    bytes
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made with the `simple-encryptor` package the Electron app uses.
    const FROM_ELECTRON: &str = "0836dfc2db9973f416ee972bd7f93019905229fc80e3d619e789e3636e06fc1f9a6ea843dd9c4962ab35c4dbed549e71H8D5bHNrpG1AwbJLHB1634Rsb1vFEWCO1LihCYI0zGg=";

    #[test]
    fn reads_values_from_the_electron_app() {
        let value = Encryptor::new("a test passphrase").decrypt(FROM_ELECTRON);
        assert_eq!(value.unwrap(), "pässword \"quoted\"");
    }

    #[test]
    fn round_trips() {
        let encryptor = Encryptor::new("a test passphrase");
        let encrypted = encryptor.encrypt("secret");
        assert_ne!(encrypted, encryptor.encrypt("secret"));
        assert_eq!(encryptor.decrypt(&encrypted).unwrap(), "secret");
    }

    #[test]
    fn rejects_wrong_keys_and_changed_values() {
        let wrong = Encryptor::new("another passphrase");
        assert!(matches!(wrong.decrypt(FROM_ELECTRON), Err(Error::Decrypt)));
        let encryptor = Encryptor::new("a test passphrase");
        for value in ["", "short", "é", &FROM_ELECTRON.replace('A', "B")] {
            assert!(encryptor.decrypt(value).is_err());
        }
    }

    #[test]
    fn creates_the_key_once_and_rejects_a_damaged_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let encrypted = Encryptor::open(&path).unwrap().encrypt("secret");
        let again = Encryptor::open(&path).unwrap();
        assert_eq!(again.decrypt(&encrypted).unwrap(), "secret");
        fs::write(&path, "damaged").unwrap();
        assert!(matches!(Encryptor::open(&path), Err(Error::InvalidKey(_))));
    }
}
