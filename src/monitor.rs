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
                } else {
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
    writeln!(
        out,
        "{}",
        json!({"summary":summary,"samples":count,"api_p50_ms":summary.percentile(50),"api_p95_ms":summary.percentile(95)})
    )?;
    if !summary.healthy() {
        return Err("monitor detected incomplete or unhealthy samples".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
