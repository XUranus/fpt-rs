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
  hosts_total: number
  hosts_online: number
}

export type Protection = {
  id: string
  host_id: string
  name: string
  source: string
  target: string
  format: string
  retention_secs: number | null
  enabled: boolean
  created_at_unix: number
}

export type CreateProtection = {
  host_id: string
  name: string
  source: string
  target?: string
  format?: string
  retention_secs?: number | null
  enabled?: boolean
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
}

export type JobRecord = {
  id: string
  protection_id: string
  group_id: string
  source: string
  agent_url: string
  format: string
  copy_type: string
  kind: string
  state: string
  message: string
  created_at_unix: number
  updated_at_unix: number
}

export type JobEvent = {
  seq: number
  at: string
  label: string
  params: Record<string, unknown>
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
