pub mod compare;
use crate::{desktop, stage::Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    ffi::OsString,
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "lowercase", deny_unknown_fields)]
pub enum Sample {
    Stopped {},
    Running {
        pid: u32,
        started_ms: u64,
        private_bytes: u64,
        working_set_bytes: u64,
        handles: u32,
        threads: u32,
        cpu_ms: u64,
        connections: u32,
        api_ms: Option<u64>,
        #[serde(default)]
        baseline: bool,
    },
}

#[derive(Default, Serialize)]
struct Summary {
    unavailable: usize,
    stopped: usize,
    process_changes: usize,
    api_failures: usize,
    overruns: usize,
    peak_private_bytes: Option<u64>,
    peak_working_set_bytes: Option<u64>,
    peak_handles: Option<u32>,
    peak_threads: Option<u32>,
    #[serde(skip)]
    process: Option<(u32, u64)>,
    #[serde(skip)]
    latencies: Vec<u64>,
}

impl Summary {
    fn report(&self, count: usize) -> serde_json::Value {
        json!({"summary":self,"samples":count,"api_p50_ms":self.percentile(50),"api_p95_ms":self.percentile(95)})
    }
    fn record(&mut self, sample: Option<&Sample>) {
        match sample {
            None => self.unavailable += 1,
            Some(Sample::Stopped {}) => self.stopped += 1,
            Some(Sample::Running {
                pid,
                started_ms,
                private_bytes,
                working_set_bytes,
                handles,
                threads,
                api_ms,
                baseline,
                ..
            }) => {
                let id = (*pid, *started_ms);
                if self.process.replace(id).is_some_and(|last| last != id) {
                    self.process_changes += 1;
                }
                self.peak_private_bytes = self.peak_private_bytes.max(Some(*private_bytes));
                self.peak_working_set_bytes =
                    self.peak_working_set_bytes.max(Some(*working_set_bytes));
                self.peak_handles = self.peak_handles.max(Some(*handles));
                self.peak_threads = self.peak_threads.max(Some(*threads));
                if let Some(ms) = api_ms {
                    self.latencies.push(*ms)
                } else if !baseline {
                    self.api_failures += 1
                }
            }
        }
    }
    fn healthy(&self) -> bool {
        self.unavailable + self.stopped + self.process_changes + self.api_failures + self.overruns
            == 0
    }
    fn percentile(&self, p: usize) -> Option<u64> {
        self.latencies
            .get((self.latencies.len() * p).div_ceil(100).checked_sub(1)?)
            .copied()
    }
}

fn schedule(args: &[OsString]) -> Result<(usize, Duration)> {
    let parse = |index: usize, default: usize, max: usize| match args.get(index) {
        None => Some(default),
        Some(s) => s.to_str()?.parse().ok().filter(|n| (1..=max).contains(n)),
    };
    match (args.len(), parse(0, 1, 10000), parse(1, 300, 3600)) {
        (0..=2, Some(n), Some(seconds)) => Ok((n, Duration::from_secs(seconds as u64))),
        _ => Err("expected 1..10000 samples and 1..3600 seconds".into()),
    }
}

pub fn run(destination: &str, args: &[OsString]) -> Result<()> {
    let (count, interval) = schedule(args)?;
    crate::client::Role::Desktop.resolve(destination)?;
    let mut summary = Summary::default();
    let start = Instant::now();
    let mut out = io::stdout().lock();
    let mut next = start;
    for index in 0..count {
        thread::sleep(next.saturating_duration_since(Instant::now()));
        let elapsed = start.elapsed().as_millis();
        let sample = desktop::metrics(destination).ok();
        summary.record(sample.as_ref());
        writeln!(
            out,
            "{}",
            json!({"index":index,"elapsed_ms":elapsed,"sample":sample})
        )?;
        out.flush()?;
        if index + 1 < count {
            next += interval;
            if Instant::now() > next {
                summary.overruns += 1;
                next = Instant::now() + interval;
            }
        }
    }
    summary.latencies.sort_unstable();
    writeln!(out, "{}", summary.report(count))?;
    if !summary.healthy() {
        return Err("monitor detected incomplete or unhealthy samples".into());
    }
    Ok(())
}

async fn response(stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = stream;
    stream.write_all(b"GET /api/v6/capabilities HTTP/1.1\r\nHost: 127.0.0.1:3000\r\nConnection: close\r\n\r\n").await?;
    let mut header = [0u8; 8192];
    let mut used = 0;
    loop {
        let read = stream.read(&mut header[used..]).await?;
        if read == 0 {
            return Err("incomplete or oversized response".into());
        }
        used += read;
        let bytes = &header[..used];
        if bytes.windows(4).any(|s| s == b"\r\n\r\n") {
            if bytes.starts_with(b"HTTP/1.1 200 ") || bytes.starts_with(b"HTTP/1.0 200 ") {
                return Ok(());
            }
            return Err("unhealthy capabilities response".into());
        }
    }
}

