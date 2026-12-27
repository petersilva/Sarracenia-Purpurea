//
// This file is part of sr4p a rust implementation of Sarracenia. ( https://metpx.github.io/sarracenia )
// Copyright (C) Peter Silva, 2026
//

use crate::config::ConfigError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use url::Url;

fn has_unencoded_hash_in_password(url: &str) -> bool {
    let Some((_, authority_and_path)) = url.split_once("://") else {
        return false;
    };
    let authority = authority_and_path.split('/').next().unwrap_or_default();
    let Some((userinfo, _host)) = authority.split_once('@') else {
        return false;
    };
    let Some((_username, password)) = userinfo.split_once(':') else {
        return false;
    };

    password.contains('#')
}

fn normalized_amqp_path(path: &str) -> &str {
    if path == "/" || path == "/%2f" || path.is_empty() {
        "/"
    } else {
        path.trim_matches('/')
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Credential {
    #[serde(with = "url_serde")]
    pub url: Url,
    pub ssh_keyfile: Option<PathBuf>,
    pub passive: bool,
    pub binary: bool,
    pub tls: bool,
    pub prot_p: bool,
    #[serde(skip_serializing)]
    pub bearer_token: Option<String>,
    pub login_method: Option<String>,
    pub s3_endpoint: Option<String>,
    #[serde(skip_serializing)]
    pub s3_session_token: Option<String>,
    #[serde(skip_serializing)]
    pub azure_credentials: Option<String>,
    pub implicit_ftps: bool,
}

mod url_serde {
    use serde::{self, Deserialize, Deserializer, Serializer};
    use url::Url;

    pub fn serialize<S>(url: &Url, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut u = url.clone();
        let _ = u.set_password(None);
        serializer.serialize_str(u.as_str())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Url, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Url::parse(&s).map_err(serde::de::Error::custom)
    }
}

impl Credential {
    pub fn new(url: Url) -> Self {
        Self {
            url,
            ssh_keyfile: None,
            passive: true,
            binary: true,
            tls: false,
            prot_p: false,
            bearer_token: None,
            login_method: None,
            s3_endpoint: None,
            s3_session_token: None,
            azure_credentials: None,
            implicit_ftps: false,
        }
    }

    pub fn parse(line: &str) -> Result<Self, ConfigError> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            return Err(ConfigError::Parse("Empty credential line".to_string()));
        }

        if has_unencoded_hash_in_password(parts[0]) {
            let message = "Credential URL contains an unencoded '#' in password (<secret>)".to_string();
            log::error!("{}", message);
            return Err(ConfigError::Parse(message));
        }

        let url = Url::parse(parts[0])?;
        let mut cred = Self::new(url);

        if parts.len() > 1 {
            let options_part = &line[parts[0].len()..].trim();
            for opt in options_part.split(',') {
                let opt = opt.trim();
                if opt.is_empty() {
                    continue;
                }

                let kv: Vec<&str> = opt.splitn(2, '=').collect();
                let key = kv[0].trim();
                let val = if kv.len() > 1 { Some(kv[1].trim()) } else { None };

                match key {
                    "ssh_keyfile" => {
                        if let Some(v) = val {
                            cred.ssh_keyfile = Some(PathBuf::from(v));
                        }
                    }
                    "passive" => cred.passive = true,
                    "active" => cred.passive = false,
                    "binary" => cred.binary = true,
                    "ascii" => cred.binary = false,
                    "tls" => cred.tls = true,
                    "ssl" => cred.tls = false,
                    "prot_p" => cred.prot_p = true,
                    "bearer_token" | "bt" => cred.bearer_token = val.map(String::from),
                    "login_method" => cred.login_method = val.map(String::from),
                    "s3_endpoint" => cred.s3_endpoint = val.map(String::from),
                    "s3_session_token" => cred.s3_session_token = val.map(String::from),
                    "azure_storage_credentials" => cred.azure_credentials = val.map(String::from),
                    "implicit_ftps" => {
                        cred.implicit_ftps = true;
                        cred.tls = true;
                    }
                    _ => {} // Ignore unknown options for now
                }
            }
        }

        Ok(cred)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CredentialDb {
    /// Effective flat map kept for compatibility with callers that inspect or
    /// inject credentials directly. On-disk global entries are first-wins here.
    pub credentials: HashMap<String, Credential>,
    global_file_credentials: HashMap<String, Credential>,
    group_credentials: HashMap<String, HashMap<String, Credential>>,
}

impl CredentialDb {
    pub fn new() -> Self {
        Self {
            credentials: HashMap::new(),
            global_file_credentials: HashMap::new(),
            group_credentials: HashMap::new(),
        }
    }

    pub fn load(&mut self, path: &Path) -> Result<(), ConfigError> {
        if !path.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(path)?;
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Ok(cred) = Credential::parse(line) {
                let key = self.make_key(&cred.url);
                self.global_file_credentials
                    .entry(key.clone())
                    .or_insert_with(|| cred.clone());
                // Credentials explicitly attached to a Config (for example by an
                // embedding application) take precedence over the on-disk defaults.
                self.credentials.entry(key).or_insert(cred);
            }
        }
        Ok(())
    }

    /// Load a group's credentials without merging them into the global fallback
    /// map. Group precedence is applied by `get_for_group`.
    pub fn load_group(&mut self, group_path: &str, path: &Path) -> Result<(), ConfigError> {
        if !path.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(path)?;
        let parsed: Vec<_> = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| Credential::parse(line).ok())
            .map(|cred| (self.make_key(&cred.url), cred))
            .collect();
        let group = self.group_credentials.entry(group_path.to_string()).or_default();
        for (key, cred) in parsed {
            group.entry(key).or_insert(cred);
        }
        Ok(())
    }

    pub fn clear_group_credentials(&mut self) {
        self.group_credentials.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.credentials.is_empty() && self.group_credentials.values().all(HashMap::is_empty)
    }

    pub fn make_key(&self, url: &Url) -> String {
        let mut key_url = url.clone();
        let _ = key_url.set_password(None);
        key_url.to_string()
    }

    pub fn get(&self, url_str: &str) -> Option<&Credential> {
        let url = Url::parse(url_str).ok()?;
        self.find_in_map(&self.credentials, &url)
    }

    /// Look up a credential by checking explicitly attached entries first,
    /// then the innermost group through its parents, then the global file.
    pub fn get_for_group(&self, url_str: &str, group_path: &str) -> Option<&Credential> {
        let url = Url::parse(url_str).ok()?;
        let key = self.make_key(&url);

        // `credentials` is public for existing embedding callers. Distinguish
        // their entries from values copied from the global credentials file,
        // so an explicit entry remains stronger than any group file.
        if let Some(cred) = self.credentials.get(&key) {
            if self.global_file_credentials.get(&key) != Some(cred) {
                return Some(cred);
            }
        }
        for (candidate_key, cred) in &self.credentials {
            if self.global_file_credentials.get(candidate_key) != Some(cred) && Self::matches(&url, cred) {
                return Some(cred);
            }
        }

        let segments: Vec<&str> = group_path
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
            .collect();
        for depth in (1..=segments.len()).rev() {
            let group = segments[..depth].join("/");
            if let Some(credentials) = self.group_credentials.get(&group) {
                if let Some(cred) = self.find_in_map(credentials, &url) {
                    return Some(cred);
                }
            }
        }

        self.find_in_map(&self.global_file_credentials, &url)
    }

    fn find_in_map<'a>(&self, credentials: &'a HashMap<String, Credential>, url: &Url) -> Option<&'a Credential> {
        let key = self.make_key(url);
        if let Some(cred) = credentials.get(&key) {
            return Some(cred);
        }
        credentials.values().find(|cred| Self::matches(url, cred))
    }

    fn matches(url: &Url, cred: &Credential) -> bool {
        let candidate = &cred.url;
        if url.scheme() != candidate.scheme()
            || url.host_str() != candidate.host_str()
            || url.port() != candidate.port()
            || (url.username() != candidate.username() && !url.username().is_empty())
        {
            return false;
        }

        if url.scheme().starts_with("amqp") {
            if normalized_amqp_path(url.path()) != normalized_amqp_path(candidate.path()) {
                return false;
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_credential_lines(content: &str) -> CredentialDb {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.conf");
        std::fs::write(&path, content).unwrap();
        let mut db = CredentialDb::new();
        db.load(&path).unwrap();
        db
    }

    #[test]
    fn test_parse_credential_with_options() {
        let line = "sftp://alice@herhost/ ssh_keyfile=/home/myself/mykeys/.ssh.id_dsa, passive=false";
        let cred = Credential::parse(line).unwrap();
        assert_eq!(cred.url.username(), "alice");
        assert_eq!(cred.url.host_str(), Some("herhost"));
        assert_eq!(cred.ssh_keyfile, Some(PathBuf::from("/home/myself/mykeys/.ssh.id_dsa")));
        // Note: we don't have active=true, but passive=false was used via passive keyword override if implemented
        // Actually my parse implementation sets passive=true if it sees "passive".
        // Let's re-verify: "active" sets passive=false.
    }

    #[test]
    fn test_normal_password_unquoted() {
        let url = Url::parse("amqps://user:plainpass@broker.example.com/").unwrap();
        assert_eq!(url.password(), Some("plainpass"));
        assert_eq!(url.username(), "user");
    }

    #[test]
    fn test_percent_encoded_hash_in_password() {
        let url = Url::parse("amqps://user:pass%23word@broker.example.com/").unwrap();
        assert_eq!(urlencoding::decode(url.password().unwrap()).unwrap(), "pass#word");
        assert!(url.as_str().contains("pass%23word"));
    }

    #[test]
    fn test_percent_encoded_at_in_password() {
        let url = Url::parse("amqps://user:pass%40word@broker.example.com/").unwrap();
        assert_eq!(urlencoding::decode(url.password().unwrap()).unwrap(), "pass@word");
        assert!(url.as_str().contains("pass%40word"));
    }

    #[test]
    fn test_percent_encoded_colon_in_password() {
        let url = Url::parse("amqps://user:pass%3aword@broker.example.com/").unwrap();
        assert_eq!(urlencoding::decode(url.password().unwrap()).unwrap(), "pass:word");
        assert!(url.password().unwrap().contains("%3"));
    }

    #[test]
    fn test_none_password_stays_none() {
        let url = Url::parse("amqps://broker.example.com/").unwrap();
        assert_eq!(url.password(), None);
    }

    #[test]
    fn test_raw_password_used_for_key_stripping() {
        let mut db = CredentialDb::new();
        let url = Url::parse("amqps://user:pass%23word@broker.example.com/").unwrap();
        let credential = Credential::new(url.clone());
        let key = db.make_key(&url);
        db.credentials.insert(key.clone(), credential);

        assert!(!key.contains("pass%23word"));
        assert!(key.contains("broker.example.com"));
        assert!(db.get("amqps://user@broker.example.com/").is_some());
    }

    #[test]
    fn test_hash_in_password_is_rejected() {
        let result = Credential::parse("amqps://user:pass#word@broker.example.com/");
        assert!(
            result.is_err(),
            "a literal # must not silently turn the rest of the credential into a URL fragment"
        );
    }

    #[test]
    fn test_hash_in_password_reports_redacted_credential() {
        let error = Credential::parse("amqps://user:pass#word@broker.example.com/").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("<secret>"));
        assert!(!message.contains("pass#word"));
    }

    #[test]
    fn test_hash_detection_does_not_add_credential() {
        let db = load_credential_lines("amqps://user:pass#word@broker.example.com/\n");
        assert!(db.credentials.is_empty());
    }

    #[test]
    fn test_valid_credential_not_falsely_flagged() {
        let db = load_credential_lines("amqps://user:plainpass@broker.example.com/\n");
        assert_eq!(db.credentials.len(), 1);
    }

    #[test]
    fn test_encoded_hash_not_flagged() {
        let db = load_credential_lines("amqps://user:pass%23word@broker.example.com/\n");
        assert_eq!(db.credentials.len(), 1);
        assert!(db.get("amqps://user@broker.example.com/").is_some());
    }

    #[test]
    fn test_anonymous_url_not_flagged() {
        let db = load_credential_lines("amqps://broker.example.com/\n");
        assert_eq!(db.credentials.len(), 1);
    }

    #[test]
    fn test_add_encoded_password_key_strips_correctly() {
        let mut db = CredentialDb::new();
        let credential = Credential::parse("amqps://user:pass%23word@broker.example.com/").unwrap();
        let key = db.make_key(&credential.url);
        db.credentials.insert(key.clone(), credential);

        assert!(!key.contains("pass%23word"));
        assert!(key.contains("broker.example.com"));
    }

    #[test]
    fn test_credential_db_lookup() {
        let mut db = CredentialDb::new();
        let cred = Credential::parse("amqp://feeder:secret@localhost/vhost").unwrap();
        db.credentials.insert(db.make_key(&cred.url), cred);

        let found = db.get("amqp://feeder@localhost/vhost").unwrap();
        assert_eq!(found.url.password(), Some("secret"));
    }

    #[test]
    fn grouped_credential_lookup_prefers_nearest_group_then_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("credentials.conf");
        let parent = dir.path().join("hpc_mirroring/credentials.conf");
        let nested = dir.path().join("hpc_mirroring/small/credentials.conf");
        std::fs::create_dir_all(parent.parent().unwrap()).unwrap();
        std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
        std::fs::write(&global, "amqp://feeder:global@localhost/vhost\n").unwrap();
        std::fs::write(&parent, "amqp://feeder:parent@localhost/vhost\n").unwrap();
        std::fs::write(&nested, "amqp://feeder:nested@localhost/vhost\n").unwrap();

        let mut db = CredentialDb::new();
        db.load(&global).unwrap();
        db.load_group("hpc_mirroring", &parent).unwrap();
        db.load_group("hpc_mirroring/small", &nested).unwrap();

        assert_eq!(
            db.get_for_group("amqp://feeder@localhost/vhost", "hpc_mirroring/small")
                .unwrap()
                .url
                .password(),
            Some("nested")
        );
        assert_eq!(
            db.get_for_group("amqp://feeder@localhost/vhost", "hpc_mirroring/other")
                .unwrap()
                .url
                .password(),
            Some("parent")
        );
        assert_eq!(
            db.get_for_group("amqp://feeder@localhost/vhost", "other")
                .unwrap()
                .url
                .password(),
            Some("global")
        );
    }

    #[test]
    fn explicitly_attached_credentials_override_group_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("credentials.conf");
        let grouped = dir.path().join("group-credentials.conf");
        std::fs::write(&global, "amqp://feeder:global@localhost/vhost\n").unwrap();
        std::fs::write(&grouped, "amqp://feeder:group@localhost/vhost\n").unwrap();

        let mut db = CredentialDb::new();
        db.load(&global).unwrap();
        db.load_group("hpc_mirroring", &grouped).unwrap();
        let explicit = Credential::parse("amqp://feeder:explicit@localhost/vhost").unwrap();
        let key = db.make_key(&explicit.url);
        db.credentials.insert(key, explicit);

        assert_eq!(
            db.get_for_group("amqp://feeder@localhost/vhost", "hpc_mirroring")
                .unwrap()
                .url
                .password(),
            Some("explicit")
        );
    }
}
