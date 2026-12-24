use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub account: String,
    pub address: Ipv4Addr,
    pub portable: String,
    pub share: String,
    pub drive: String,
    pub remember: bool,
    pub startup: bool,
}

impl Settings {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let s: Self = serde_json::from_slice(bytes)?;
        let account = &s.account;
        if account.is_empty()
            || account.len() > 20
            || account.starts_with('.')
            || account.ends_with('.')
            || !account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err("Use a limited local Windows account.".into());
        }
        if matches!(s.address.octets()[0], 0 | 127 | 224..=255) {
            return Err("Select the Windows network interface address.".into());
        }
        let root = s.portable.as_bytes();
        if root.len() < 4
            || !root[0].is_ascii_alphabetic()
            || &root[1..3] != b":\\"
            || !s.portable[3..].split('\\').all(valid_component)
        {
            return Err("Use an absolute local portable MusicBee folder.".into());
        }
        if !s.share.is_empty() {
            let parts: Vec<_> = s
                .share
                .strip_prefix(r"\\")
                .unwrap_or_default()
                .split('\\')
                .collect();
            if parts.len() < 2
                || parts[0].contains('@')
                || !parts.iter().all(|p| valid_component(p))
            {
                return Err("Enter a UNC share or subfolder, or leave it empty.".into());
            }
        }
        if s.drive.len() != 1 || !s.drive.as_bytes()[0].is_ascii_alphabetic() {
            return Err("Choose a single drive letter.".into());
        }
        Ok(s)
    }

    pub fn encode(&self) -> Result<String> {
        Ok(STANDARD.encode(serde_json::to_vec(self)?))
    }

    pub fn decode(encoded: &str) -> Result<Self> {
        Self::parse(&STANDARD.decode(encoded)?)
    }
}

fn valid_component(s: &str) -> bool {
    !s.is_empty()
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || r#"<>:"/|?*"#.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn settings_round_trip_and_reject_unsafe_paths() {
        let mut data = json!({"account":"test-agent","address":"192.0.2.10","portable":r"C:\Test Player","share":r"\\server\media","drive":"Z","remember":false,"startup":true});
        let s = Settings::parse(data.to_string().as_bytes()).unwrap();
        assert_eq!(s, Settings::decode(&s.encode().unwrap()).unwrap());
        for (field, value) in [
            ("account", r"domain\admin"),
            ("address", "0.0.0.0"),
            ("portable", r"C:\a\..\b"),
            ("portable", r"\\host\share"),
            ("share", r"\\server\share\..\folder"),
            ("share", r"\\server\share\\child"),
            ("share", r"\\server\share\folder."),
            ("share", r"\\server@443\share"),
            ("share", r"\\server"),
            ("share", r"\\?\UNC\server\share"),
            ("drive", "ZZ"),
            ("password", "synthetic"),
        ] {
            let mut invalid = data.clone();
            invalid[field] = json!(value);
            assert!(Settings::parse(invalid.to_string().as_bytes()).is_err());
        }
        data["share"] = json!(r"\\server\media\Music Library\FLAC");
        let nested = Settings::parse(data.to_string().as_bytes()).unwrap();
        assert_eq!(nested.share, r"\\server\media\Music Library\FLAC");
        data["share"] = json!("");
        assert!(Settings::parse(data.to_string().as_bytes()).is_ok());
    }
}
