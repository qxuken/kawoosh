use crate::process::{cargo, run, spawn};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::BTreeSet, fs, process::Command};

const SAMPLE: &str = include_str!("../lua-types/sample.lua");

pub fn check(keep: bool) -> Result<()> {
    let server = which::which("lua-language-server")?;
    let temp = tempfile::Builder::new()
        .prefix("kawoosh-lua-types.")
        .tempdir()?;
    let tmp = temp.path().to_owned();
    let ws = tmp.join("ws");
    if keep {
        let _ = temp.keep();
        println!("workspace: {}", ws.display());
    }
    let meta = ws.join("meta");
    fs::create_dir_all(&meta)?;
    // The independent coverage ratchet can fail after writing valid metadata.
    let _ = run(cargo().env("KAWOOSH_META_OUT", &meta).args([
        "test",
        "-p",
        "kawoosh",
        "--lib",
        "types::tests::the_api_is_typed",
        "--",
        "--exact",
        "--nocapture",
    ]));
    ensure!(
        meta.join("kawoosh.lua").is_file(),
        "the Lua meta was not written"
    );
    fs::write(ws.join("sample.lua"), SAMPLE)?;
    fs::write(
        ws.join(".luarc.json"),
        r#"{"runtime.version":"Lua 5.5","diagnostics.globals":[]}"#,
    )?;
    let out = tmp.join("check.json");
    let status = spawn(
        Command::new(server)
            .arg(format!("--check={}", ws.display()))
            .args(["--checklevel=Warning", "--check_format=json"])
            .arg(format!("--check_out_path={}", out.display()))
            .arg(format!("--logpath={}", tmp.join("log").display()))
            .arg(format!("--metapath={}", tmp.join("metapath").display())),
    )?
    .wait()?;
    // LuaLS reports diagnostics with a nonzero status.
    ensure!(out.is_file(), "LuaLS produced no diagnostics ({status})");
    compare(SAMPLE, &serde_json::from_slice(&fs::read(out)?)?)
}

fn compare(sample: &str, report: &Value) -> Result<()> {
    let mut expected = sample
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let (_, code) = line.split_once("-- expect: ")?;
            Some((i + 1, code.split_whitespace().next()?))
        })
        .collect::<BTreeSet<_>>();
    let count = expected.len();
    let mut unexpected = Vec::new();
    for (uri, diags) in report.as_object().context("invalid LuaLS report")? {
        for diag in diags.as_array().context("invalid diagnostics")? {
            let line = diag["range"]["start"]["line"]
                .as_u64()
                .context("missing line")? as usize
                + 1;
            let code = diag["code"].as_str().context("missing diagnostic code")?;
            if !uri.ends_with("/sample.lua") || !expected.remove(&(line, code)) {
                unexpected.push(format!("{uri}:{line} {code} {}", diag["message"]));
            }
        }
    }
    ensure!(
        unexpected.is_empty() && expected.is_empty(),
        "unexpected diagnostics: {unexpected:#?}\nmissing diagnostics: {expected:#?}"
    );
    println!("== checked {count} expected diagnostics");
    Ok(())
}

#[test]
fn matches_file_line_and_code() {
    let sample = "\n-- expect: bad-type";
    let diagnostic = serde_json::json!([{"range":{"start":{"line":1}},"code":"bad-type"}]);
    assert!(
        compare(
            sample,
            &serde_json::json!({"file:///sample.lua":diagnostic})
        )
        .is_ok()
    );
    assert!(compare(sample, &serde_json::json!({"file:///meta.lua":diagnostic})).is_err());
    assert!(compare(sample, &serde_json::json!({})).is_err());
}
