//! Cancellation must remain available even when output ends early.

mod drive;

use kawoosh_systems::{
    WakeHandle,
    io::{Io, IoMsg, ProcCmd, ProcSpec},
};
use std::time::{Duration, Instant};

#[test]
fn cancelling_after_pipe_eof_does_not_wait_for_the_child() {
    // Launch the interpreter directly. A launcher such as uv can keep
    // both pipes open until the interpreter itself exits.
    let (python, args) = drive::python();
    let output = kawoosh_systems::spawn::output(
        std::process::Command::new(python)
            .args(args)
            .args(["-c", "import sys; print(sys.executable)"]),
    )
    .unwrap();
    assert!(output.status.success());
    let io = Io::new(WakeHandle::new());
    let proc = io.run_command(1, ProcSpec {
        cmd: ProcCmd::Argv(vec![
            String::from_utf8(output.stdout).unwrap().trim().into(),
            "-c".into(),
            "import os,time; print('ready',flush=True); os.close(1); os.close(2); time.sleep(5)".into(),
        ]),
        cwd: None,
        stdin: None,
        whole: false,
        split_err: false,
        env: vec![],
    }).unwrap();
    assert!(
        matches!(io.rx.recv_timeout(Duration::from_secs(10)), Ok(IoMsg::ProcLine { line, .. }) if line == "ready")
    );
    // Let the readers reach EOF and the waiter start waiting for exit.
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    proc.kill();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(matches!(
        io.rx.recv_timeout(Duration::from_secs(5)),
        Ok(IoMsg::ProcExit { code: None, .. })
    ));
}
