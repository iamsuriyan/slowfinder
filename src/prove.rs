//! Times two commands against each other.

use std::process::{Command, Stdio};
use std::time::Instant;

pub fn run(args: &[String]) -> Result<(), String> {
    let (runs, commands) = crate::target::take_option(args, "--runs");
    let runs = match runs {
        Some(n) => n.parse().ok().filter(|n| *n >= 3).ok_or("--runs needs a number, 3 or more")?,
        None => 7usize,
    };
    let [before, after] = &commands[..] else {
        return Err("prove needs two quoted commands: before and after".into());
    };

    // One untimed run each, to warm up and to compare the output.
    let same = time(before)?.1 == time(after)?.1;
    let (mut old, mut new) = (Vec::new(), Vec::new());
    // Alternate, so slow drift (heat, other programs) hits both equally.
    for _ in 0..runs {
        old.push(time(before)?.0);
        new.push(time(after)?.0);
    }
    old.sort_by(f64::total_cmp);
    new.sort_by(f64::total_cmp);

    let line = |name: &str, t: &[f64]| {
        println!("{name}: {:.1} ms  (range {:.1} to {:.1})", median(t), t[0], t[t.len() - 1]);
    };
    println!("--- slowfinder prove: {runs} runs each, whole program ---");
    line("before", &old);
    line("after ", &new);
    println!("{}", verdict(&old, &new));
    crate::json::save_result(vec![
        ("before", old[..].into()),
        ("after", new[..].into()),
        ("verdict", verdict(&old, &new).into()),
        ("same_output", same.into()),
    ]);
    if !same {
        println!("WARNING: the two versions printed different output. The fix may have changed results.");
    }
    Ok(())
}

fn median(sorted: &[f64]) -> f64 {
    sorted[sorted.len() / 2]
}

fn verdict(old: &[f64], new: &[f64]) -> String {
    let ratio = median(old) / median(new);
    if new[new.len() - 1] < old[0] {
        format!("PROVEN: {ratio:.2}x faster. Every 'after' run beat every 'before' run.")
    } else if new[0] > old[old.len() - 1] {
        format!("SLOWER: the change made it {:.2}x slower.", 1.0 / ratio)
    } else {
        "NOT PROVEN: the timings overlap, so any difference could be noise.".into()
    }
}

fn time(command: &str) -> Result<(f64, Vec<u8>), String> {
    let start = Instant::now();
    let out = Command::new("sh")
        .args(["-c", command])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("Could not run `{command}`: {e}"))?;
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    if !out.status.success() {
        return Err(format!("`{command}` failed ({})", out.status));
    }
    Ok((ms, out.stdout))
}

#[cfg(test)]
mod tests {
    use super::verdict;

    #[test]
    fn only_claims_a_win_when_ranges_do_not_overlap() {
        assert!(verdict(&[10.0, 11.0, 12.0], &[4.0, 5.0, 6.0]).starts_with("PROVEN: 2.20x"));
        assert!(verdict(&[10.0, 11.0, 12.0], &[9.0, 10.0, 10.5]).starts_with("NOT PROVEN"));
        assert!(verdict(&[4.0, 5.0, 6.0], &[10.0, 11.0, 12.0]).starts_with("SLOWER"));
    }
}
