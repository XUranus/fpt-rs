//! SQLite-backed ProtectManager store.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::{
    rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
};
use argon2::Argon2;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::agent::spec::AgentSystemInfo;
use crate::auth::Role;
use crate::protect_manager::model::{
    CopyIndexRecord, CreateHost, CreateProtection, CreateSla, CreateUser, Host, JobEvent,
    JobRecord, Protection, Sla, UpdateHost, UpdateProtection, UpdateSla, UpdateUser, User,
};
use crate::protect_manager::validation::{
    normalize_host, normalize_protection, normalize_protection_type, validate_agent_url,
    validate_sla_interval,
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
                hostname TEXT NOT NULL DEFAULT '',
                os TEXT NOT NULL DEFAULT '',
                os_version TEXT NOT NULL DEFAULT '',
                arch TEXT NOT NULL DEFAULT '',
                cpu_model TEXT NOT NULL DEFAULT '',
                cpu_count INTEGER NOT NULL DEFAULT 0,
                memory_bytes INTEGER NOT NULL DEFAULT 0,
                created_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS protections (
                id TEXT PRIMARY KEY,
                host_id TEXT NOT NULL,
                name TEXT NOT NULL,
                protection_type TEXT NOT NULL DEFAULT 'fileset',
                source TEXT NOT NULL,
                target TEXT NOT NULL DEFAULT '',
                format TEXT NOT NULL DEFAULT 'common',
                retention_secs INTEGER,
                enabled INTEGER NOT NULL DEFAULT 1,
                auto_index INTEGER NOT NULL DEFAULT 0,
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
                group_id TEXT NOT NULL DEFAULT '',
                source TEXT NOT NULL DEFAULT '',
                agent_url TEXT NOT NULL DEFAULT '',
                format TEXT NOT NULL DEFAULT '',
                copy_type TEXT NOT NULL DEFAULT '',
                mount_point TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL,
                state TEXT NOT NULL,
                message TEXT NOT NULL DEFAULT '',
                index_on_complete INTEGER NOT NULL DEFAULT 0,
                created_at_unix INTEGER NOT NULL,
                updated_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS copy_indexes (
                protection_id TEXT NOT NULL,
                copy_id TEXT NOT NULL DEFAULT '',
                copy_name TEXT NOT NULL,
                state TEXT NOT NULL DEFAULT 'missing',
                index_id TEXT NOT NULL DEFAULT '',
                schema INTEGER NOT NULL DEFAULT 0,
                dirs INTEGER NOT NULL DEFAULT 0,
                files INTEGER NOT NULL DEFAULT 0,
                entries INTEGER NOT NULL DEFAULT 0,
                bytes INTEGER NOT NULL DEFAULT 0,
                indexed_at_unix INTEGER,
                error TEXT NOT NULL DEFAULT '',
                PRIMARY KEY (protection_id, copy_name)
            );
            CREATE TABLE IF NOT EXISTS job_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id TEXT NOT NULL,
                at TEXT NOT NULL,
                label TEXT NOT NULL,
                params_json TEXT NOT NULL DEFAULT '{}',
                level INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS job_events_job_id ON job_events(job_id, seq);
            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                username TEXT NOT NULL UNIQUE COLLATE NOCASE,
                password_hash TEXT NOT NULL,
                role TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at_unix INTEGER NOT NULL,
                updated_at_unix INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sessions (
                token_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL,
                created_at_unix INTEGER NOT NULL,
                expires_at_unix INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS sessions_user_id ON sessions(user_id);
            "#,
        )?;
        ensure_hosts_columns(&conn)?;
        ensure_protections_columns(&conn)?;
        ensure_jobs_columns(&conn)?;
        ensure_job_events_columns(&conn)?;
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
        let (name, address, agent_url) =
            normalize_host(&request.name, &request.address, &request.agent_url)?;
        let host = Host {
            id: Uuid::new_v4().to_string(),
            name,
            address,
            agent_url,
            status: "registered".to_string(),
            hostname: String::new(),
            os: String::new(),
            os_version: String::new(),
            arch: String::new(),
            cpu_model: String::new(),
            cpu_count: 0,
            memory_bytes: 0,
            created_at_unix: now_unix(),
        };
        self.lock().execute(
            "INSERT INTO hosts (id,name,address,agent_url,status,
             hostname,os,os_version,arch,cpu_model,cpu_count,memory_bytes,created_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                host.id,
                host.name,
                host.address,
                host.agent_url,
                host.status,
                host.hostname,
                host.os,
                host.os_version,
                host.arch,
                host.cpu_model,
                host.cpu_count as i64,
                host.memory_bytes as i64,
                host.created_at_unix as i64
            ],
        )?;
        Ok(host)
    }

    pub fn update_host(&self, id: &str, request: UpdateHost) -> Result<Host, PmError> {
        let mut host = self.get_host(id)?;
        if let Some(name) = request.name {
            host.name = name;
        }
        if let Some(address) = request.address {
            host.address = address;
        }
        if let Some(agent_url) = request.agent_url {
            host.agent_url = agent_url;
        }
        let (name, address, agent_url) =
            normalize_host(&host.name, &host.address, &host.agent_url)?;
        host.name = name;
        host.address = address;
        host.agent_url = agent_url;
        self.lock().execute(
            "UPDATE hosts SET name=?2,address=?3,agent_url=?4 WHERE id=?1",
            params![id, host.name, host.address, host.agent_url],
        )?;
        Ok(host)
    }

    pub fn set_host_status(&self, id: &str, status: &str) -> Result<Host, PmError> {
        let allowed = [
            "registered",
            "online",
            "offline",
            "unreachable",
            "unconfigured",
        ];
        if !allowed.contains(&status) {
            return Err(PmError::Invalid(format!("invalid host status: {status}")));
        }
        let changed = self.lock().execute(
            "UPDATE hosts SET status=?2 WHERE id=?1",
            params![id, status],
        )?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("host {id}")));
        }
        self.get_host(id)
    }

    pub fn set_host_probe(
        &self,
        id: &str,
        status: &str,
        system: &AgentSystemInfo,
    ) -> Result<Host, PmError> {
        let allowed = [
            "registered",
            "online",
            "offline",
            "unreachable",
            "unconfigured",
        ];
        if !allowed.contains(&status) {
            return Err(PmError::Invalid(format!("invalid host status: {status}")));
        }
        let changed = self.lock().execute(
            "UPDATE hosts SET status=?2,hostname=?3,os=?4,os_version=?5,arch=?6,
             cpu_model=?7,cpu_count=?8,memory_bytes=?9 WHERE id=?1",
            params![
                id,
                status,
                system.hostname,
                system.os,
                system.os_version,
                system.arch,
                system.cpu_model,
                system.cpu_count as i64,
                system.memory_bytes as i64
            ],
        )?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("host {id}")));
        }
        self.get_host(id)
    }

    pub fn normalize_agent_url(&self, agent_url: &str) -> Result<String, PmError> {
        validate_agent_url(agent_url)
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
            "SELECT id,name,address,agent_url,status,hostname,os,os_version,arch,
             cpu_model,cpu_count,memory_bytes,created_at_unix
             FROM hosts ORDER BY created_at_unix",
        )?;
        let rows = stmt.query_map([], map_host)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_host(&self, id: &str) -> Result<Host, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,name,address,agent_url,status,hostname,os,os_version,arch,
             cpu_model,cpu_count,memory_bytes,created_at_unix
             FROM hosts WHERE id=?1",
            params![id],
            map_host,
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("host {id}")))
    }

    pub fn create_protection(&self, request: CreateProtection) -> Result<Protection, PmError> {
        self.get_host(&request.host_id)?;
        let (name, source, target, format) = normalize_protection(
            &request.name,
            &request.source,
            &request.target,
            &request.format,
            request.retention_secs,
        )?;
        let protection_type = normalize_protection_type(&request.protection_type)?;
        let protection = Protection {
            id: Uuid::new_v4().to_string(),
            host_id: request.host_id,
            name,
            protection_type,
            source,
            target,
            format,
            retention_secs: request.retention_secs,
            enabled: request.enabled,
            auto_index: request.auto_index,
            created_at_unix: now_unix(),
        };
        self.lock().execute(
            "INSERT INTO protections
             (id,host_id,name,protection_type,source,target,format,retention_secs,enabled,auto_index,created_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                protection.id,
                protection.host_id,
                protection.name,
                protection.protection_type,
                protection.source,
                protection.target,
                protection.format,
                protection.retention_secs.map(|v| v as i64),
                protection.enabled as i64,
                protection.auto_index as i64,
                protection.created_at_unix as i64
            ],
        )?;
        Ok(protection)
    }

    pub fn list_protections(&self) -> Result<Vec<Protection>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,host_id,name,protection_type,source,target,format,retention_secs,enabled,auto_index,created_at_unix
             FROM protections ORDER BY created_at_unix",
        )?;
        let rows = stmt.query_map([], map_protection)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_protection(&self, id: &str) -> Result<Protection, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,host_id,name,protection_type,source,target,format,retention_secs,enabled,auto_index,created_at_unix
             FROM protections WHERE id=?1",
            params![id],
            map_protection,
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
        if let Some(protection_type) = request.protection_type {
            protection.protection_type = normalize_protection_type(&protection_type)?;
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
        if let Some(auto_index) = request.auto_index {
            protection.auto_index = auto_index;
        }
        let (name, source, target, format) = normalize_protection(
            &protection.name,
            &protection.source,
            &protection.target,
            &protection.format,
            protection.retention_secs,
        )?;
        protection.name = name;
        protection.source = source;
        protection.target = target;
        protection.format = format;
        self.lock().execute(
            "UPDATE protections SET name=?2, protection_type=?3, source=?4, target=?5,
             format=?6, retention_secs=?7, enabled=?8, auto_index=?9 WHERE id=?1",
            params![
                id,
                protection.name,
                protection.protection_type,
                protection.source,
                protection.target,
                protection.format,
                protection.retention_secs.map(|v| v as i64),
                protection.enabled as i64,
                protection.auto_index as i64,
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
        validate_sla_interval(request.interval_secs)?;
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
            validate_sla_interval(interval)?;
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

    pub fn get_sla(&self, id: &str) -> Result<Sla, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,protection_id,interval_secs,enabled,last_run_unix,next_run_unix,created_at_unix
             FROM slas WHERE id=?1",
            params![id],
            map_sla,
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("sla {id}")))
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
        self.record_job_with_meta(id, protection_id, "", "", kind, state)
    }

    pub fn record_job_with_meta(
        &self,
        id: &str,
        protection_id: &str,
        group_id: &str,
        source: &str,
        kind: &str,
        state: &str,
    ) -> Result<(), PmError> {
        self.record_job_with_context(id, protection_id, group_id, source, "", kind, state)
    }

    pub fn record_job_with_context(
        &self,
        id: &str,
        protection_id: &str,
        group_id: &str,
        source: &str,
        agent_url: &str,
        kind: &str,
        state: &str,
    ) -> Result<(), PmError> {
        self.record_job_with_details(
            id,
            protection_id,
            group_id,
            source,
            agent_url,
            "",
            "",
            kind,
            state,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_job_with_details(
        &self,
        id: &str,
        protection_id: &str,
        group_id: &str,
        source: &str,
        agent_url: &str,
        format: &str,
        copy_type: &str,
        kind: &str,
        state: &str,
    ) -> Result<(), PmError> {
        let now = now_unix();
        self.lock().execute(
            "INSERT INTO jobs
             (id,protection_id,group_id,source,agent_url,format,copy_type,kind,state,message,index_on_complete,created_at_unix,updated_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'',0,?10,?10)
             ON CONFLICT(id) DO UPDATE SET state=excluded.state,
             protection_id=excluded.protection_id, group_id=excluded.group_id,
             source=excluded.source, agent_url=excluded.agent_url,
             format=excluded.format, copy_type=excluded.copy_type,
             updated_at_unix=excluded.updated_at_unix",
            params![
                id,
                protection_id,
                group_id,
                source,
                agent_url,
                format,
                copy_type,
                kind,
                state,
                now as i64
            ],
        )?;
        Ok(())
    }

    pub fn append_job_event(
        &self,
        job_id: &str,
        at: &str,
        label: &str,
        params: &serde_json::Value,
        level: i32,
    ) -> Result<(), PmError> {
        let params_json = serde_json::to_string(params)
            .map_err(|err| PmError::Invalid(format!("event params: {err}")))?;
        self.lock().execute(
            "INSERT INTO job_events (job_id,at,label,params_json,level) VALUES (?1,?2,?3,?4,?5)",
            params![job_id, at, label, params_json, level],
        )?;
        Ok(())
    }

    pub fn list_job_events(&self, job_id: &str) -> Result<Vec<JobEvent>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT seq,at,label,params_json,level FROM job_events WHERE job_id=?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            let params_json: String = row.get(3)?;
            Ok(JobEvent {
                seq: row.get(0)?,
                at: row.get(1)?,
                label: row.get(2)?,
                params: serde_json::from_str(&params_json).unwrap_or(serde_json::Value::Null),
                level: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn update_job(&self, id: &str, state: &str, message: &str) -> Result<(), PmError> {
        let now = now_unix();
        self.lock().execute(
            "UPDATE jobs SET state=?2, message=?3, updated_at_unix=?4 WHERE id=?1",
            params![id, state, message, now as i64],
        )?;
        Ok(())
    }

    pub fn set_job_index_on_complete(&self, id: &str, enabled: bool) -> Result<(), PmError> {
        self.lock().execute(
            "UPDATE jobs SET index_on_complete=?2 WHERE id=?1",
            params![id, enabled as i64],
        )?;
        Ok(())
    }

    pub fn set_job_mount_point(&self, id: &str, mount_point: &str) -> Result<(), PmError> {
        self.lock().execute(
            "UPDATE jobs SET mount_point=?2 WHERE id=?1",
            params![id, mount_point],
        )?;
        Ok(())
    }

    pub fn upsert_copy_index(&self, record: &CopyIndexRecord) -> Result<(), PmError> {
        self.lock().execute(
            "INSERT INTO copy_indexes
             (protection_id,copy_id,copy_name,state,index_id,schema,dirs,files,entries,bytes,indexed_at_unix,error)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
             ON CONFLICT(protection_id,copy_name) DO UPDATE SET
             copy_id=excluded.copy_id, state=excluded.state, index_id=excluded.index_id,
             schema=excluded.schema, dirs=excluded.dirs, files=excluded.files,
             entries=excluded.entries, bytes=excluded.bytes,
             indexed_at_unix=excluded.indexed_at_unix, error=excluded.error",
            params![
                record.protection_id,
                record.copy_id,
                record.copy_name,
                record.state,
                record.index_id,
                record.schema as i64,
                record.dirs as i64,
                record.files as i64,
                record.entries as i64,
                record.bytes as i64,
                record.indexed_at_unix.map(|v| v as i64),
                record.error,
            ],
        )?;
        Ok(())
    }

    pub fn get_copy_index(
        &self,
        protection_id: &str,
        copy_name: &str,
    ) -> Result<Option<CopyIndexRecord>, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT protection_id,copy_id,copy_name,state,index_id,schema,dirs,files,entries,bytes,indexed_at_unix,error
             FROM copy_indexes WHERE protection_id=?1 AND copy_name=?2",
            params![protection_id, copy_name],
            map_copy_index,
        )
        .optional()
        .map_err(PmError::from)
    }

    pub fn list_copy_indexes(&self, protection_id: &str) -> Result<Vec<CopyIndexRecord>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT protection_id,copy_id,copy_name,state,index_id,schema,dirs,files,entries,bytes,indexed_at_unix,error
             FROM copy_indexes WHERE protection_id=?1",
        )?;
        let rows = stmt.query_map(params![protection_id], map_copy_index)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_copy_index(&self, protection_id: &str, copy_name: &str) -> Result<(), PmError> {
        self.lock().execute(
            "DELETE FROM copy_indexes WHERE protection_id=?1 AND copy_name=?2",
            params![protection_id, copy_name],
        )?;
        Ok(())
    }

    pub fn list_jobs(&self) -> Result<Vec<JobRecord>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,protection_id,group_id,source,agent_url,format,copy_type,mount_point,kind,state,message,index_on_complete,created_at_unix,updated_at_unix
             FROM jobs ORDER BY created_at_unix DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(JobRecord {
                id: row.get(0)?,
                protection_id: row.get(1)?,
                group_id: row.get(2)?,
                source: row.get(3)?,
                agent_url: row.get(4)?,
                format: row.get(5)?,
                copy_type: row.get(6)?,
                mount_point: row.get(7)?,
                kind: row.get(8)?,
                state: row.get(9)?,
                message: row.get(10)?,
                index_on_complete: row.get::<_, i64>(11)? != 0,
                created_at_unix: row.get::<_, i64>(12)? as u64,
                updated_at_unix: row.get::<_, i64>(13)? as u64,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_job(&self, id: &str) -> Result<JobRecord, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,protection_id,group_id,source,agent_url,format,copy_type,mount_point,kind,state,message,index_on_complete,created_at_unix,updated_at_unix
             FROM jobs WHERE id=?1",
            params![id],
            |row| {
                Ok(JobRecord {
                    id: row.get(0)?,
                    protection_id: row.get(1)?,
                    group_id: row.get(2)?,
                    source: row.get(3)?,
                    agent_url: row.get(4)?,
                    format: row.get(5)?,
                    copy_type: row.get(6)?,
                    mount_point: row.get(7)?,
                    kind: row.get(8)?,
                    state: row.get(9)?,
                    message: row.get(10)?,
                    index_on_complete: row.get::<_, i64>(11)? != 0,
                    created_at_unix: row.get::<_, i64>(12)? as u64,
                    updated_at_unix: row.get::<_, i64>(13)? as u64,
                })
            },
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("job {id}")))
    }
}

