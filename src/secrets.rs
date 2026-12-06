use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use base64::{Engine as _, engine::general_purpose};
use pbkdf2::{hmac::Hmac, pbkdf2};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::{env, fs};

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const PBKDF2_ROUNDS: u32 = 100_000;

#[derive(Debug, Clone)]
pub struct SecretsManager {
    pub mode: SecretMode,
    pub secrets: toml::Value,
    pub config_path: PathBuf,
    pub(crate) file_digest: Option<[u8; 32]>,
    pub encryption_key: Option<[u8; KEY_LEN]>,
    pub salt: Option<[u8; SALT_LEN]>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub enum SecretMode {
    Secret,
    Env,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedFile {
    encrypted: bool,
    salt: Option<String>,
    nonce: Option<String>,
    data: String, // Base64 encoded ciphertext or plain TOML content if not encrypted
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum SecretEdit {
    Create { name: String, value: String },
    Rename { name: String, new_name: String },
    Delete { name: String },
}

#[derive(Debug)]
pub enum SecretsError {
    FileNotFound(String),
    InvalidFormat(String),
    PermissionError(String),
    SecretNotFound(String),
    IoError(String),
    EncryptionError(String),
    DecryptionError(String),
    SetSecretError(String),
    Conflict(String),
}

impl std::fmt::Display for SecretsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretsError::FileNotFound(path) => write!(f, "Secrets file not found: {}", path),
            SecretsError::InvalidFormat(msg) => write!(f, "Invalid secrets file format: {}", msg),
            SecretsError::PermissionError(msg) => write!(f, "Permission error: {}", msg),
            SecretsError::SecretNotFound(msg) => write!(f, "Secret not found: {}", msg),
            SecretsError::IoError(msg) => write!(f, "IO error: {}", msg),
            SecretsError::EncryptionError(msg) => write!(f, "Encryption error: {}", msg),
            SecretsError::DecryptionError(msg) => write!(f, "Decryption error: {}", msg),
            SecretsError::Conflict(msg) => f.write_str(msg),
            SecretsError::SetSecretError(msg) => write!(f, "Set Secret error: {}", msg),
        }
    }
}

impl std::error::Error for SecretsError {}

// Keep literal dots in existing TOML keys distinct from nested table paths.
fn key_parts(mut path: &str) -> Vec<String> {
    let mut parts = Vec::new();
    loop {
        if path.starts_with('"') {
            let mut quoted = serde_json::Deserializer::from_str(path).into_iter::<String>();
            if let Some(Ok(part)) = quoted.next() {
                let rest = &path[quoted.byte_offset()..];
                if rest.is_empty() {
                    parts.push(part);
                    break;
                }
                if let Some(tail) = rest.strip_prefix('.') {
                    parts.push(part);
                    path = tail;
                    continue;
                }
            }
        }
        match path.split_once('.') {
            Some((head, tail)) => {
                parts.push(head.to_owned());
                path = tail;
            }
            None => {
                parts.push(path.to_owned());
                break;
            }
        }
    }
    parts
}

impl SecretsManager {
    /// Get the default secrets file path following XDG standards
    pub fn default_config_path() -> PathBuf {
        if let Ok(config_dir) = std::env::var("XDG_CONFIG_HOME") {
            PathBuf::from(config_dir)
                .join("ai_arena")
                .join("secrets.toml")
        } else if let Some(home) = dirs::home_dir() {
            home.join(".config").join("ai_arena").join("secrets.toml")
        } else {
            PathBuf::from(".ai_arena").join("secrets.toml")
        }
    }

    /// Load secrets from the default location or a custom path
    pub fn load() -> Result<Self, SecretsError> {
        Self::load_from_path(&Self::default_config_path())
    }

