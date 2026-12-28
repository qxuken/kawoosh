use anyhow::Result;
use std::{env, path::PathBuf};

use crate::{
    app,
    catalog::Kind,
    process::{cargo, run},
};

pub fn lint(fix: bool) -> Result<()> {
    Kind::Tools.verify(None)?;
    Kind::Grammars.verify(None)?;
    let mut fmt = cargo();
    fmt.args(["fmt", "--all"]);
    if !fix {
        fmt.arg("--check");
    }
    run(&mut fmt)
}

pub fn verify(fix: bool) -> Result<()> {
    lint(fix)?;
    run(cargo().args([
        "clippy",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]))?;

    // Path completion tests list each ancestor. Avoid the crowded Windows Temp directory.
    let mut parent = env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    if cfg!(windows)
        && let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from)
        && parent == local.join("Temp")
    {
        parent = local;
    }
    let dir = tempfile::Builder::new()
        .prefix("kw-verify.")
        .tempdir_in(std::path::absolute(parent)?)?;
    let mut tests = cargo();
    for key in ["TMPDIR", "TMP", "TEMP"] {
        tests.env(key, dir.path());
    }
    if which::which("cargo-nextest").is_ok() {
        tests.args(["nextest", "run"]);
        if env::var_os("NEXTEST_TEST_THREADS").is_none()
            && std::thread::available_parallelism()?.get() > 6
        {
            tests.env("NEXTEST_TEST_THREADS", "6");
        }
    } else {
        tests.arg("test");
    }
    run(tests.args(["--workspace", "--no-fail-fast"]))?;
    println!("== verified");
    Ok(())
}

// These are literal Cargo filters, never shell input.
pub fn ci() -> Result<()> {
    run(cargo().args(["check", "--locked", "--workspace", "--all-targets"]))?;
    let test = |args: &str| {
        println!("== cargo test --locked {args}");
        run(cargo()
            .args(["test", "--locked"])
            .args(args.split_ascii_whitespace()))
    };
    test("-p xtask")?;
    test("-p text-buffer -p kawoosh-doc --lib")?;
    test("-p kawoosh-editor --test modal --test multi")?;
    test("-p kawoosh-editor --lib motions::tests::")?;
    test("-p kawoosh-systems --lib -- ts::tests:: checked_runs_compare a_checked_host_patch")?;
    test("-p kawoosh --lib --test disk --test domains -- checktime_ a_mapped_save")?;
    test("-p kawoosh --test hex")?;
    test(
        "-p kawoosh --test sqlite -- a_grid_edit_cannot_replace a_refresh_between_a_sorted_write a_trigger_cannot_silently_replace",
    )?;
    test("-p kawoosh --test completion --test completion_popup --test frame_allocations")?;
    test(
        "-p kawoosh --test lsp -- --test-threads=1 code_action diagnostics_definition_hover_and_completion",
    )?;
    test(
        "-p kawoosh --lib --test links --test terminal --test jumps --test picker --test commands_io --test whichkey --  private_link_ esc_ remote_paste_ short_heading_jump command_search_falls_back  bracketed_diagnostic cancelling_after_pipe_eof gated_visual_and_unavailable",
    )?;
    if cfg!(windows) {
        #[cfg(windows)]
        crate::release::windows::smoke_debug()?;
        test("-p kawoosh-term --lib -- windows_shell_reports writer::")?;
        let host = tempfile::tempdir()?;
        app::console_host(host.path())?;
        let path = env::join_paths(
            std::iter::once(host.path().to_owned())
                .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default())),
        )?;
        for args in [
            "-p kawoosh --test mise input_before_a_project_environment_arrives",
            "-p kawoosh --test terminal nushell_cd -- --ignored",
        ] {
            run(cargo()
                .args(["test", "--locked"])
                .args(args.split_ascii_whitespace())
                .env("PATH", &path))?;
        }
    } else {
        test(
            "-p kawoosh-systems --lib cancelling_a_command_as_it_starts_a_child_closes_its_pipes",
        )?;
        test("-p kawoosh-systems --lib a_shell_is_asked_for_its_path")?;
        test(
            "-p kawoosh-term --lib -- a_shell_waiting_for_its_only_child a_background_child_without_terminal_input",
        )?;
        test(
            "-p kawoosh --test compile --test domains --  two_commands_run_side_by_side bracketed_first_diagnostic a_refused_master_reports_its_last_line  a_host_with_no_sftp_or_base64_still_connects a_hosts_path_completes_off_the_ui_thread",
        )?;
        if cfg!(target_os = "macos") {
            test("-p kawoosh-term --lib a_fast_child_leaves_its_output_for_the_reader")?;
        }
    }
    Ok(())
}
