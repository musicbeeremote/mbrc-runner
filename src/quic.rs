use crate::stage::{self, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use quinn::{
    Connection, Endpoint,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{runtime::Runtime, time::timeout};
use tokio_util::io::SyncIoBridge;

const ALPN: &[u8] = b"mbrc-runner/1";
const NAME: &str = "worker.mbrc.invalid";
const UPLOAD: Duration = Duration::from_secs(300);
const HANDSHAKE: Duration = Duration::from_secs(10);

fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn init(dir: &Path, role: &str) -> Result<()> {
    let cert = create(dir, role)?;
    println!("{}", fingerprint(&cert));
    Ok(())
}

fn create(dir: &Path, role: &str) -> Result<Vec<u8>> {
    let (name, usage) = match role {
        "server" => (NAME, rcgen::ExtendedKeyUsagePurpose::ServerAuth),
        "client" => (
            "client.mbrc.invalid",
            rcgen::ExtendedKeyUsagePurpose::ClientAuth,
        ),
        _ => return Err("expected server or client".into()),
    };
    let mut params = rcgen::CertificateParams::new(vec![name.into()])?;
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::days(90);
    params.extended_key_usages = vec![usage];
    let key = rcgen::KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700).create(dir)?;
    }
    #[cfg(not(unix))]
    builder.create(dir)?;
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(dir.join("identity.key"))?
        .write_all(&key.serialize_der())?;
    fs::write(dir.join("identity.der"), cert.der())?;
    Ok(cert.der().to_vec())
}

fn pin(dir: &Path, peer: &[u8]) -> Result<()> {
    roots(peer.to_vec().into())?;
    if peer == fs::read(dir.join("identity.der"))? {
        return Err("cannot enroll self".into());
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(peer)?;
    temp.persist_noclobber(dir.join("peer.der"))?;
    Ok(())
}

pub fn enroll(dir: &Path, file: &Path, expected: &str) -> Result<()> {
    let peer = fs::read(file)?;
    if !fingerprint(&peer).eq_ignore_ascii_case(expected) {
        return Err("peer fingerprint mismatch".into());
    }
    pin(dir, &peer)
}

fn pairing_fingerprints(local: &[u8], peer: &[u8]) -> String {
    let mut hashes = [fingerprint(local), fingerprint(peer)];
    hashes.sort();
    hashes
        .map(|hash| {
            (0..64)
                .step_by(8)
                .map(|start| &hash[start..start + 8])
                .collect::<Vec<_>>()
                .join(" ")
        })
        .join("\n")
}

fn prompt(deadline: std::time::Instant) -> Result<String> {
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    if std::time::Instant::now() >= deadline {
        return Err("pairing expired, restart pair".into());
    }
    Ok(input.trim().into())
}

fn validate_role(bytes: &[u8], server: bool) -> Result<()> {
    use rustls::client::danger::ServerCertVerifier;
    let cert = CertificateDer::from(bytes.to_vec());
    let trust = Arc::new(roots(cert.clone())?);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let now = rustls::pki_types::UnixTime::now();
    if server {
        rustls::client::WebPkiServerVerifier::builder_with_provider(trust, provider)
            .build()?
            .verify_server_cert(&cert, &[], &NAME.try_into()?, &[], now)?;
    } else {
        rustls::server::WebPkiClientVerifier::builder_with_provider(trust, provider)
            .build()?
            .verify_client_cert(&cert, &[], now)?;
    }
    Ok(())
}

pub fn pair(dir: &Path, role: &str) -> Result<()> {
    if !matches!(role, "server" | "client") {
        return Err("expected server or client".into());
    }
    if dir.join("peer.der").try_exists()? {
        return Err("already paired, revoke the existing peer before replacement".into());
    }
    let local = if dir.try_exists()? {
        stage::check(dir, true)?;
        stage::check(&dir.join("identity.key"), false)?;
        stage::check(&dir.join("identity.der"), false)?;
        fs::read(dir.join("identity.der"))?
    } else {
        create(dir, role)?
    };
    validate_role(&local, role == "server")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    eprintln!("Copy this public certificate to the other machine");
    println!("{}", STANDARD.encode(&local));
    io::stdout().flush()?;
    eprintln!("Paste the other public certificate within five minutes");
    let peer = STANDARD.decode(prompt(deadline)?)?;
    validate_role(&peer, role == "client")?;
    if peer == local {
        return Err("cannot enroll self".into());
    }
    eprintln!("Compare both SHA-256 fingerprints on the two machines");
    eprintln!("{}", pairing_fingerprints(&local, &peer));
    eprintln!("Type trust only if both lines match exactly");
    if prompt(deadline)? != "trust" {
        return Err("pairing cancelled".into());
    }
    pin(dir, &peer)?;
    eprintln!("Peer enrolled. Start or restart the listener before running check.");
    Ok(())
}

pub fn revoke(dir: &Path) -> Result<()> {
    fs::remove_file(dir.join("peer.der"))?;
    Ok(())
}

fn roots(cert: CertificateDer<'static>) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add(cert)?;
    Ok(roots)
}

struct Identity {
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    peer: CertificateDer<'static>,
}

impl Identity {
    fn load(dir: &Path) -> Result<Self> {
        stage::check(dir, true)?;
        for name in ["identity.der", "identity.key", "peer.der"] {
            stage::check(&dir.join(name), false)?;
        }
        Ok(Self {
            certs: vec![fs::read(dir.join("identity.der"))?.into()],
            key: PrivateKeyDer::Pkcs8(fs::read(dir.join("identity.key"))?.into()),
            peer: fs::read(dir.join("peer.der"))?.into(),
        })
    }
}

fn authenticate(connection: &Connection, dir: &Path) -> Result<()> {
    let chain = connection
        .peer_identity()
        .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok())
        .ok_or("missing peer certificate")?;
    if chain.len() != 1 || chain[0].as_ref() != fs::read(dir.join("peer.der"))? {
        return Err("peer not enrolled".into());
    }
    Ok(())
}

