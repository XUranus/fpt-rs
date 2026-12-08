export type Role = 'viewer' | 'operator' | 'admin'

export type SessionUser = {
  id: string
  username: string
  role: Role
  enabled: boolean
}

export type LoginResponse = {
  token: string
  user: SessionUser
}

export type Host = {
  id: string
  name: string
  address: string
  agent_url: string
  status: string
  hostname: string
  os: string
  os_version: string
  arch: string
  cpu_model: string
  cpu_count: number
  memory_bytes: number
  created_at_unix: number
}

export type CreateHost = Pick<Host, 'name' | 'address' | 'agent_url'>
export type UpdateHost = Partial<CreateHost>

export type AgentSystemInfo = {
  hostname: string
  os: string
  os_version: string
  arch: string
  cpu_model: string
  cpu_count: number
  memory_bytes: number
}

export type AgentCheck = {
  ok: boolean
  status: string
  latency_ms: number
  tasks: number | null
  error: string | null
  system?: AgentSystemInfo | null
}

export type SystemInfo = {
  mode: 'standalone' | 'distributed'
  version: string
  protect_server_url: string
  public_url: string
  manager_host: string
  manager_port: number
  database_type: string
  database_path: string
  database_size_bytes: number
  ui_dir: string
  session_ttl_secs: number
  sla_tick_secs: number
  hosts_total: number
  hosts_online: number
}

export type Protection = {
  id: string
  host_id: string
  name: string
  protection_type: string
  source: string
  target: string
  format: string
  retention_secs: number | null
  enabled: boolean
  auto_index: boolean
  created_at_unix: number
}

export type CreateProtection = {
  host_id: string
  name: string
  protection_type?: string
  source: string
  target?: string
  format?: string
  retention_secs?: number | null
  enabled?: boolean
  auto_index?: boolean
}

export type UpdateProtection = Partial<CreateProtection>

export type Sla = {
  id: string
  protection_id: string
  interval_secs: number
  enabled: boolean
  last_run_unix: number | null
  next_run_unix: number
  created_at_unix: number
}

export type CreateSla = {
  protection_id: string
  interval_secs: number
  enabled?: boolean
  start_immediately?: boolean
}

export type UpdateSla = {
  interval_secs?: number
  enabled?: boolean
}

export type CreateBackupTask = {
  host_id: string
  paths: string[]
  target?: string
  format?: string
  retention_secs?: number | null
  verify?: boolean
  hardlink?: boolean
  delete?: boolean
  mtime?: boolean
  sync?: boolean
  create_index?: boolean
}

export type JobRecord = {
  id: string
  protection_id: string
  group_id: string
  source: string
  agent_url: string
  format: string
  copy_type: string
  mount_point: string
  kind: string
  state: string
  message: string
  created_at_unix: number
  updated_at_unix: number
}

export type CopyRecord = {
  lease_id: string
  copy_id: string
  copy_name: string
  protection_id: string
  job_id: string
  source_path: string
  format: string
  copy_type: string
  state: string
  created_at_unix: number
  retention_until_unix: number | null
  index_state: string
  index_entries: number
  indexed_at_unix: number | null
  index_error: string
}

export type RestoreCopyRequest = {
  target_mode: 'original' | 'new'
  target?: string
  policy: 'replace' | 'skip' | 'newer'
  paths?: string[]
}

export type CopyIndexStatus = {
  schema?: number
  state?: string
  index_id?: string
  copy_uuid?: string
  source?: string
  format?: string
  tree?: string
  backend?: string
  created_at_unix?: number
  dirs?: number
  files?: number
  entries?: number
  bytes?: number
  error?: string
}

export type CopyTreeEntry = {
  name: string
  path: string
  kind: 'file' | 'dir' | 'symlink' | 'special'
  size: number
  mtime: number
  has_children: boolean
}

export type CopyTreeListing = {
  path: string
  parent: string | null
  entries: CopyTreeEntry[]
  next_cursor: string | null
}

export type MountRecord = {
  job_id: string
  mount_point: string
  copy_name: string
  protection_id: string
  agent_url: string
  state: string
}

export type JobEvent = {
  seq: number
  at: string
  label: string
  params: Record<string, unknown>
  level: number
}

export type User = SessionUser & {
  created_at_unix: number
  updated_at_unix: number
}

export type CreateUser = {
  username: string
  password: string
  role: Role
  enabled?: boolean
}

export type UpdateUser = {
  password?: string
  role?: Role
  enabled?: boolean
}


export type BackupTaskRef = {
  uuid: string
  source: string
}

export type BackupGroup = {
  group_id: string
  tasks: BackupTaskRef[]
}

export type FsEntry = {
  name: string
  path: string
  kind: 'file' | 'dir'
  is_symlink: boolean
  size: number | null
  modified_unix: number | null
}

export type FsListing = {
  path: string
  parent: string | null
  entries: FsEntry[]
}

export type TaskStats =
  | { type: 'none' }
  | {
      type: 'transfer'
      total_files: number
      total_dirs: number
      total_bytes: number
      failed_files: number
      failed_dirs: number
      subtasks_ok: number
      subtasks_failed: number
    }

export type TaskSnapshot = {
  uuid: string
  kind: string
  state: string
  message: string | null
  pid: number | null
  created_at: string
  started_at: string | null
  finished_at: string | null
  exit_code: number | null
  stats: TaskStats
}
