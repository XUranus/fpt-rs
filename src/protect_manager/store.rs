//! SQLite-backed ProtectManager store.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::protect_manager::model::{
    CreateHost, CreateProtection, CreateSla, Host, JobRecord, Protection, Sla, UpdateHost,
    UpdateProtection, UpdateSla,
};

#[derive(Debug)]
pub enum PmError {
    Db(rusqlite::Error),
    Io(std::io::Error),
    NotFound(String),
    Invalid(String),
}

impl fmt::Display for PmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PmError::Db(e) => write!(f, "database error: {e}"),
            PmError::Io(e) => write!(f, "I/O error: {e}"),
            PmError::NotFound(s) => write!(f, "not found: {s}"),
            PmError::Invalid(s) => write!(f, "invalid request: {s}"),
        }
    }
}

impl std::error::Error for PmError {}

impl From<rusqlite::Error> for PmError {
    fn from(e: rusqlite::Error) -> Self {
        PmError::Db(e)
    }
}

impl From<std::io::Error> for PmError {
    fn from(e: std::io::Error) -> Self {
        PmError::Io(e)
    }
}

#[derive(Clone)]
pub struct PmStore {
    conn: Arc<Mutex<Connection>>,
}

impl PmStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PmError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn)
    }

    pub fn in_memory() -> Result<Self, PmError> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self, PmError> {
        conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;
            CREATE TABLE IF NOT EXISTS hosts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                address TEXT NOT NULL DEFAULT '',
                agent_url TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'unknown',
                created_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS protections (
                id TEXT PRIMARY KEY,
                host_id TEXT NOT NULL,
                name TEXT NOT NULL,
                source TEXT NOT NULL,
                target TEXT NOT NULL DEFAULT '',
                format TEXT NOT NULL DEFAULT 'common',
                retention_secs INTEGER,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS slas (
                id TEXT PRIMARY KEY,
                protection_id TEXT NOT NULL,
                interval_secs INTEGER NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_run_unix INTEGER,
                next_run_unix INTEGER NOT NULL,
                created_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                protection_id TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL,
                state TEXT NOT NULL,
                message TEXT NOT NULL DEFAULT '',
                created_at_unix INTEGER NOT NULL,
                updated_at_unix INTEGER NOT NULL
            );
            "#,
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn create_host(&self, request: CreateHost) -> Result<Host, PmError> {
        if request.name.trim().is_empty() {
            return Err(PmError::Invalid("host name is required".into()));
        }
        let host = Host {
            id: Uuid::new_v4().to_string(),
            name: request.name,
            address: request.address,
            agent_url: request.agent_url,
            status: "registered".to_string(),
            created_at_unix: now_unix(),
        };
        self.lock().execute(
            "INSERT INTO hosts (id,name,address,agent_url,status,created_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                host.id,
                host.name,
                host.address,
                host.agent_url,
                host.status,
                host.created_at_unix as i64
            ],
        )?;
        Ok(host)
    }

    pub fn update_host(&self, id: &str, request: UpdateHost) -> Result<Host, PmError> {
        let mut host = self.get_host(id)?;
        if let Some(name) = request.name {
            if name.trim().is_empty() {
                return Err(PmError::Invalid("host name is required".into()));
            }
            host.name = name;
        }
        if let Some(address) = request.address {
            host.address = address;
        }
        if let Some(agent_url) = request.agent_url {
            host.agent_url = agent_url;
        }
        if let Some(status) = request.status {
            host.status = status;
        }
        self.lock().execute(
            "UPDATE hosts SET name=?2,address=?3,agent_url=?4,status=?5 WHERE id=?1",
            params![id, host.name, host.address, host.agent_url, host.status],
        )?;
        Ok(host)
    }

    pub fn delete_host(&self, id: &str) -> Result<(), PmError> {
        let conn = self.lock();
        let protections: i64 = conn.query_row(
            "SELECT COUNT(*) FROM protections WHERE host_id=?1",
            params![id],
            |row| row.get(0),
        )?;
        if protections > 0 {
            return Err(PmError::Invalid(
                "delete protections before deleting the host".into(),
            ));
        }
        let changed = conn.execute("DELETE FROM hosts WHERE id=?1", params![id])?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("host {id}")));
        }
        Ok(())
    }

    pub fn list_hosts(&self) -> Result<Vec<Host>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,name,address,agent_url,status,created_at_unix FROM hosts ORDER BY created_at_unix",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Host {
                id: row.get(0)?,
                name: row.get(1)?,
                address: row.get(2)?,
                agent_url: row.get(3)?,
                status: row.get(4)?,
                created_at_unix: row.get::<_, i64>(5)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_host(&self, id: &str) -> Result<Host, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,name,address,agent_url,status,created_at_unix FROM hosts WHERE id=?1",
            params![id],
            |row| {
                Ok(Host {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    address: row.get(2)?,
                    agent_url: row.get(3)?,
                    status: row.get(4)?,
                    created_at_unix: row.get::<_, i64>(5)? as u64,
                })
            },
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("host {id}")))
    }

    pub fn create_protection(&self, request: CreateProtection) -> Result<Protection, PmError> {
        if request.name.trim().is_empty() || request.source.trim().is_empty() {
            return Err(PmError::Invalid(
                "protection name and source are required".into(),
            ));
        }
        self.get_host(&request.host_id)?;
        let protection = Protection {
            id: Uuid::new_v4().to_string(),
            host_id: request.host_id,
            name: request.name,
            source: request.source,
            target: request.target,
            format: request.format,
            retention_secs: request.retention_secs,
            enabled: request.enabled,
            created_at_unix: now_unix(),
        };
        self.lock().execute(
            "INSERT INTO protections
             (id,host_id,name,source,target,format,retention_secs,enabled,created_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                protection.id,
                protection.host_id,
                protection.name,
                protection.source,
                protection.target,
                protection.format,
                protection.retention_secs.map(|v| v as i64),
                protection.enabled as i64,
                protection.created_at_unix as i64
            ],
        )?;
        Ok(protection)
    }

    pub fn list_protections(&self) -> Result<Vec<Protection>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,host_id,name,source,target,format,retention_secs,enabled,created_at_unix
             FROM protections ORDER BY created_at_unix",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Protection {
                id: row.get(0)?,
                host_id: row.get(1)?,
                name: row.get(2)?,
                source: row.get(3)?,
                target: row.get(4)?,
                format: row.get(5)?,
                retention_secs: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                enabled: row.get::<_, i64>(7)? != 0,
                created_at_unix: row.get::<_, i64>(8)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_protection(&self, id: &str) -> Result<Protection, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,host_id,name,source,target,format,retention_secs,enabled,created_at_unix
             FROM protections WHERE id=?1",
            params![id],
            |row| {
                Ok(Protection {
                    id: row.get(0)?,
                    host_id: row.get(1)?,
                    name: row.get(2)?,
                    source: row.get(3)?,
                    target: row.get(4)?,
                    format: row.get(5)?,
                    retention_secs: row.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                    enabled: row.get::<_, i64>(7)? != 0,
                    created_at_unix: row.get::<_, i64>(8)? as u64,
                })
            },
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("protection {id}")))
    }

    pub fn update_protection(
        &self,
        id: &str,
        request: UpdateProtection,
    ) -> Result<Protection, PmError> {
        let mut protection = self.get_protection(id)?;
        if let Some(name) = request.name {
            if name.trim().is_empty() {
                return Err(PmError::Invalid("protection name is required".into()));
            }
            protection.name = name;
        }
        if let Some(source) = request.source {
            if source.trim().is_empty() {
                return Err(PmError::Invalid("protection source is required".into()));
            }
            protection.source = source;
        }
        if let Some(target) = request.target {
            protection.target = target;
        }
        if let Some(format) = request.format {
            protection.format = format;
        }
        if let Some(retention) = request.retention_secs {
            protection.retention_secs = retention;
        }
        if let Some(enabled) = request.enabled {
            protection.enabled = enabled;
        }
        self.lock().execute(
            "UPDATE protections SET name=?2, source=?3, target=?4, format=?5,
             retention_secs=?6, enabled=?7 WHERE id=?1",
            params![
                id,
                protection.name,
                protection.source,
                protection.target,
                protection.format,
                protection.retention_secs.map(|v| v as i64),
                protection.enabled as i64,
            ],
        )?;
        Ok(protection)
    }

    pub fn delete_protection(&self, id: &str) -> Result<(), PmError> {
        let conn = self.lock();
        let changed = conn.execute("DELETE FROM protections WHERE id=?1", params![id])?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("protection {id}")));
        }
        conn.execute("DELETE FROM slas WHERE protection_id=?1", params![id])?;
        Ok(())
    }

    pub fn create_sla(&self, request: CreateSla) -> Result<Sla, PmError> {
        if request.interval_secs == 0 {
            return Err(PmError::Invalid("sla interval must be > 0".into()));
        }
        self.get_protection(&request.protection_id)?;
        let now = now_unix();
        let sla = Sla {
            id: Uuid::new_v4().to_string(),
            protection_id: request.protection_id,
            interval_secs: request.interval_secs,
            enabled: request.enabled,
            last_run_unix: None,
            next_run_unix: if request.start_immediately {
                now
            } else {
                now.saturating_add(request.interval_secs)
            },
            created_at_unix: now,
        };
        self.lock().execute(
            "INSERT INTO slas
             (id,protection_id,interval_secs,enabled,last_run_unix,next_run_unix,created_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                sla.id,
                sla.protection_id,
                sla.interval_secs as i64,
                sla.enabled as i64,
                sla.last_run_unix.map(|v| v as i64),
                sla.next_run_unix as i64,
                sla.created_at_unix as i64
            ],
        )?;
        Ok(sla)
    }

    pub fn update_sla(&self, id: &str, request: UpdateSla) -> Result<Sla, PmError> {
        let conn = self.lock();
        let mut sla = conn
            .query_row(
                "SELECT id,protection_id,interval_secs,enabled,last_run_unix,next_run_unix,created_at_unix
                 FROM slas WHERE id=?1",
                params![id],
                map_sla,
            )
            .optional()?
            .ok_or_else(|| PmError::NotFound(format!("sla {id}")))?;
        if let Some(interval) = request.interval_secs {
            if interval == 0 {
                return Err(PmError::Invalid("sla interval must be > 0".into()));
            }
            sla.interval_secs = interval;
        }
        if let Some(enabled) = request.enabled {
            sla.enabled = enabled;
        }
        let now = now_unix();
        sla.next_run_unix = now.saturating_add(sla.interval_secs);
        conn.execute(
            "UPDATE slas SET interval_secs=?2, enabled=?3, next_run_unix=?4 WHERE id=?1",
            params![
                id,
                sla.interval_secs as i64,
                sla.enabled as i64,
                sla.next_run_unix as i64
            ],
        )?;
        Ok(sla)
    }

    pub fn delete_sla(&self, id: &str) -> Result<(), PmError> {
        let changed = self
            .lock()
            .execute("DELETE FROM slas WHERE id=?1", params![id])?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("sla {id}")));
        }
        Ok(())
    }

    pub fn list_slas(&self) -> Result<Vec<Sla>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,protection_id,interval_secs,enabled,last_run_unix,next_run_unix,created_at_unix
             FROM slas ORDER BY created_at_unix",
        )?;
        let rows = stmt.query_map([], map_sla)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn due_slas(&self, now_unix: u64) -> Result<Vec<Sla>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,protection_id,interval_secs,enabled,last_run_unix,next_run_unix,created_at_unix
             FROM slas WHERE enabled=1 AND next_run_unix<=?1 ORDER BY next_run_unix",
        )?;
        let now = now_unix.min(i64::MAX as u64) as i64;
        let rows = stmt.query_map(params![now], map_sla)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn mark_sla_run(&self, id: &str, now_unix: u64) -> Result<(), PmError> {
        let conn = self.lock();
        let interval: i64 = conn
            .query_row(
                "SELECT interval_secs FROM slas WHERE id=?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| PmError::NotFound(format!("sla {id}")))?;
        conn.execute(
            "UPDATE slas SET last_run_unix=?2, next_run_unix=?3 WHERE id=?1",
            params![
                id,
                now_unix as i64,
                now_unix.saturating_add(interval as u64) as i64
            ],
        )?;
        Ok(())
    }

    pub fn record_job(
        &self,
        id: &str,
        protection_id: &str,
        kind: &str,
        state: &str,
    ) -> Result<(), PmError> {
        let now = now_unix();
        self.lock().execute(
            "INSERT INTO jobs (id,protection_id,kind,state,message,created_at_unix,updated_at_unix)
             VALUES (?1,?2,?3,?4,'',?5,?5)
             ON CONFLICT(id) DO UPDATE SET state=excluded.state, updated_at_unix=excluded.updated_at_unix",
            params![id, protection_id, kind, state, now as i64],
        )?;
        Ok(())
    }

    pub fn update_job(&self, id: &str, state: &str, message: &str) -> Result<(), PmError> {
        let now = now_unix();
        self.lock().execute(
            "UPDATE jobs SET state=?2, message=?3, updated_at_unix=?4 WHERE id=?1",
            params![id, state, message, now as i64],
        )?;
        Ok(())
    }

    pub fn list_jobs(&self) -> Result<Vec<JobRecord>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,protection_id,kind,state,message,created_at_unix,updated_at_unix
             FROM jobs ORDER BY created_at_unix DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(JobRecord {
                id: row.get(0)?,
                protection_id: row.get(1)?,
                kind: row.get(2)?,
                state: row.get(3)?,
                message: row.get(4)?,
                created_at_unix: row.get::<_, i64>(5)? as u64,
                updated_at_unix: row.get::<_, i64>(6)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_job(&self, id: &str) -> Result<JobRecord, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,protection_id,kind,state,message,created_at_unix,updated_at_unix
             FROM jobs WHERE id=?1",
            params![id],
            |row| {
                Ok(JobRecord {
                    id: row.get(0)?,
                    protection_id: row.get(1)?,
                    kind: row.get(2)?,
                    state: row.get(3)?,
                    message: row.get(4)?,
                    created_at_unix: row.get::<_, i64>(5)? as u64,
                    updated_at_unix: row.get::<_, i64>(6)? as u64,
                })
            },
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("job {id}")))
    }
}