fn config(server: bool) -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config
        .max_concurrent_bidi_streams(if server { 1u8 } else { 0 }.into())
        .max_concurrent_uni_streams(if server { 0u8 } else { 1 }.into())
        .keep_alive_interval(Some(Duration::from_secs(5)));
    Arc::new(config)
}

fn runtime() -> Result<Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?)
}

fn client_endpoint(addr: SocketAddr, dir: &Path) -> Result<Endpoint> {
    let id = Identity::load(dir)?;
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_root_certificates(roots(id.peer)?)
    .with_client_auth_cert(id.certs, id.key)?;
    tls.alpn_protocols = vec![ALPN.into()];
    let mut client = quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    client.transport_config(config(false));
    let mut endpoint = Endpoint::client(
        if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        }
        .parse()?,
    )?;
    endpoint.set_default_client_config(client);
    Ok(endpoint)
}

async fn connect(endpoint: &Endpoint, addr: SocketAddr, dir: &Path) -> Result<Connection> {
    let conn = timeout(HANDSHAKE, endpoint.connect(addr, NAME)?).await??;
    authenticate(&conn, dir)?;
    Ok(conn)
}

pub fn exchange<T>(
    addr: SocketAddr,
    dir: &Path,
    operation: impl FnOnce(Box<dyn Read>, Box<dyn Write>) -> Result<T>,
) -> Result<T> {
    let rt = runtime()?;
    let _guard = rt.enter();
    let endpoint = client_endpoint(addr, dir)?;
    let conn = rt.block_on(connect(&endpoint, addr, dir))?;
    let (tx, rx) = rt.block_on(conn.open_bi())?;
    let logging = conn.clone();
    let logs = rt.spawn(async move {
        let mut stream = logging.accept_uni().await?;
        while let Some(chunk) = stream.read_chunk(16384, true).await? {
            io::stderr().write_all(&chunk.bytes)?;
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    });
    let result = operation(
        Box::new(SyncIoBridge::new(rx)),
        Box::new(io::BufWriter::with_capacity(65536, SyncIoBridge::new(tx))),
    );
    let diagnostics = rt.block_on(timeout(Duration::from_secs(5), logs));
    conn.close(0u8.into(), b"done");
    let _ = rt.block_on(timeout(Duration::from_millis(5), endpoint.wait_idle()));
    let response = result?;
    diagnostics???;
    Ok(response)
}

enum Backend {
    Worker(std::process::Command),
    Broker {
        address: SocketAddr,
        identity: PathBuf,
    },
}

async fn relay(
    address: SocketAddr,
    identity: &Path,
    input: &mut quinn::RecvStream,
    output: &mut quinn::SendStream,
    logs: &mut quinn::SendStream,
) -> Result<()> {
    let endpoint = client_endpoint(address, identity)?;
    let builder = connect(&endpoint, address, identity).await?;
    let (mut requests, mut replies) = builder.open_bi().await?;
    let upload = async {
        timeout(UPLOAD, tokio::io::copy(input, &mut requests)).await??;
        requests.finish()?;
        Ok::<_, io::Error>(())
    };
    let diagnostics = async {
        let mut stream = builder.accept_uni().await?;
        tokio::io::copy(&mut stream, logs).await
    };
    tokio::try_join!(upload, tokio::io::copy(&mut replies, output), diagnostics)?;
    Ok(())
}

async fn session(incoming: quinn::Incoming, dir: &Path, backend: &Backend) -> Result<()> {
    let conn = timeout(HANDSHAKE, incoming).await??;
    authenticate(&conn, dir)?;
    let (mut output, mut input) = timeout(HANDSHAKE, conn.accept_bi()).await??;
    authenticate(&conn, dir)?;
    let mut logs = conn.open_uni().await?;
    match backend {
        Backend::Broker { address, identity } => {
            relay(*address, identity, &mut input, &mut output, &mut logs).await?;
        }
        Backend::Worker(worker) => {
            spawn_worker(worker, input, &mut output, &mut logs).await?;
        }
    }
    logs.finish()?;
    output.finish()?;
    let _ = timeout(HANDSHAKE, async {
        tokio::join!(output.stopped(), logs.stopped())
    })
    .await;
    Ok(())
}

async fn spawn_worker(
    worker: &std::process::Command,
    mut input: quinn::RecvStream,
    output: &mut quinn::SendStream,
    logs: &mut quinn::SendStream,
) -> Result<()> {
    let mut command = tokio::process::Command::new(worker.get_program());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command
        .args(worker.get_args())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let upload = async move {
        timeout(UPLOAD, tokio::io::copy(&mut input, &mut stdin)).await??;
        drop(stdin);
        Ok::<_, io::Error>(())
    };
    let completion = async {
        tokio::select! {
            result = upload => {
                result?;
                child.wait().await
            }
            status = child.wait() => status,
        }
    };
    let (_, _, status) = tokio::try_join!(
        tokio::io::copy(&mut stdout, output),
        tokio::io::copy(&mut stderr, logs),
        completion
    )?;
    if !status.success() {
        return Err("worker request failed".into());
    }
    Ok(())
}

pub fn broker(addr: SocketAddr, dir: &Path, address: SocketAddr, identity: &Path) -> Result<()> {
    if !address.ip().is_loopback() || address.port() == 0 || address == addr {
        return Err("builder must be a distinct loopback endpoint".into());
    }
    let external = Identity::load(dir)?;
    let internal = Identity::load(identity)?;
    if external.certs == internal.certs
        || external.peer == internal.peer
        || external.certs[0] == internal.peer
        || external.peer == internal.certs[0]
    {
        return Err("broker requires independent identity pairs".into());
    }
    validate_role(&internal.certs[0], false)?;
    validate_role(&internal.peer, true)?;
    serve(
        addr,
        dir,
        Backend::Broker {
            address,
            identity: identity.to_owned(),
        },
    )
}

pub fn listen(
    addr: SocketAddr,
    dir: &Path,
    root: &Path,
    profile: Option<&Path>,
    executable: PathBuf,
) -> Result<()> {
    stage::check(root, true)?;
    if dir.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err("keep identity outside worker root".into());
    }
    let mut worker = std::process::Command::new(executable);
    worker.arg("worker").arg(root);
    if let Some(profile) = profile {
        worker.arg("--profile").arg(profile);
    }
    serve(addr, dir, Backend::Worker(worker))
}