impl PmStore {
    pub fn count_users(&self) -> Result<u64, PmError> {
        let count: i64 = self
            .lock()
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
        Ok(count as u64)
    }

    pub fn bootstrap_admin(
        &self,
        username: &str,
        password: Option<&str>,
    ) -> Result<Option<String>, PmError> {
        if self.count_users()? != 0 {
            return Ok(None);
        }
        let generated = password.is_none();
        let password = password
            .map(str::to_string)
            .unwrap_or_else(|| random_token(18));
        self.create_user(CreateUser {
            username: username.to_string(),
            password: password.clone(),
            role: Role::Admin,
            enabled: true,
        })?;
        Ok(generated.then_some(password))
    }

    pub fn list_users(&self) -> Result<Vec<User>, PmError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id,username,role,enabled,created_at_unix,updated_at_unix
             FROM users ORDER BY username COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], map_user)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_user(&self, id: &str) -> Result<User, PmError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id,username,role,enabled,created_at_unix,updated_at_unix
             FROM users WHERE id=?1",
            params![id],
            map_user,
        )
        .optional()?
        .ok_or_else(|| PmError::NotFound(format!("user {id}")))
    }

    pub fn create_user(&self, request: CreateUser) -> Result<User, PmError> {
        validate_username(&request.username)?;
        validate_password(&request.password)?;
        let now = now_unix();
        let user = User {
            id: Uuid::new_v4().to_string(),
            username: request.username.trim().to_string(),
            role: request.role,
            enabled: request.enabled,
            created_at_unix: now,
            updated_at_unix: now,
        };
        let password_hash = hash_password(&request.password)?;
        self.lock()
            .execute(
                "INSERT INTO users
             (id,username,password_hash,role,enabled,created_at_unix,updated_at_unix)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    user.id,
                    user.username,
                    password_hash,
                    user.role.as_str(),
                    user.enabled as i64,
                    user.created_at_unix as i64,
                    user.updated_at_unix as i64
                ],
            )
            .map_err(|err| match err {
                rusqlite::Error::SqliteFailure(_, Some(message)) if message.contains("UNIQUE") => {
                    PmError::Invalid("username already exists".into())
                }
                other => PmError::Db(other),
            })?;
        Ok(user)
    }

    pub fn update_user(&self, id: &str, request: UpdateUser) -> Result<User, PmError> {
        let mut user = self.get_user(id)?;
        if let Some(password) = request.password {
            validate_password(&password)?;
            let hash = hash_password(&password)?;
            self.lock().execute(
                "UPDATE users SET password_hash=?2, updated_at_unix=?3 WHERE id=?1",
                params![id, hash, now_unix() as i64],
            )?;
        }
        if let Some(role) = request.role {
            user.role = role;
        }
        if let Some(enabled) = request.enabled {
            user.enabled = enabled;
        }
        if !user.enabled || user.role != Role::Admin {
            ensure_not_last_admin(&self.lock(), id)?;
        }
        self.lock().execute(
            "UPDATE users SET role=?2,enabled=?3,updated_at_unix=?4 WHERE id=?1",
            params![
                id,
                user.role.as_str(),
                user.enabled as i64,
                now_unix() as i64
            ],
        )?;
        user.updated_at_unix = now_unix();
        Ok(user)
    }

    pub fn delete_user(&self, id: &str) -> Result<(), PmError> {
        let user = self.get_user(id)?;
        if user.role == Role::Admin && user.enabled {
            ensure_not_last_admin(&self.lock(), id)?;
        }
        let conn = self.lock();
        conn.execute("DELETE FROM sessions WHERE user_id=?1", params![id])?;
        let changed = conn.execute("DELETE FROM users WHERE id=?1", params![id])?;
        if changed == 0 {
            return Err(PmError::NotFound(format!("user {id}")));
        }
        Ok(())
    }

    pub fn authenticate(&self, username: &str, password: &str) -> Result<Option<User>, PmError> {
        let conn = self.lock();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT id,password_hash FROM users WHERE username=?1 AND enabled=1",
                params![username.trim()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        drop(conn);
        let Some((id, password_hash)) = row else {
            return Ok(None);
        };
        if verify_password(password, &password_hash)? {
            self.get_user(&id).map(Some)
        } else {
            Ok(None)
        }
    }

    pub fn create_session(&self, user_id: &str, ttl_secs: u64) -> Result<String, PmError> {
        self.get_user(user_id)?;
        let token = random_token(32);
        let now = now_unix();
        self.lock().execute(
            "INSERT INTO sessions (token_hash,user_id,created_at_unix,expires_at_unix)
             VALUES (?1,?2,?3,?4)",
            params![
                hash_token(&token),
                user_id,
                now as i64,
                now.saturating_add(ttl_secs) as i64
            ],
        )?;
        Ok(token)
    }

    pub fn session_user(&self, token: &str) -> Result<Option<User>, PmError> {
        let conn = self.lock();
        let row: Option<(String, u64)> = conn
            .query_row(
                "SELECT user_id,expires_at_unix FROM sessions WHERE token_hash=?1",
                params![hash_token(token)],
                |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)),
            )
            .optional()?;
        drop(conn);
        let Some((user_id, expires_at)) = row else {
            return Ok(None);
        };
        if expires_at <= now_unix() {
            self.delete_session(token)?;
            return Ok(None);
        }
        match self.get_user(&user_id) {
            Ok(user) if user.enabled => Ok(Some(user)),
            Ok(_) => Ok(None),
            Err(PmError::NotFound(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn delete_session(&self, token: &str) -> Result<(), PmError> {
        self.lock().execute(
            "DELETE FROM sessions WHERE token_hash=?1",
            params![hash_token(token)],
        )?;
        Ok(())
    }

    pub fn cleanup_sessions(&self) -> Result<(), PmError> {
        self.lock().execute(
            "DELETE FROM sessions WHERE expires_at_unix<=?1",
            params![now_unix() as i64],
        )?;
        Ok(())
    }
}

fn map_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let role: String = row.get(2)?;
    Ok(User {
        id: row.get(0)?,
        username: row.get(1)?,
        role: role.parse().map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
            )
        })?,
        enabled: row.get::<_, i64>(3)? != 0,
        created_at_unix: row.get::<_, i64>(4)? as u64,
        updated_at_unix: row.get::<_, i64>(5)? as u64,
    })
}

