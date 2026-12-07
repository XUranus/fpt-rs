//! XFS project-quota enforcement for directory-backed repositories.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::storage::command::{CommandRunner, SystemCommandRunner};
use crate::storage::model::FsmError;

#[derive(Clone)]
pub struct ProjectQuota {
    mountpoint: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl ProjectQuota {
    pub fn new(mountpoint: impl Into<PathBuf>) -> Self {
        Self {
            mountpoint: mountpoint.into(),
            runner: Arc::new(SystemCommandRunner),
        }
    }

    pub fn with_runner(mountpoint: impl Into<PathBuf>, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            mountpoint: mountpoint.into(),
            runner,
        }
    }

    pub fn set_limit(&self, path: &Path, bytes: u64) -> Result<(), FsmError> {
        let path_string = path.to_string_lossy();
        if path_string.contains(['\n', '\r', '\0', '\'']) {
            return Err(FsmError::InvalidArgument(
                "project quota path contains unsupported characters".into(),
            ));
        }
        let project_id = project_id(path);
        self.runner.run(
            "xfs_quota",
            &[
                "-x".to_string(),
                "-c".to_string(),
                format!("project -s -p '{}' {project_id}", path_string),
                self.mountpoint.to_string_lossy().into_owned(),
            ],
        )?;
        self.runner.run(
            "xfs_quota",
            &[
                "-x".to_string(),
                "-c".to_string(),
                format!("limit -p bhard={bytes} bsoft={bytes} {project_id}"),
                self.mountpoint.to_string_lossy().into_owned(),
            ],
        )?;
        Ok(())
    }
}

fn project_id(path: &Path) -> u32 {
    let mut hasher = Sha256::new();
    hasher.update(path.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let id = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    id.max(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingRunner {
        calls: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl CommandRunner for RecordingRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<(), FsmError> {
            self.calls
                .lock()
                .unwrap()
                .push((program.to_string(), args.to_vec()));
            Ok(())
        }
    }

    #[test]
    fn sets_project_and_hard_limit() {
        let runner = Arc::new(RecordingRunner::default());
        let quota = ProjectQuota::with_runner("/srv/fpt", runner.clone());
        quota
            .set_limit(Path::new("/srv/fpt/repos/prot-1"), 4096)
            .unwrap();
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].1[2].contains("project -s -p"));
        assert!(calls[1].1[2].contains("bhard=4096"));
    }
}