pub fn desktop(addr: SocketAddr, dir: &Path, root: &Path, executable: PathBuf) -> Result<()> {
    stage::check(root, true)?;
    stage::check(&root.join("MusicBee.exe"), false)?;
    if !root.is_absolute() || dir.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err("use an absolute portable directory and separate identity".into());
    }
    let mut worker = std::process::Command::new(executable);
    worker.arg("desktop-worker").arg(root);
    serve(addr, dir, Backend::Worker(worker))
}

fn serve(addr: SocketAddr, dir: &Path, backend: Backend) -> Result<()> {
    if addr.ip().is_unspecified() || addr.ip().is_multicast() {
        return Err("bind to a specific unicast address".into());
    }
    let server = server_config(dir)?;
    let backend = Arc::new(backend);

    let dir = Arc::new(dir.to_owned());
    let slots = Arc::new(tokio::sync::Semaphore::new(8));
    runtime()?.block_on(async {
        let endpoint = Endpoint::server(server, addr)?;
        eprintln!("Listening on {}", endpoint.local_addr()?);
        while let Some(incoming) = endpoint.accept().await {
            let Ok(permit) = slots.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let dir = dir.clone();
            let backend = backend.clone();
            tokio::spawn(async move {
                let _permit = permit;
                if let Err(e) = session(incoming, &dir, &backend).await {
                    eprintln!("QUIC request: {e}")
                }
            });
        }
        Ok(())
    })
}