fn validate_username(username: &str) -> Result<(), PmError> {
    let username = username.trim();
    if username.len() < 3 {
        return Err(PmError::Invalid(
            "username must be at least 3 characters".into(),
        ));
    }
    if username.len() > 64
        || !username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
    {
        return Err(PmError::Invalid(
            "username may contain letters, numbers, . _ - @ only".into(),
        ));
    }
    Ok(())
}

fn validate_password(password: &str) -> Result<(), PmError> {
    if password.len() < 8 {
        return Err(PmError::Invalid(
            "password must be at least 8 characters".into(),
        ));
    }
    Ok(())
}

fn ensure_not_last_admin(conn: &Connection, user_id: &str) -> Result<(), PmError> {
    let is_admin: bool = conn
        .query_row(
            "SELECT role='admin' AND enabled=1 FROM users WHERE id=?1",
            params![user_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    if !is_admin {
        return Ok(());
    }
    let admins: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role='admin' AND enabled=1",
        [],
        |row| row.get(0),
    )?;
    if admins <= 1 {
        return Err(PmError::Invalid(
            "cannot remove or disable the last admin user".into(),
        ));
    }
    Ok(())
}

fn hash_password(password: &str) -> Result<String, PmError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| PmError::Invalid(format!("failed to hash password: {err}")))
}