fn map_sla(row: &rusqlite::Row<'_>) -> rusqlite::Result<Sla> {
    Ok(Sla {
        id: row.get(0)?,
        protection_id: row.get(1)?,
        interval_secs: row.get::<_, i64>(2)? as u64,
        enabled: row.get::<_, i64>(3)? != 0,
        last_run_unix: row.get::<_, Option<i64>>(4)?.map(|v| v as u64),
        next_run_unix: row.get::<_, i64>(5)? as u64,
        created_at_unix: row.get::<_, i64>(6)? as u64,
    })
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> PmStore {
        PmStore::in_memory().unwrap()
    }

    #[test]
    fn host_protection_sla_roundtrip() {
        let pm = store();
        let host = pm
            .create_host(CreateHost {
                name: "agent-1".into(),
                address: "10.0.0.1".into(),
                agent_url: "http://10.0.0.1:3000".into(),
            })
            .unwrap();
        let host = pm
            .update_host(
                &host.id,
                UpdateHost {
                    name: Some("agent-2".into()),
                    address: Some("10.0.0.2".into()),
                    agent_url: None,
                    status: Some("online".into()),
                },
            )
            .unwrap();
        assert_eq!(host.name, "agent-2");
        assert_eq!(host.status, "online");

        let protection = pm
            .create_protection(CreateProtection {
                host_id: host.id.clone(),
                name: "data".into(),
                source: "/data".into(),
                target: "/backup".into(),
                format: "common".into(),
                retention_secs: Some(3600),
                enabled: true,
            })
            .unwrap();
        let sla = pm
            .create_sla(CreateSla {
                protection_id: protection.id.clone(),
                interval_secs: 60,
                enabled: true,
                start_immediately: true,
            })
            .unwrap();
        assert_eq!(pm.list_hosts().unwrap().len(), 1);
        assert_eq!(pm.list_protections().unwrap().len(), 1);
        assert_eq!(pm.list_slas().unwrap().len(), 1);
        assert_eq!(
            pm.due_slas(i64::MAX as u64).unwrap()[0].id,
            sla.id
        );

        pm.mark_sla_run(&sla.id, now_unix()).unwrap();
        assert!(pm.due_slas(now_unix()).unwrap().is_empty());
    }

    #[test]
    fn job_state_updates() {
        let pm = store();
        pm.record_job("job-1", "prot-1", "backup", "starting").unwrap();
        pm.update_job("job-1", "completed", "done").unwrap();
        let job = pm.get_job("job-1").unwrap();
        assert_eq!(job.state, "completed");
        assert_eq!(job.message, "done");
    }

    #[test]
    fn update_and_delete_protection_and_sla() {
        let pm = store();
        let host = pm
            .create_host(CreateHost {
                name: "agent-1".into(),
                address: String::new(),
                agent_url: String::new(),
            })
            .unwrap();
        let host = pm
            .update_host(
                &host.id,
                UpdateHost {
                    name: Some("agent-2".into()),
                    address: Some("10.0.0.2".into()),
                    agent_url: None,
                    status: Some("online".into()),
                },
            )
            .unwrap();
        assert_eq!(host.name, "agent-2");
        assert_eq!(host.status, "online");

        let protection = pm
            .create_protection(CreateProtection {
                host_id: host.id.clone(),
                name: "data".into(),
                source: "/data".into(),
                target: "/backup".into(),
                format: "common".into(),
                retention_secs: Some(10),
                enabled: true,
            })
            .unwrap();
        let updated = pm
            .update_protection(
                &protection.id,
                UpdateProtection {
                    name: Some("data-2".into()),
                    enabled: Some(false),
                    retention_secs: Some(Some(20)),
                    ..UpdateProtection {
                        name: None,
                        source: None,
                        target: None,
                        format: None,
                        retention_secs: None,
                        enabled: None,
                    }
                },
            )
            .unwrap();
        assert_eq!(updated.name, "data-2");
        assert!(!updated.enabled);
        assert_eq!(updated.retention_secs, Some(20));

        let sla = pm
            .create_sla(CreateSla {
                protection_id: protection.id.clone(),
                interval_secs: 10,
                enabled: true,
                start_immediately: false,
            })
            .unwrap();
        let sla = pm
            .update_sla(
                &sla.id,
                UpdateSla {
                    interval_secs: Some(20),
                    enabled: Some(false),
                },
            )
            .unwrap();
        assert_eq!(sla.interval_secs, 20);
        assert!(!sla.enabled);
        pm.delete_sla(&sla.id).unwrap();
        assert!(pm.list_slas().unwrap().is_empty());
        pm.delete_protection(&protection.id).unwrap();
        assert!(pm.list_protections().unwrap().is_empty());
        pm.delete_host(&host.id).unwrap();
        assert!(pm.list_hosts().unwrap().is_empty());
    }

    #[test]
    fn rejects_invalid_references() {
        let pm = store();
        assert!(pm.get_host("missing").is_err());
        assert!(pm
            .create_sla(CreateSla {
                protection_id: "missing".into(),
                interval_secs: 10,
                enabled: true,
                start_immediately: false,
            })
            .is_err());
    }
}