fn server_config(dir: &Path) -> Result<quinn::ServerConfig> {
    let id = Identity::load(dir)?;
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots(id.peer)?),
        Arc::new(rustls::crypto::aws_lc_rs::default_provider()),
    )
    .build()?;
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_client_cert_verifier(verifier)
    .with_single_cert(id.certs, id.key)?;
    tls.alpn_protocols = vec![ALPN.into()];
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls)?));
    server.transport_config(config(true));
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport;
    use serde_json::json;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interrupted_quic_upload_releases_store_for_retry() -> Result<()> {
        let base = tempfile::tempdir()?;
        let client = base.path().join("client");
        let server = base.path().join("server");
        let root = base.path().join("worker");
        fs::create_dir(&root)?;
        let cert = create(&client, "client")?;
        pin(&client, &create(&server, "server")?)?;
        pin(&server, &cert)?;
        let listen = Endpoint::server(server_config(&server)?, "127.0.0.1:0".parse()?)?;
        let addr = listen.local_addr()?;
        let endpoint = client_endpoint(addr, &client)?;
        let data = b"test";
        let mut request = vec![];
        transport::send(
            &mut request,
            &json!({"version":1,"target":"1".repeat(40),"tree":{"data":{"oid":"2".repeat(40),"bytes":4,"executable":false}}}),
        )?;
        request.extend(Sha256::digest(data));
        for interrupted in [true, false] {
            let accept = async {
                let conn = listen.accept().await.unwrap().await?;
                authenticate(&conn, &server)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(conn)
            };
            let (sender, receiver) = timeout(HANDSHAKE, async {
                tokio::try_join!(connect(&endpoint, addr, &client), accept)
            })
            .await??;
            let (mut tx, mut rx) = sender.open_bi().await?;
            tx.write_all(&request).await?;
            let (writer, reader) = timeout(HANDSHAKE, receiver.accept_bi()).await??;
            let store = root.clone();
            let task = tokio::task::spawn_blocking(move || {
                transport::serve(
                    &store,
                    None,
                    SyncIoBridge::new(reader),
                    SyncIoBridge::new(writer),
                )
            });
            let mut frame = [0; 10];
            timeout(HANDSHAKE, rx.read_exact(&mut frame)).await??;
            assert_eq!(&frame[4..], b"[true]");
            if interrupted {
                tx.write_all(&data[..2]).await?;
                tx.reset(1u8.into())?;
            } else {
                tx.write_all(data).await?;
                tx.finish()?;
            }
            let result = timeout(HANDSHAKE, task).await??;
            assert_eq!(result.is_err(), interrupted);
            assert_eq!(root.join("snapshots/current.json").exists(), !interrupted);
        }
        assert!(!root.join("pending.json").exists());
        Ok(())
    }
}