    /// Load secrets from a specific path
    pub fn load_from_path(path: &Path) -> Result<Self, SecretsError> {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::empty_at(path)),
            Err(e) => return Err(SecretsError::IoError(e.to_string())),
        };
        let digest = Sha256::digest(content.as_bytes()).into();

        // Check permissions
        if let Ok(metadata) = fs::metadata(path) {
            let mode = metadata.permissions().mode();
            if (mode & 0o007) != 0 {
                eprintln!(
                    "⚠️  Warning: Secrets file is readable by others. Consider running: chmod 600 {}",
                    path.display()
                );
            }
        }

        // Try to parse as EncryptedFile structure
        if let Ok(encrypted_file) = toml::from_str::<EncryptedFile>(&content)
            && encrypted_file.encrypted
        {
            return Self::decrypt_and_load(path, encrypted_file, digest);
        }

        // Fallback: Assume plain TOML
        let secrets: toml::Value = toml::from_str(&content)
            .map_err(|e| SecretsError::InvalidFormat(format!("Failed to parse TOML: {}", e)))?;

        Ok(Self {
            mode: SecretMode::Secret,
            secrets,
            config_path: path.to_path_buf(),
            file_digest: Some(digest),
            encryption_key: None,
            salt: None,
        })
    }

    pub fn empty_at(path: &Path) -> Self {
        Self {
            mode: SecretMode::Env,
            secrets: toml::Table::new().into(),
            config_path: path.to_owned(),
            file_digest: None,
            encryption_key: None,
            salt: None,
        }
    }

    fn decrypt_and_load(
        path: &Path,
        file: EncryptedFile,
        digest: [u8; 32],
    ) -> Result<Self, SecretsError> {
        let salt = general_purpose::STANDARD
            .decode(file.salt.ok_or_else(|| {
                SecretsError::InvalidFormat("Missing salt for encrypted file".to_string())
            })?)
            .map_err(|e| SecretsError::InvalidFormat(format!("Invalid salt base64: {}", e)))?;

        let nonce_bytes = general_purpose::STANDARD
            .decode(file.nonce.ok_or_else(|| {
                SecretsError::InvalidFormat("Missing nonce for encrypted file".to_string())
            })?)
            .map_err(|e| SecretsError::InvalidFormat(format!("Invalid nonce base64: {}", e)))?;

        let ciphertext = general_purpose::STANDARD.decode(&file.data).map_err(|e| {
            SecretsError::InvalidFormat(format!("Invalid ciphertext base64: {}", e))
        })?;

        // Prompt for password
        print!("Enter password for secrets file: ");
        io::stdout().flush().unwrap();
        let password = rpassword::read_password()
            .map_err(|e| SecretsError::IoError(format!("Failed to read password: {}", e)))?;

        // Derive key
        let mut key = [0u8; KEY_LEN];
        let _ = pbkdf2::<Hmac<Sha256>>(password.as_bytes(), &salt, PBKDF2_ROUNDS, &mut key); // Decrypt
        let cipher = Aes256Gcm::new(&key.into());
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = cipher.decrypt(nonce, ciphertext.as_ref()).map_err(|_| {
            SecretsError::DecryptionError("Invalid password or corrupted data".to_string())
        })?;

        let secrets_str = String::from_utf8(plaintext)
            .map_err(|e| SecretsError::DecryptionError(format!("Invalid UTF-8: {}", e)))?;

        let secrets: toml::Value = toml::from_str(&secrets_str).map_err(|e| {
            SecretsError::InvalidFormat(format!("Failed to parse decrypted TOML: {}", e))
        })?;

        let mut salt_bytes = [0u8; SALT_LEN];
        if salt.len() != SALT_LEN {
            return Err(SecretsError::InvalidFormat(
                "Invalid salt length".to_string(),
            ));
        }
        salt_bytes.copy_from_slice(&salt);

        Ok(Self {
            mode: SecretMode::Secret,
            secrets,
            config_path: path.to_path_buf(),
            file_digest: Some(digest),
            encryption_key: Some(key),
            salt: Some(salt_bytes),
        })
    }

    /// List every stored secret key (never the values) in dot notation, one per line,
    /// e.g. "openai.default.api_key". Returns `None` when no secrets are stored.
    pub fn list(&self) -> Option<String> {
        match self.mode {
            SecretMode::Env => Some("Not supported in Env mode.".to_string()),
            SecretMode::Secret => {
                let keys = self.key_names();
                if keys.is_empty() {
                    None
                } else {
                    Some(keys.join("\n"))
                }
            }
        }
    }

    pub fn key_names(&self) -> Vec<String> {
        let mut keys = Vec::new();
        Self::collect_keys(&self.secrets, "", &mut keys);
        keys
    }

    /// Walk nested tables, recording the dotted path of every non-table value.
    fn collect_keys(value: &toml::Value, prefix: &str, keys: &mut Vec<String>) {
        match value {
            toml::Value::Table(table) => {
                for (name, child) in table {
                    let name = if name.contains('.') || name.starts_with('"') || name.is_empty() {
                        serde_json::to_string(name).expect("serialize key name")
                    } else {
                        name.clone()
                    };
                    let path = if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}.{name}")
                    };
                    Self::collect_keys(child, &path, keys);
                }
            }
            _ => keys.push(prefix.to_string()),
        }
    }

    /// Get a secret value by key (supports dot notation, e.g., "openai.default.api_key")
    pub fn get(&self, key: &str) -> Option<String> {
        match self.mode {
            SecretMode::Env => {
                println!("get from env");
                let key_vec: Vec<&str> = key.split('.').collect();
                let key_con = key_vec.join("_");

                match env::var(key_con) {
                    Ok(val) => return Some(val),
                    //TODO: Dont eat errors
                    Err(_) => None,
                }
            }
            SecretMode::Secret => {
                let mut current = &self.secrets;
                for part in key_parts(key) {
                    current = current.get(&part)?;
                }
                current.as_str().map(str::to_owned)
            }
        }
    }

    fn insert(&mut self, key: &str, value: toml::Value, replace: bool) -> Result<(), SecretsError> {
        let parts = key_parts(key);
        if parts.len() >= 80
            || parts.iter().any(|part| {
                part.is_empty() || part.trim() != part || part.chars().any(char::is_control)
            })
        {
            return Err(SecretsError::SetSecretError(
                "Enter a valid dot-separated name.".into(),
            ));
        }
        let (leaf, parents) = parts.split_last().unwrap();
        let mut table = self.secrets.as_table_mut().unwrap();
        for part in parents {
            table = table
                .entry(part)
                .or_insert_with(|| toml::Table::new().into())
                .as_table_mut()
                .ok_or_else(|| {
                    SecretsError::Conflict("A secret already occupies part of that name.".into())
                })?;
        }
        if table.get(leaf).is_some_and(|v| !replace || v.is_table()) {
            return Err(SecretsError::Conflict(
                "That name is already in use.".into(),
            ));
        }
        table.insert(leaf.clone(), value);
        Ok(())
    }

    /// Remove one leaf and prune the empty tables it leaves behind.
    fn take(&mut self, name: &str) -> Result<toml::Value, SecretsError> {
        fn remove(table: &mut toml::Table, path: &[String]) -> Option<toml::Value> {
            let (head, tail) = path.split_first()?;
            if !tail.is_empty() {
                let child = table.get_mut(head)?.as_table_mut()?;
                let value = remove(child, tail)?;
                if child.is_empty() {
                    table.remove(head);
                }
                Some(value)
            } else if table.get(head)?.is_table() {
                None
            } else {
                table.remove(head)
            }
        }
        remove(self.secrets.as_table_mut().unwrap(), &key_parts(name))
            .ok_or_else(|| SecretsError::SecretNotFound(name.to_owned()))
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), SecretsError> {
        if matches!(self.mode, SecretMode::Env) {
            return Err(SecretsError::SetSecretError(
                "Cannot set environment variables.".into(),
            ));
        }
        self.insert(key, toml::Value::String(value.to_owned()), true)
    }

    pub fn apply_edit(&mut self, edit: &SecretEdit) -> Result<(), SecretsError> {
        let mut next = self.clone();
        match edit {
            SecretEdit::Create { name, value } => {
                if value.trim().is_empty() {
                    return Err(SecretsError::SetSecretError("Enter a secret value.".into()));
                }
                next.insert(name, toml::Value::String(value.clone()), false)?;
            }
            SecretEdit::Rename { name, new_name } => {
                let value = next.take(name)?;
                next.insert(new_name, value, false)?;
            }
            SecretEdit::Delete { name } => {
                next.take(name)?;
            }
        }
        next.mode = SecretMode::Secret;
        next.save()?;
        *self = next;
        Ok(())
    }

    /// Save secrets to disk, preserving the encryption of the loaded store.
    pub fn save(&mut self) -> Result<(), SecretsError> {
        let toml_string = toml::to_string(&self.secrets)
            .map_err(|e| SecretsError::IoError(format!("Failed to serialize secrets: {}", e)))?;

        let output_content = if let Some(key) = self.encryption_key {
            // Encrypt
            let salt_bytes = self.salt.ok_or_else(|| {
                SecretsError::EncryptionError("Missing salt for encryption".to_string())
            })?;

            let mut nonce_bytes = [0u8; NONCE_LEN];
            OsRng.fill_bytes(&mut nonce_bytes);

            let cipher = Aes256Gcm::new(&key.into());
            let nonce = Nonce::from_slice(&nonce_bytes);
            let ciphertext = cipher
                .encrypt(nonce, toml_string.as_bytes())
                .map_err(|e| SecretsError::EncryptionError(format!("Encryption failed: {}", e)))?;

            let encrypted_file = EncryptedFile {
                encrypted: true,
                salt: Some(general_purpose::STANDARD.encode(salt_bytes)),
                nonce: Some(general_purpose::STANDARD.encode(nonce_bytes)),
                data: general_purpose::STANDARD.encode(ciphertext),
            };

            toml::to_string(&encrypted_file).map_err(|e| {
                SecretsError::IoError(format!("Failed to serialize encrypted file: {}", e))
            })?
        } else {
            // Plain text
            toml_string
        };

        let io_error = |e: io::Error| SecretsError::IoError(e.to_string());
        let path = match self.config_path.canonicalize() {
            Ok(path) => path,
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.config_path.clone(),
            Err(e) => return Err(io_error(e)),
        };
        let parent = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(io_error)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path.with_added_extension("lock"))
            .map_err(io_error)?;
        lock.lock().map_err(io_error)?;
        let on_disk = match fs::metadata(&path) {
            Ok(m) if m.is_file() => Some(Sha256::digest(fs::read(&path).map_err(io_error)?).into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Ok(_) => {
                return Err(SecretsError::IoError(
                    "Expected a regular secrets file.".into(),
                ));
            }
            Err(e) => return Err(io_error(e)),
        };
        if on_disk != self.file_digest {
            return Err(SecretsError::Conflict(
                "The secrets file changed on disk. Restart Arena or rerun the CLI command to load the current file.".into(),
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
        file.write_all(output_content.as_bytes())
            .map_err(io_error)?;
        file.as_file().sync_all().map_err(io_error)?;
        file.persist(&path).map_err(|e| io_error(e.error))?;
        self.file_digest = Some(Sha256::digest(output_content.as_bytes()).into());
        Ok(())
    }

    /// Enable encryption by setting a password
    pub fn set_password(&mut self, password: &str) {
        let mut salt = [0u8; SALT_LEN];
        OsRng.fill_bytes(&mut salt);

        let mut key = [0u8; KEY_LEN];
        let _ = pbkdf2::<Hmac<Sha256>>(password.as_bytes(), &salt, PBKDF2_ROUNDS, &mut key);
        self.encryption_key = Some(key);
        self.salt = Some(salt);
    }

    /// List available secret profiles found in the secrets file
    pub fn list_profiles(&self) -> Vec<String> {
        let mut profiles = std::collections::HashSet::new();

        // Check if there is a "secrets" table, otherwise assume root is the container
        let root = self.secrets.get("secrets").unwrap_or(&self.secrets);

        if let Some(table) = root.as_table() {
            println!(
                "SecretsManager: Found {} top-level keys in secrets",
                table.len()
            );
            for (provider, provider_value) in table {
                if let Some(provider_table) = provider_value.as_table() {
                    println!(
                        "SecretsManager: Found provider '{}' with {} profiles",
                        provider,
                        provider_table.len()
                    );
                    for (profile, _) in provider_table {
                        profiles.insert(format!("{}.{}", provider, profile));
                    }
                } else {
                    println!(
                        "SecretsManager: Key '{}' is not a table, treating as a direct profile",
                        provider
                    );
                    profiles.insert(provider.clone());
                }
            }
        } else {
            println!("SecretsManager: Root is not a table!");
        }

        let mut result: Vec<String> = profiles.into_iter().collect();
        result.sort();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_dots_and_nested_paths_are_independently_editable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.toml");
        fs::write(
            &path,
            r#""openai.work" = "flat"
[openai]
work = "nested"
"#,
        )
        .unwrap();
        let mut store = SecretsManager::load_from_path(&path).unwrap();
        let literal = r#""openai.work""#;
        assert!(store.key_names().contains(&literal.to_owned()));
        store
            .apply_edit(&SecretEdit::Rename {
                name: literal.into(),
                new_name: "openai.personal".into(),
            })
            .unwrap();
        assert_eq!(store.get("openai.work").as_deref(), Some("nested"));
        assert_eq!(store.get("openai.personal").as_deref(), Some("flat"));
    }

    #[test]
    fn edits_preserve_encryption_and_leave_stale_writers_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.toml");
        let mut store = SecretsManager::load_from_path(&path).unwrap();
        store.set_password("fixture password");
        store
            .apply_edit(&SecretEdit::Create {
                name: "openai.old".into(),
                value: "fixture value".into(),
            })
            .unwrap();
        let mut stale = store.clone();
        store
            .apply_edit(&SecretEdit::Rename {
                name: "openai.old".into(),
                new_name: "openai.new".into(),
            })
            .unwrap();
        let bytes = fs::read_to_string(&path).unwrap();
        let encrypted: EncryptedFile = toml::from_str(&bytes).unwrap();
        assert!(encrypted.encrypted);
        assert!(!bytes.contains("fixture value"));
        let nonce = general_purpose::STANDARD
            .decode(encrypted.nonce.unwrap())
            .unwrap();
        let cipher = Aes256Gcm::new(&store.encryption_key.unwrap().into());
        let data = general_purpose::STANDARD.decode(encrypted.data).unwrap();
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce), data.as_ref())
            .unwrap();
        assert_eq!(
            toml::from_str::<toml::Value>(std::str::from_utf8(&plaintext).unwrap()).unwrap(),
            store.secrets
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(matches!(
            stale.apply_edit(&SecretEdit::Delete {
                name: "openai.old".into()
            }),
            Err(SecretsError::Conflict(_))
        ));
        assert_eq!(stale.key_names(), ["openai.old"]);
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
    }

    #[test]
    fn test_list_profiles() {
        let toml_str = r#"
            [secrets]
            [secrets.openai]
            default = { api_key = "sk-..." }
            dev = { api_key = "sk-..." }

            [secrets.anthropic]
            prod = { api_key = "sk-ant-..." }
        "#;

        let secrets: toml::Value = toml::from_str(toml_str).unwrap();
        let manager = SecretsManager {
            mode: SecretMode::Secret,
            secrets,
            config_path: PathBuf::from("dummy"),
            file_digest: None,
            encryption_key: None,
            salt: None,
        };

        let profiles = manager.list_profiles();
        assert!(profiles.contains(&"openai.default".to_string()));
        assert!(profiles.contains(&"openai.dev".to_string()));
        assert!(profiles.contains(&"anthropic.prod".to_string()));
        assert_eq!(profiles.len(), 3);
    }

    #[test]
    fn test_list_keys_without_values() {
        let toml_str = r#"
            top_level = "sk-top"

            [openai]
            default = { api_key = "sk-openai" }

            [anthropic.prod]
            api_key = "sk-ant"
            org = "org-123"
        "#;

        let manager = SecretsManager {
            mode: SecretMode::Secret,
            secrets: toml::from_str(toml_str).unwrap(),
            config_path: PathBuf::from("dummy"),
            file_digest: None,
            encryption_key: None,
            salt: None,
        };

        let listed = manager.list().unwrap();
        let mut keys: Vec<&str> = listed.lines().collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "anthropic.prod.api_key",
                "anthropic.prod.org",
                "openai.default.api_key",
                "top_level",
            ]
        );
        assert!(!listed.contains("sk-"));
        assert!(!listed.contains("org-123"));
    }

    #[test]
    fn test_list_empty() {
        let manager = SecretsManager {
            mode: SecretMode::Secret,
            secrets: toml::from_str("").unwrap(),
            config_path: PathBuf::from("dummy"),
            file_digest: None,
            encryption_key: None,
            salt: None,
        };

        assert_eq!(manager.list(), None);
    }

    #[test]
    fn test_list_profiles_empty() {
        let toml_str = "";
        let secrets: toml::Value = toml::from_str(toml_str).unwrap();
        let manager = SecretsManager {
            mode: SecretMode::Secret,
            secrets,
            config_path: PathBuf::from("dummy"),
            file_digest: None,
            encryption_key: None,
            salt: None,
        };

        let profiles = manager.list_profiles();
        assert!(profiles.is_empty());
    }

    #[test]
    fn test_list_profiles_flat() {
        let toml_str = r#"
            [openai]
            default = { api_key = "sk-..." }

            [anthropic]
            dev = { api_key = "sk-ant-..." }
        "#;

        let secrets: toml::Value = toml::from_str(toml_str).unwrap();
        let manager = SecretsManager {
            mode: SecretMode::Secret,
            secrets,
            config_path: PathBuf::from("dummy"),
            file_digest: None,
            encryption_key: None,
            salt: None,
        };

        let profiles = manager.list_profiles();
        assert!(profiles.contains(&"openai.default".to_string()));
        assert!(profiles.contains(&"anthropic.dev".to_string()));
        assert_eq!(profiles.len(), 2);
    }
}