fn verify_password(password: &str, password_hash: &str) -> Result<bool, PmError> {
    let hash = PasswordHash::new(password_hash)
        .map_err(|err| PmError::Invalid(format!("invalid password hash: {err}")))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .is_ok())
}

fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buf);
    hex(&buf)
}

fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn ensure_job_events_columns(conn: &Connection) -> Result<(), PmError> {
    let mut stmt = conn.prepare("PRAGMA table_info(job_events)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == "level") {
        conn.execute_batch("ALTER TABLE job_events ADD COLUMN level INTEGER NOT NULL DEFAULT 0")?;
    }
    Ok(())
}

fn ensure_jobs_columns(conn: &Connection) -> Result<(), PmError> {
    let mut stmt = conn.prepare("PRAGMA table_info(jobs)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == "group_id") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN group_id TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "source") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN source TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "agent_url") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN agent_url TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "format") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN format TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "copy_type") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN copy_type TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "mount_point") {
        conn.execute_batch("ALTER TABLE jobs ADD COLUMN mount_point TEXT NOT NULL DEFAULT ''")?;
    }
    if !columns.iter().any(|name| name == "index_on_complete") {
        conn.execute_batch(
            "ALTER TABLE jobs ADD COLUMN index_on_complete INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    Ok(())
}

fn map_protection(row: &rusqlite::Row<'_>) -> rusqlite::Result<Protection> {
    Ok(Protection {
        id: row.get(0)?,
        host_id: row.get(1)?,
        name: row.get(2)?,
        protection_type: row.get(3)?,
        source: row.get(4)?,
        target: row.get(5)?,
        format: row.get(6)?,
        retention_secs: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
        enabled: row.get::<_, i64>(8)? != 0,
        auto_index: row.get::<_, i64>(9)? != 0,
        created_at_unix: row.get::<_, i64>(10)? as u64,
    })
}

fn map_copy_index(row: &rusqlite::Row<'_>) -> rusqlite::Result<CopyIndexRecord> {
    Ok(CopyIndexRecord {
        protection_id: row.get(0)?,
        copy_id: row.get(1)?,
        copy_name: row.get(2)?,
        state: row.get(3)?,
        index_id: row.get(4)?,
        schema: row.get::<_, i64>(5)? as u32,
        dirs: row.get::<_, i64>(6)? as u64,
        files: row.get::<_, i64>(7)? as u64,
        entries: row.get::<_, i64>(8)? as u64,
        bytes: row.get::<_, i64>(9)? as u64,
        indexed_at_unix: row.get::<_, Option<i64>>(10)?.map(|v| v as u64),
        error: row.get(11)?,
    })
}

fn ensure_protections_columns(conn: &Connection) -> Result<(), PmError> {
    let mut stmt = conn.prepare("PRAGMA table_info(protections)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|name| name == "protection_type") {
        conn.execute_batch(
            "ALTER TABLE protections ADD COLUMN protection_type TEXT NOT NULL DEFAULT 'fileset'",
        )?;
    }
    if !columns.iter().any(|name| name == "auto_index") {
        conn.execute_batch(
            "ALTER TABLE protections ADD COLUMN auto_index INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    Ok(())
}

fn map_host(row: &rusqlite::Row<'_>) -> rusqlite::Result<Host> {
    Ok(Host {
        id: row.get(0)?,
        name: row.get(1)?,
        address: row.get(2)?,
        agent_url: row.get(3)?,
        status: row.get(4)?,
        hostname: row.get(5)?,
        os: row.get(6)?,
        os_version: row.get(7)?,
        arch: row.get(8)?,
        cpu_model: row.get(9)?,
        cpu_count: row.get::<_, i64>(10)? as u32,
        memory_bytes: row.get::<_, i64>(11)? as u64,
        created_at_unix: row.get::<_, i64>(12)? as u64,
    })
}

fn ensure_hosts_columns(conn: &Connection) -> Result<(), PmError> {
    let mut stmt = conn.prepare("PRAGMA table_info(hosts)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    for (name, definition) in [
        ("hostname", "TEXT NOT NULL DEFAULT ''"),
        ("os", "TEXT NOT NULL DEFAULT ''"),
        ("os_version", "TEXT NOT NULL DEFAULT ''"),
        ("arch", "TEXT NOT NULL DEFAULT ''"),
        ("cpu_model", "TEXT NOT NULL DEFAULT ''"),
        ("cpu_count", "INTEGER NOT NULL DEFAULT 0"),
        ("memory_bytes", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !columns.iter().any(|column| column == name) {
            conn.execute_batch(&format!("ALTER TABLE hosts ADD COLUMN {name} {definition}"))?;
        }
    }
    Ok(())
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
                },
            )
            .unwrap();
        assert_eq!(host.name, "agent-2");
        assert_eq!(
            pm.set_host_status(&host.id, "online").unwrap().status,
            "online"
        );

        let protection = pm
            .create_protection(CreateProtection {
                host_id: host.id.clone(),
                name: "data".into(),
                protection_type: "fileset".into(),
                source: "/data".into(),
                target: "/backup".into(),
                format: "common".into(),
                retention_secs: Some(3600),
                enabled: true,
                auto_index: false,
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
        assert_eq!(pm.due_slas(i64::MAX as u64).unwrap()[0].id, sla.id);

        pm.mark_sla_run(&sla.id, now_unix()).unwrap();
        assert!(pm.due_slas(now_unix()).unwrap().is_empty());
    }

    #[test]
    fn job_state_updates() {
        let pm = store();
        pm.record_job("job-1", "prot-1", "backup", "starting")
            .unwrap();
        pm.update_job("job-1", "completed", "done").unwrap();
        let job = pm.get_job("job-1").unwrap();
        assert_eq!(job.state, "completed");
        assert_eq!(job.message, "done");
    }

    #[test]
    fn job_events_roundtrip_in_order() {
        let pm = store();
        pm.record_job_with_context(
            "job-1",
            "prot-1",
            "",
            "/data",
            "http://127.0.0.1:3900",
            "backup",
            "running",
        )
        .unwrap();
        pm.append_job_event(
            "job-1",
            "2026-12-07T11:00:00Z",
            "job_started",
            &serde_json::json!({"source": "/data"}),
            0,
        )
        .unwrap();
        pm.append_job_event(
            "job-1",
            "2026-12-07T11:01:00Z",
            "scan_completed",
            &serde_json::json!({"files": 2}),
            0,
        )
        .unwrap();
        let events = pm.list_job_events("job-1").unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].label, "job_started");
        assert_eq!(events[1].params["files"], 2);
        assert_eq!(
            pm.get_job("job-1").unwrap().agent_url,
            "http://127.0.0.1:3900"
        );
    }

    #[test]
    fn update_and_delete_protection_and_sla() {
        let pm = store();
        let host = pm
            .create_host(CreateHost {
                name: "agent-1".into(),
                address: String::new(),
                agent_url: "http://127.0.0.1:3900".into(),
            })
            .unwrap();
        let host = pm
            .update_host(
                &host.id,
                UpdateHost {
                    name: Some("agent-2".into()),
                    address: Some("10.0.0.2".into()),
                    agent_url: None,
                },
            )
            .unwrap();
        assert_eq!(host.name, "agent-2");
        assert_eq!(
            pm.set_host_status(&host.id, "online").unwrap().status,
            "online"
        );

        let protection = pm
            .create_protection(CreateProtection {
                host_id: host.id.clone(),
                name: "data".into(),
                protection_type: "fileset".into(),
                source: "/data".into(),
                target: "/backup".into(),
                format: "common".into(),
                retention_secs: Some(10),
                enabled: true,
                auto_index: false,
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
                        protection_type: None,
                        source: None,
                        target: None,
                        format: None,
                        retention_secs: None,
                        enabled: None,
                        auto_index: None,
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
                interval_secs: 60,
                enabled: true,
                start_immediately: false,
            })
            .unwrap();
        let sla = pm
            .update_sla(
                &sla.id,
                UpdateSla {
                    interval_secs: Some(120),
                    enabled: Some(false),
                },
            )
            .unwrap();
        assert_eq!(sla.interval_secs, 120);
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
                interval_secs: 60,
                enabled: true,
                start_immediately: false,
            })
            .is_err());
    }

    #[test]
    fn user_login_session_and_rbac_guards() {
        let pm = store();
        let admin = pm
            .create_user(CreateUser {
                username: "admin".into(),
                password: "password123".into(),
                role: Role::Admin,
                enabled: true,
            })
            .unwrap();
        assert!(pm.authenticate("admin", "wrong").unwrap().is_none());
        assert_eq!(
            pm.authenticate("admin", "password123").unwrap().unwrap().id,
            admin.id
        );

        let token = pm.create_session(&admin.id, 3600).unwrap();
        assert_eq!(pm.session_user(&token).unwrap().unwrap().id, admin.id);
        pm.delete_session(&token).unwrap();
        assert!(pm.session_user(&token).unwrap().is_none());

        let viewer = pm
            .create_user(CreateUser {
                username: "viewer".into(),
                password: "password123".into(),
                role: Role::Viewer,
                enabled: true,
            })
            .unwrap();
        assert_eq!(pm.list_users().unwrap().len(), 2);
        assert!(pm
            .update_user(
                &admin.id,
                UpdateUser {
                    password: None,
                    role: Some(Role::Viewer),
                    enabled: Some(true),
                }
            )
            .is_err());
        assert!(pm.delete_user(&admin.id).is_err());
        pm.delete_user(&viewer.id).unwrap();
        assert_eq!(pm.list_users().unwrap().len(), 1);
    }

    #[test]
    fn bootstrap_admin_is_one_shot_and_hashes_password() {
        let pm = store();
        let generated = pm.bootstrap_admin("admin", None).unwrap();
        assert!(generated.is_some());
        assert!(pm
            .bootstrap_admin("admin", Some("password123"))
            .unwrap()
            .is_none());
        let user = pm.get_user(&pm.list_users().unwrap()[0].id).unwrap();
        assert_eq!(user.role, Role::Admin);
    }
}
