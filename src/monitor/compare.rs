use super::{Sample, Summary};
use crate::stage::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    index: usize,
    elapsed_ms: u64,
    sample: Sample,
}

struct Run {
    elapsed: Vec<u64>,
    baseline: bool,
    metrics: Value,
}

fn read(path: &Path) -> Result<Run> {
    let mut data = String::new();
    std::fs::File::open(path)?
        .take(8 * 1024 * 1024 + 1)
        .read_to_string(&mut data)?;
    if data.len() > 8 * 1024 * 1024 {
        return Err("monitor report too large".into());
    }
    parse(&data)
}

fn parse(data: &str) -> Result<Run> {
    let mut lines = data.lines();
    let end: Value = serde_json::from_str(lines.next_back().ok_or("missing monitor summary")?)?;
    let mut summary = Summary::default();
    let mut elapsed = Vec::new();
    let mut first = None;
    let mut last = [0u64; 5];
    let mut mode = None;
    for (index, line) in lines.enumerate() {
        let row: Row = serde_json::from_str(line)?;
        if index >= 10000
            || row.index != index
            || elapsed.last().is_some_and(|&prev| prev >= row.elapsed_ms)
        {
            return Err("invalid monitor sequence".into());
        }
        elapsed.push(row.elapsed_ms);
        summary.record(Some(&row.sample));
        let Sample::Running {
            private_bytes,
            working_set_bytes,
            handles,
            threads,
            cpu_ms,
            baseline,
            api_ms,
            ..
        } = row.sample
        else {
            return Err("player stopped during monitoring".into());
        };
        if mode.replace(baseline).is_some_and(|prev| prev != baseline)
            || baseline == api_ms.is_some()
            || cpu_ms < last[4]
        {
            return Err("inconsistent monitor samples".into());
        }
        last = [
            private_bytes,
            working_set_bytes,
            handles.into(),
            threads.into(),
            cpu_ms,
        ];
        first.get_or_insert(last);
    }
    summary.latencies.sort_unstable();
    if elapsed.len() < 2 || !summary.healthy() || end != summary.report(elapsed.len()) {
        return Err("need a complete healthy monitor report with at least two samples".into());
    }
    let first = first.unwrap();
    let mut metrics = json!({"peak_private_bytes":summary.peak_private_bytes,"peak_working_set_bytes":summary.peak_working_set_bytes,"peak_handles":summary.peak_handles,"peak_threads":summary.peak_threads,"api_p50_ms":summary.percentile(50),"api_p95_ms":summary.percentile(95)});
    for (i, key) in [
        "private_bytes",
        "working_set_bytes",
        "handles",
        "threads",
        "cpu_ms",
    ]
    .iter()
    .enumerate()
    {
        metrics[format!("{key}_change")] =
            json!(i64::try_from(last[i])? - i64::try_from(first[i])?);
    }
    Ok(Run {
        elapsed,
        baseline: mode.unwrap(),
        metrics,
    })
}

fn compare(reference: Run, candidate: Run) -> Result<Value> {
    if reference.elapsed.len() != candidate.elapsed.len()
        || reference
            .elapsed
            .iter()
            .zip(&candidate.elapsed)
            .any(|(&a, &b)| a.abs_diff(b) > 100.max(a.max(b) / 100))
    {
        return Err("use matching sample counts and schedules".into());
    }
    let mut delta = json!({});
    for (key, value) in reference.metrics.as_object().unwrap() {
        delta[key] = match (value.as_i64(), candidate.metrics[key].as_i64()) {
            (Some(a), Some(b)) => json!(b.checked_sub(a).ok_or("metric difference overflow")?),
            _ => Value::Null,
        };
    }
    Ok(
        json!({"samples":reference.elapsed.len(),"reference_ms":reference.elapsed.last(),"candidate_ms":candidate.elapsed.last(),"reference_baseline":reference.baseline,"candidate_baseline":candidate.baseline,"reference":reference.metrics,"candidate":candidate.metrics,"candidate_minus_reference":delta}),
    )
}

pub fn run(reference: &Path, candidate: &Path) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&compare(read(reference)?, read(candidate)?)?)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn report(baseline: bool, final_bytes: u64) -> String {
        let mut summary = Summary::default();
        let mut out = String::new();
        for index in 0..2 {
            let sample = Sample::Running {
                pid: 42,
                started_ms: 11,
                private_bytes: if index == 0 { 100 } else { final_bytes },
                working_set_bytes: 45,
                handles: 20,
                threads: 5,
                cpu_ms: index + 2,
                connections: 1,
                api_ms: (!baseline).then_some(10),
                baseline,
            };
            summary.record(Some(&sample));
            out.push_str(&format!(
                "{}\n",
                json!({"index":index,"elapsed_ms":index*1000,"sample":sample})
            ));
        }
        out + &summary.report(2).to_string()
    }
    #[test]
    fn compares_growth_without_assuming_baseline_latency() {
        let a = report(true, 120);
        let b = report(false, 90);
        let v = compare(parse(&a).unwrap(), parse(&b).unwrap()).unwrap();
        assert_eq!(v["candidate_minus_reference"]["private_bytes_change"], -30);
        assert!(v["candidate_minus_reference"]["api_p95_ms"].is_null());
        assert_eq!(v["candidate"]["api_p95_ms"], 10);
        assert!(
            compare(
                parse(&a).unwrap(),
                parse(&b.replace("1000", "3000")).unwrap()
            )
            .is_err()
        );
    }
    #[test]
    fn rejects_incomplete_and_unhealthy_reports() {
        let s = report(false, 110);
        for bad in [
            s.replacen("\"pid\":42", "\"pid\":43", 1),
            s.replace("\"overruns\":0", "\"overruns\":1"),
            s.replace("\"index\":1", "\"index\":0"),
            s.lines().next().unwrap().into(),
            s.replace("\"samples\":2", "\"samples\":4"),
        ] {
            assert!(parse(&bad).is_err());
        }
    }
}
