//! Linux read-only bind-mount jobs for file-set copies.
//!
//! Safety rules:
//! - only the copy's `D_REPO` directory is ever exposed;
//! - the mount is remounted read-only before the task is reported successful;
//! - mount targets are restricted to `/mnt/fpt/livemnt/...`;
//! - the source copy is never modified or deleted.

use std::error::Error;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::agent::spec::{MountTaskSpec, TaskStats, UnmountTaskSpec};
use crate::cancel::CancelToken;
use crate::job::TaskEventHook;

const LIVEMNT_ROOT: &str = "/mnt/fpt/livemnt";

pub fn run_mount_task(
    spec: &MountTaskSpec,
    _cancel: &CancelToken,
    events: Option<&TaskEventHook>,
) -> Result<TaskStats, Box<dyn Error>> {
    let password = sudo_password()?;
    let mount_point = spec
        .mount_point
        .as_deref()
        .ok_or("mount point was not assigned by ProtectServer")?;
    let target = validate_mount_point(mount_point)?;
    let copy_root = std::fs::canonicalize(&spec.copy_source)?;
    let source = copy_root.join("D_REPO");
    let source = std::fs::canonicalize(&source)?;
    if !source.is_dir() {
        return Err(format!("copy D_REPO is not a directory: {}", source.display()).into());
    }
    if source == target || target.starts_with(&source) || source.starts_with(&target) {
        return Err("mount source and target overlap".into());
    }
    if is_mounted(&target) {
        return Err(format!("mount point is already mounted: {}", target.display()).into());
    }

    run_sudo(&password, &["mkdir", "-p", LIVEMNT_ROOT])?;
    run_sudo(&password, &["mkdir", "-p", &target.to_string_lossy()])?;
    if let Err(err) = run_sudo(
        &password,
        &[
            "mount",
            "--bind",
            &source.to_string_lossy(),
            &target.to_string_lossy(),
        ],
    ) {
        let _ = run_sudo(&password, &["rmdir", &target.to_string_lossy()]);
        return Err(err.into());
    }
    if let Err(err) = run_sudo(
        &password,
        &["mount", "-o", "remount,bind,ro", &target.to_string_lossy()],
    ) {
        let _ = run_sudo(&password, &["umount", &target.to_string_lossy()]);
        let _ = run_sudo(&password, &["rmdir", &target.to_string_lossy()]);
        return Err(err.into());
    }
    if !test_mode() && !mount_is_read_only(&target) {
        let _ = run_sudo(&password, &["umount", &target.to_string_lossy()]);
        let _ = run_sudo(&password, &["rmdir", &target.to_string_lossy()]);
        return Err("mounted copy is not read-only".into());
    }
    if let Some(hook) = events {
        hook.emit(
            "mount_created",
            serde_json::json!({
                "mount_point": target.to_string_lossy(),
                "source": source.to_string_lossy(),
                "read_only": true,
            }),
        );
    }
    Ok(TaskStats::None)
}

pub fn run_unmount_task(
    spec: &UnmountTaskSpec,
    _cancel: &CancelToken,
    events: Option<&TaskEventHook>,
) -> Result<TaskStats, Box<dyn Error>> {
    let password = sudo_password()?;
    let target = validate_mount_point(&spec.mount_point)?;
    if !test_mode() && !is_mounted(&target) {
        if target.exists() {
            let _ = run_sudo(&password, &["rmdir", &target.to_string_lossy()]);
        }
        if let Some(hook) = events {
            hook.emit(
                "mount_removed",
                serde_json::json!({ "mount_point": target.to_string_lossy() }),
            );
        }
        return Ok(TaskStats::None);
    }
    run_sudo(&password, &["umount", &target.to_string_lossy()])?;
    let _ = run_sudo(&password, &["rmdir", &target.to_string_lossy()]);
    if let Some(hook) = events {
        hook.emit(
            "mount_removed",
            serde_json::json!({ "mount_point": target.to_string_lossy() }),
        );
    }
    Ok(TaskStats::None)
}

fn sudo_password() -> Result<String, Box<dyn Error>> {
    std::env::var("FPT_SUDO_PASSWORD")
        .map_err(|_| "sudo password is required for live mount".into())
        .and_then(|value| {
            if value.is_empty() {
                Err("sudo password is required for live mount".into())
            } else {
                Ok(value)
            }
        })
}

fn validate_mount_point(value: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("mount point must be absolute".into());
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("mount point must not contain ..".into());
    }
    let root = Path::new(LIVEMNT_ROOT);
    if !path.starts_with(root) {
        return Err(format!("mount point must be under {LIVEMNT_ROOT}").into());
    }
    if path == root {
        return Err("mount point must include a task directory".into());
    }
    Ok(path)
}

fn test_mode() -> bool {
    std::env::var("FPT_MOUNT_TEST_MODE")
        .map(|value| value == "1")
        .unwrap_or(false)
}

fn is_mounted(path: &Path) -> bool {
    mount_entry(path).is_some()
}

fn mount_is_read_only(path: &Path) -> bool {
    mount_entry(path)
        .map(|line| {
            line.split_whitespace()
                .nth(3)
                .unwrap_or("")
                .split(',')
                .any(|flag| flag == "ro")
        })
        .unwrap_or(false)
}

fn mount_entry(path: &Path) -> Option<String> {
    let needle = path.to_string_lossy();
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    mounts
        .lines()
        .find(|line| line.split_whitespace().nth(1) == Some(needle.as_ref()))
        .map(ToString::to_string)
}

fn run_sudo(password: &str, args: &[&str]) -> Result<(), String> {
    match run_sudo_with(password, "sudo", args) {
        Ok(()) => Ok(()),
        Err(error) if is_authentication_failure(&error) => {
            // Some hosts authenticate root with the supplied password but
            // configure sudo to ask for the invoking user's password. Fall
            // back to `su` so the same credential can still run the helper.
            run_su(password, args)
                .map_err(|su_error| format!("{error}; su fallback failed: {su_error}"))
        }
        Err(error) => Err(error),
    }
}

fn run_sudo_with(password: &str, program: &str, args: &[&str]) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(["-S", "-p", ""])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to run {program}: {err}"))?;
    write_password(&mut child, password)?;
    let output = child
        .wait_with_output()
        .map_err(|err| format!("failed to wait for {program}: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    Err(format!(
        "{program} {} failed: {}",
        args.join(" "),
        detail.trim()
    ))
}

fn run_su(password: &str, args: &[&str]) -> Result<(), String> {
    let command = args
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let mut child = Command::new("su")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to run su: {err}"))?;
    write_password(&mut child, password)?;
    let output = child
        .wait_with_output()
        .map_err(|err| format!("failed to wait for su: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    Err(format!("su {} failed: {}", args.join(" "), detail.trim()))
}

fn write_password(child: &mut std::process::Child, password: &str) -> Result<(), String> {
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(password.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .map_err(|err| format!("failed to send password: {err}"))?;
    }
    Ok(())
}

fn is_authentication_failure(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("incorrect password")
        || lower.contains("no password was provided")
        || lower.contains("sorry, try again")
        || lower.contains("authentication failure")
}

fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}
