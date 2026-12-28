use crate::{desktop, monitor::Sample, stage::Result};
use serde_json::json;
use std::{
    io::{self, Write},
    time::Instant,
};

fn identity(sample: &Sample) -> Result<(u32, u64)> {
    match sample {
        Sample::Running {
            pid,
            started_ms,
            api_ms: Some(_),
            ..
        }
        | Sample::Running {
            pid,
            started_ms,
            baseline: true,
            ..
        } => Ok((*pid, *started_ms)),
        _ => Err("expected a running player with a healthy plugin API".into()),
    }
}

fn exercise(
    count: usize,
    mut metrics: impl FnMut() -> Result<Sample>,
    mut restart: impl FnMut() -> Result<()>,
    mut output: impl Write,
) -> Result<()> {
    if !(1..=100).contains(&count) {
        return Err("expected 1..100 cycles".into());
    }
    let initial = metrics()?;
    let mut previous = identity(&initial)?;
    writeln!(output, "{}", json!({"cycle":0,"sample":initial}))?;
    output.flush()?;
    for cycle in 1..=count {
        let start = Instant::now();
        restart()?;
        let sample = metrics()?;
        let current = identity(&sample)?;
        if previous == current {
            return Err("player identity unchanged after restart".into());
        }
        previous = current;
        writeln!(
            output,
            "{}",
            json!({"cycle":cycle,"elapsed_ms":start.elapsed().as_millis(),"sample":sample})
        )?;
        output.flush()?;
    }
    Ok(())
}

pub fn run(destination: &str, count: usize) -> Result<()> {
    exercise(
        count,
        || desktop::metrics(destination),
        || desktop::restart(destination),
        io::stdout().lock(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(started_ms: u64) -> Result<Sample> {
        Ok(Sample::Running {
            pid: 1,
            started_ms,
            private_bytes: 1,
            working_set_bytes: 2,
            handles: 3,
            threads: 4,
            cpu_ms: 5,
            connections: 1,
            api_ms: Some(1),
            baseline: false,
        })
    }
    #[test]
    fn requires_healthy_baseline_and_new_process_for_each_cycle() {
        let mut restarts = 0;
        for count in [0, 101] {
            assert!(exercise(count, || panic!(), || panic!(), io::sink()).is_err());
        }
        assert!(exercise(1, || Ok(Sample::Stopped {}), || panic!(), io::sink()).is_err());
        assert!(
            exercise(
                2,
                || sample(1),
                || {
                    restarts += 1;
                    Ok(())
                },
                io::sink()
            )
            .is_err()
        );
        assert_eq!(restarts, 1);
        let mut output = vec![];
        let mut n = 0;
        exercise(
            20,
            || {
                n += 1;
                sample(n)
            },
            || Ok(()),
            &mut output,
        )
        .unwrap();
        assert_eq!(String::from_utf8(output).unwrap().lines().count(), 21);
    }
}
