use crate::{
    desktop, quic,
    stage::{self, Result},
    transport,
};
use std::{
    env, fs,
    io::{self, Write},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Build,
    Desktop,
}

pub struct Endpoint {
    pub addr: SocketAddr,
    pub identity: PathBuf,
}

fn directory() -> Result<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").ok_or("Set HOME to use saved client settings")?);
    if !home.is_absolute() {
        return Err("Expected an absolute home directory".into());
    }
    Ok(home.join(".config/mbrc-runner"))
}

fn address(url: &str) -> Result<SocketAddr> {
    let addr: SocketAddr = url
        .strip_prefix("quic://")
        .ok_or("expected quic://ip:port")?
        .parse()?;
    if addr.port() == 0 || addr.ip().is_unspecified() || addr.ip().is_multicast() {
        return Err("Expected a specific address and nonzero port".into());
    }
    Ok(addr)
}

impl Role {
    fn alias(self) -> &'static str {
        match self {
            Self::Build => "@build",
            Self::Desktop => "@desktop",
        }
    }
    fn file(self) -> &'static str {
        match self {
            Self::Build => "quic.env",
            Self::Desktop => "desktop.env",
        }
    }
    fn variable(self) -> &'static str {
        match self {
            Self::Build => "MBRC_QUIC_IDENTITY",
            Self::Desktop => "MBRC_DESKTOP_IDENTITY",
        }
    }
    fn destination(self) -> &'static str {
        match self {
            Self::Build => "MBRC_DESTINATION",
            Self::Desktop => "MBRC_DESKTOP_DESTINATION",
        }
    }

    fn parse(self, root: &Path, data: &str) -> Result<Endpoint> {
        let mut name = None;
        let mut addr = None;
        for line in data.lines().filter(|s| !s.trim().is_empty()) {
            let (key, value) = line
                .strip_prefix("export ")
                .and_then(|s| s.split_once('='))
                .ok_or("Unsupported settings line")?;
            let value = value
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .ok_or("Expected quoted value")?;
            if key == self.variable() && name.is_none() {
                let folder = value
                    .strip_prefix("$HOME/.config/mbrc-runner/")
                    .ok_or("Expected private identity folder under ~/.config/mbrc-runner")?;
                if folder.is_empty()
                    || !folder
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                {
                    return Err("Invalid local identity folder".into());
                }
                name = Some(root.join(folder));
            } else if key == self.destination() && addr.is_none() {
                addr = Some(address(value)?);
            } else {
                return Err("Unexpected or duplicate setting".into());
            }
        }
        Ok(Endpoint {
            addr: addr.ok_or("Missing destination")?,
            identity: name.ok_or("Missing identity")?,
        })
    }

    fn saved(self, root: &Path) -> Result<Endpoint> {
        let path = root.join(self.file());
        if !path.try_exists()? {
            return Err(format!("Missing {}. Run mbrc-runner setup", self.file()).into());
        }
        stage::check(&path, false)?;
        if path.metadata()?.len() > 4096 {
            return Err("Settings too large".into());
        }
        self.parse(root, &fs::read_to_string(path)?)
    }

    pub fn resolve(self, url: &str) -> Result<Endpoint> {
        if url == self.alias() {
            return self.saved(&directory()?);
        }
        Ok(Endpoint {
            addr: address(url)?,
            identity: env::var_os(self.variable())
                .ok_or_else(|| format!("Set {} to the client identity directory", self.variable()))?
                .into(),
        })
    }

    fn configure(self, root: &Path, ip: Option<IpAddr>) -> Result<Endpoint> {
        let path = root.join(self.file());
        let existing = path.try_exists()?;
        let (folder, port) = match self {
            Self::Build => ("client", 44333),
            Self::Desktop => ("desktop", 44335),
        };
        let endpoint = if existing {
            self.saved(root)?
        } else {
            let ip = match ip {
                Some(ip) => ip,
                None => prompt("Windows VM IP address")?.parse()?,
            };
            Endpoint {
                addr: address(&format!("quic://{}", SocketAddr::new(ip, port)))?,
                identity: root.join(folder),
            }
        };
        eprintln!("{}  {}", self.alias(), endpoint.addr);
        if self == Self::Desktop && Role::Build.saved(root)?.identity == endpoint.identity {
            return Err("Use a separate desktop identity".into());
        }
        if !endpoint.identity.join("peer.der").try_exists()? {
            eprintln!(
                "Start {} pairing on Windows and compare both fingerprints.",
                self.alias()
            );
            quic::pair(&endpoint.identity, "client")?;
        }
        if !existing {
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            writeln!(
                file,
                "export {}=\"$HOME/.config/mbrc-runner/{folder}\"",
                self.variable()
            )?;
            writeln!(
                file,
                "export {}=\"quic://{}\"",
                self.destination(),
                endpoint.addr
            )?;
            file.persist_noclobber(path)?;
        }
        Ok(endpoint)
    }
}

fn prompt(question: &str) -> Result<String> {
    eprint!("{question} > ");
    io::stderr().flush()?;
    let mut line = String::new();
    if io::stdin().read_line(&mut line)? == 0 {
        return Err("Setup cancelled".into());
    }
    Ok(line.trim().into())
}

pub fn setup() -> Result<()> {
    let root = directory()?;
    let mut options = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        options.mode(0o700);
    }
    options.recursive(true).create(&root)?;
    stage::check(&root, true)?;
    let build = Role::Build.configure(&root, None)?;
    if root.join(Role::Desktop.file()).try_exists()?
        || matches!(
            prompt("Pair the optional MusicBee desktop too? [y/N]")?
                .to_ascii_lowercase()
                .as_str(),
            "y" | "yes"
        )
    {
        Role::Desktop.configure(&root, Some(build.addr.ip()))?;
    }
    doctor()
}

pub fn doctor() -> Result<()> {
    let root = directory()?;
    let mut failures = 0;
    let mut report = serde_json::json!({"client":env!("CARGO_PKG_VERSION"),"desktop":null});
    for role in [Role::Build, Role::Desktop] {
        if role == Role::Desktop && !root.join(role.file()).try_exists()? {
            continue;
        }
        let (key, result, hint) = match role {
            Role::Build => (
                "build",
                transport::probe(role.alias()).map(|v| serde_json::json!(v)),
                "Check the broker and builder tasks and UDP 44333.",
            ),
            Role::Desktop => (
                "desktop",
                desktop::status(role.alias()).map(|v| serde_json::json!(v)),
                "Open MusicBee Remote Runner > Tray diagnostics and check the listener on UDP 44335.",
            ),
        };
        report[key] = match result {
            Ok(value) => value,
            Err(error) => {
                failures += 1;
                serde_json::json!({"error":error.to_string(),"hint":hint})
            }
        };
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failures > 0 {
        return Err("Client checks incomplete".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_saved_profiles_as_data_only() {
        let root = Path::new("config");
        let text = "export MBRC_QUIC_IDENTITY=\"$HOME/.config/mbrc-runner/build-client\"\nexport MBRC_DESTINATION=\"quic://192.0.2.1:44333\"\n";
        let endpoint = Role::Build.parse(root, text).unwrap();
        assert_eq!(endpoint.identity, root.join("build-client"));
        assert_eq!(endpoint.addr.port(), 44333);
        assert!(Role::Desktop.parse(root, text).is_err());
        for bad in [
            text.repeat(2),
            text.replace("build-client", "../escape"),
            text.replace("build-client", "$(false)"),
            text.replace("44333", "0"),
            format!("{text}exit 1"),
        ] {
            assert!(Role::Build.parse(root, &bad).is_err());
        }
    }
}
