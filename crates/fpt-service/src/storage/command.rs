//! Command execution abstraction for export backends.

use std::process::{Command, Stdio};

use crate::storage::model::FsmError;

pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError> {
        let mut command = Command::new(program);
        command.args(args);
        // qemu-nbd daemonizes for --connect. A daemonized child inherits stdio;
        // Command::output() would then wait forever for pipe EOF.
        if program == "qemu-nbd" && args.iter().any(|arg| arg.starts_with("--connect")) {
            let status = command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|err| FsmError::Backend(format!("run {program}: {err}")))?;
            if status.success() {
                return Ok(());
            }
            return Err(FsmError::Backend(format!("{program} exited with {status}")));
        }
        let output = command
            .output()
            .map_err(|err| FsmError::Backend(format!("run {program}: {err}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(FsmError::Backend(format!(
            "{program} exited with {}: {detail}",
            output.status
        )))
    }
}
