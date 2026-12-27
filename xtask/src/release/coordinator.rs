//! Dispatch once. Retry reads if the run isn't visible yet, and dispatch
//! again only when GitHub confirms that a hosted runner never started.
use crate::process::read;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{env, fs::OpenOptions, io::Write, process::Command, thread, time::Duration};

const ATTEMPTS: usize = 6;

fn api(path: &str) -> Result<Value> {
    let mut gh = Command::new("gh");
    gh.arg("api")
        .arg(format!("repos/{}/{path}", env::var("GITHUB_REPOSITORY")?));
    if path.ends_with("/dispatches") {
        gh.args([
            "-H",
            "X-GitHub-Api-Version: 2026-03-10",
            "-f",
            &format!("ref={}", env::var("GITHUB_REF_NAME")?),
            "-F",
            "inputs[mac_only]=true",
        ]);
    }
    Ok(serde_json::from_str(&read(&mut gh)?)?)
}

fn output(id: u64) -> Result<()> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(env::var_os("GITHUB_OUTPUT").context("missing GITHUB_OUTPUT")?)?;
    writeln!(file, "run_id={id}")?;
    Ok(())
}

fn dispatch(get: &mut impl FnMut(&str) -> Result<Value>) -> Result<u64> {
    let response = get("actions/workflows/release.yml/dispatches")?;
    let id = response["workflow_run_id"]
        .as_u64()
        .filter(|id| *id > 0)
        .context("missing workflow run ID")?;
    println!(
        "Mac build: {}/{}/actions/runs/{id}",
        env::var("GITHUB_SERVER_URL").unwrap_or_default(),
        env::var("GITHUB_REPOSITORY").unwrap_or_default()
    );
    Ok(id)
}

pub fn start() -> Result<()> {
    output(dispatch(&mut api)?)
}

pub fn join(id: u64) -> Result<()> {
    output(wait_for(id, &env::var("GITHUB_SHA")?, api, |secs| {
        thread::sleep(Duration::from_secs(secs))
    })?)
}

fn wait_for(
    mut id: u64,
    sha: &str,
    mut get: impl FnMut(&str) -> Result<Value>,
    mut sleep: impl FnMut(u64),
) -> Result<u64> {
    for attempt in 1..=ATTEMPTS {
        let path = format!("actions/runs/{id}");
        let run = loop {
            let mut result = get(&path);
            for delay in [2, 4, 8] {
                if result.is_ok() {
                    break;
                }
                sleep(delay);
                result = get(&path);
            }
            let run = result?;
            ensure!(
                run["head_sha"] == sha,
                "The release ref moved. Refusing to mix commits."
            );
            if run["status"] == "completed" {
                break run;
            }
            sleep(30);
        };
        match run["conclusion"].as_str() {
            Some("success") => return Ok(id),
            Some("cancelled" | "failure") if missed(&get(&format!("{path}/jobs"))?, &mut get)? => {}
            result => bail!("Mac run {id} ended with {result:?}"),
        }
        ensure!(
            attempt < ATTEMPTS,
            "GitHub could not allocate a Mac after {ATTEMPTS} attempts, last run {id}"
        );
        println!(
            "::warning::No Mac allocated for {id}. Starting attempt {} of {ATTEMPTS}.",
            attempt + 1
        );
        id = dispatch(&mut get)?;
    }
    unreachable!()
}

fn missed(jobs: &Value, get: &mut impl FnMut(&str) -> Result<Value>) -> Result<bool> {
    let mut mac = jobs["jobs"]
        .as_array()
        .context("missing jobs")?
        .iter()
        .filter(|j| j["name"] == "macos");
    let Some(job) = mac.next() else {
        return Ok(false);
    };
    if mac.next().is_some()
        || job["conclusion"] != "cancelled"
        || job["runner_id"] != 0
        || !job["steps"].as_array().is_some_and(Vec::is_empty)
    {
        return Ok(false);
    }
    let job = job["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .context("missing job id")?;
    let annotations = get(&format!("check-runs/{job}/annotations"))?;
    Ok(annotations
        .as_array()
        .context("missing annotations")?
        .iter()
        .any(|a| {
            a["message"]
                .as_str()
                .is_some_and(|m| m.contains("job was not acquired by Runner of type hosted"))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retry_only_missed_allocations() {
        for (scenario, misses, calls, result) in [
            ("immediate", 0, 1, Some(1)),
            ("repeated", 3, 4, Some(4)),
            ("last", 5, 6, Some(6)),
            ("exhausted", 6, 6, None),
            ("cancelled", 1, 1, None),
            ("assigned", 1, 1, None),
            ("started", 1, 1, None),
            ("moved", 0, 1, None),
            ("signing", 1, 1, None),
        ] {
            let mut dispatched = 0;
            let mut github = |path: &str| -> Result<Value> {
                if path == "actions/workflows/release.yml/dispatches" {
                    dispatched += 1;
                    Ok(json!({"workflow_run_id":dispatched}))
                } else if path == "check-runs/42/annotations" {
                    let message = if scenario == "cancelled" {
                        "The run was canceled."
                    } else {
                        "The job was not acquired by Runner of type hosted even after multiple attempts"
                    };
                    Ok(json!([{"message":message}]))
                } else if path == format!("actions/runs/{dispatched}/jobs") {
                    let mut job = json!({"name":"macos","conclusion":"cancelled","runner_id":0,"steps":[],"id":42});
                    match scenario {
                        "assigned" => job["runner_id"] = 123.into(),
                        "started" => job["steps"] = json!([{"name":"Build"}]),
                        "signing" => job["conclusion"] = "failure".into(),
                        _ => (),
                    }
                    Ok(json!({"jobs":[job]}))
                } else {
                    assert_eq!(path, format!("actions/runs/{dispatched}"));
                    let sha = if scenario == "moved" { "def" } else { "abc" };
                    let result = if dispatched > misses {
                        "success"
                    } else if scenario == "cancelled" {
                        "cancelled"
                    } else {
                        "failure"
                    };
                    Ok(json!({"head_sha":sha,"status":"completed","conclusion":result}))
                }
            };
            let id = dispatch(&mut github).unwrap();
            assert_eq!(
                wait_for(id, "abc", github, |_| {}).ok(),
                result,
                "{scenario}"
            );
            assert_eq!(dispatched, calls, "{scenario}");
        }
    }

    #[test]
    fn read_retries_never_dispatch() {
        let mut reads = 0;
        let mut sleeps = vec![];
        let id = wait_for(
            3,
            "abc",
            |path| {
                assert_eq!(path, "actions/runs/3");
                reads += 1;
                match reads {
                    1 => bail!("not visible yet"),
                    2 => Ok(json!({"head_sha":"abc","status":"queued"})),
                    _ => Ok(json!({"head_sha":"abc","status":"completed","conclusion":"success"})),
                }
            },
            |delay| sleeps.push(delay),
        )
        .unwrap();
        assert_eq!(id, 3);
        assert_eq!(sleeps, [2, 30]);
    }
}