async fn legacy_response(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let mut stream = stream;
    stream.write_all(b"{\"context\":\"protocol\",\"data\":{\"protocol_version\":4,\"no_broadcast\":true,\"client_id\":\"mbrc-runner\"}}\r\n").await?;
    let mut line = String::new();
    BufReader::new(stream.take(8192))
        .read_line(&mut line)
        .await?;
    let message: serde_json::Value = serde_json::from_str(&line)?;
    if !line.ends_with('\n')
        || message["context"] != "protocol"
        || message["data"].as_u64().unwrap_or(0) < 4
    {
        return Err("unexpected protocol reply".into());
    }
    Ok(())
}

pub fn probe(raw: &str, mode: &str) -> Result<String> {
    let mut data: serde_json::Value = serde_json::from_str(raw)?;
    let owned = data.as_object_mut().and_then(|o| o.remove("api_owned"));
    let mut sample: Sample = serde_json::from_value(data)?;
    if let Sample::Running {
        api_ms, baseline, ..
    } = &mut sample
    {
        *baseline = mode == "baseline";
        if *baseline && owned != Some(json!(false)) {
            return Err("unexpected baseline listener".into());
        }
        *api_ms = None;
        if owned == Some(json!(true)) {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let start = Instant::now();
            let ok = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), async {
                    let stream =
                        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, 3000))
                            .await?;
                    if mode == "legacy" {
                        legacy_response(stream).await
                    } else {
                        response(stream).await
                    }
                })
                .await
            });
            if matches!(ok, Ok(Ok(()))) {
                *api_ms = Some(start.elapsed().as_millis() as u64);
            }
        }
    }
    Ok(serde_json::to_string(&sample)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn bounded_capabilities_probe() {
        use tokio::io::AsyncWriteExt;
        for (raw, healthy) in [
            ("HTTP/1.1 200 OK\r\n\r\n", true),
            ("HTTP/1.1 302 Found\r\n\r\n", false),
            ("HTTP/1.1 2000 Bad\r\n\r\n", false),
            ("HTTP/1.1 200 OK\r\n", false),
        ] {
            let (stream, mut peer) = tokio::io::duplex(512);
            peer.write_all(raw.as_bytes()).await.unwrap();
            peer.shutdown().await.unwrap();
            assert_eq!(response(stream).await.is_ok(), healthy);
        }
        let (stream, _peer) = tokio::io::duplex(512);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), response(stream))
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn legacy_handshake_checks_protocol() {
        use tokio::io::AsyncWriteExt;
        for (line, success) in [
            (r#"{"context":"protocol","data":4}"#, true),
            (r#"{"context":"protocol","data":2}"#, false),
            (r#"{"context":"other","data":4}"#, false),
        ] {
            let (stream, mut peer) = tokio::io::duplex(512);
            peer.write_all(format!("{line}\r\n").as_bytes())
                .await
                .unwrap();
            assert_eq!(legacy_response(stream).await.is_ok(), success);
        }
    }

    #[test]
    fn baseline_needs_no_api_but_rejects_an_active_listener() {
        let raw = r#"{"state":"running","pid":34,"started_ms":1,"private_bytes":1,"working_set_bytes":1,"handles":1,"threads":1,"cpu_ms":1,"connections":0,"api_owned":false}"#;
        let mut summary = Summary::default();
        summary.record(Some(
            &serde_json::from_str(&probe(raw, "baseline").unwrap()).unwrap(),
        ));
        assert!(summary.healthy());
        assert!(probe(&raw.replace("false", "true"), "baseline").is_err());
    }

    #[test]
    fn stopped_requires_no_probe() {
        assert_eq!(
            probe(r#"{"state":"stopped"}"#, "api").unwrap(),
            r#"{"state":"stopped"}"#
        );
    }
    #[test]
    fn bounds_monitoring() {
        assert_eq!(schedule(&[]).unwrap().0, 1);
        for args in [
            vec!["0"],
            vec!["10001"],
            vec!["97", "3601"],
            vec!["1", "0"],
            vec!["1", "2", "3"],
        ] {
            assert!(schedule(&args.into_iter().map(Into::into).collect::<Vec<_>>()).is_err());
        }
    }
    #[test]
    fn tracks_pid_reuse_across_missing_samples() {
        let mut s = Summary::default();
        assert_eq!(s.percentile(95), None);
        let running = |started_ms, api_ms| Sample::Running {
            pid: 1,
            started_ms,
            private_bytes: 90,
            working_set_bytes: 80,
            handles: 45,
            threads: 5,
            cpu_ms: 22,
            connections: 2,
            api_ms,
            baseline: false,
        };
        for ms in 1..=20 {
            s.record(Some(&running(1, Some(ms))))
        }
        assert!(s.healthy());
        assert_eq!(s.percentile(95), Some(19));
        assert_eq!(s.percentile(50), Some(10));
        s.record(None);
        s.record(Some(&Sample::Stopped {}));
        s.record(Some(&running(2, None)));
        assert_eq!(
            (s.stopped, s.process_changes, s.api_failures, s.unavailable),
            (1, 1, 1, 1)
        );
        assert_eq!(s.peak_private_bytes, Some(90));
        assert!(!s.healthy());
    }
    #[test]
    fn rejects_unexpected_details() {
        assert!(serde_json::from_str::<Sample>(r#"{"state":"stopped","path":"private"}"#).is_err());
    }
}
