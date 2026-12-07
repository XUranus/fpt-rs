import { platform } from '../platform'
import type {
  BackupGroup,
  CreateBackupTask,
  CreateHost,
  CreateProtection,
  CreateSla,
  CreateUser,
  AgentCheck,
  Host,
  JobEvent,
  JobRecord,
  LoginResponse,
  Protection,
  SessionUser,
  FsListing,
  Sla,
  SystemInfo,
  TaskSnapshot,
  UpdateHost,
  UpdateProtection,
  UpdateSla,
  UpdateUser,
  User,
} from './types'

export class ApiError extends Error {
  status: number

  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

let unauthorizedHandler: (() => void) | null = null

export function onUnauthorized(handler: (() => void) | null) {
  unauthorizedHandler = handler
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const text = await requestText(path, init)
  if (!text) return undefined as T
  return JSON.parse(text) as T
}

async function requestText(path: string, init: RequestInit = {}): Promise<string> {
  const headers = new Headers(init.headers)
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json')
  }
  const token = platform.tokenStore.get()
  if (token) headers.set('Authorization', `Bearer ${token}`)

  const response = await fetch(`${platform.apiBaseUrl}${path}`, { ...init, headers })
  if (response.status === 401) {
    unauthorizedHandler?.()
  }
  if (!response.ok) {
    let message = response.statusText || `HTTP ${response.status}`
    try {
      const body = (await response.json()) as { error?: string }
      if (body.error) message = body.error
    } catch {
      // Keep the HTTP status text when the body is not JSON.
    }
    throw new ApiError(response.status, message)
  }
  if (response.status === 204) return ''
  return response.text()
}

const json = (body: unknown): RequestInit => ({
  body: JSON.stringify(body),
})

export const api = {
  login: (username: string, password: string) =>
    request<LoginResponse>('/auth/login', {
      method: 'POST',
      ...json({ username, password }),
    }),
  me: () => request<SessionUser>('/auth/me'),
  logout: () => request<{ ok: boolean }>('/auth/logout', { method: 'POST' }),

  systemInfo: () => request<SystemInfo>('/pm/system'),
  listHosts: () => request<Host[]>('/pm/hosts'),
  getHost: (id: string) => request<Host>(`/pm/hosts/${id}`),
  createHost: (body: CreateHost) =>
    request<Host>('/pm/hosts', { method: 'POST', ...json(body) }),
  updateHost: (id: string, body: UpdateHost) =>
    request<Host>(`/pm/hosts/${id}`, { method: 'PUT', ...json(body) }),
  deleteHost: (id: string) => request<{ deleted: string }>(`/pm/hosts/${id}`, { method: 'DELETE' }),
  checkHost: (id: string) => request<AgentCheck>(`/pm/hosts/${id}/check`, { method: 'POST' }),
  probeAgent: (agent_url: string) =>
    request<AgentCheck>('/pm/agent/probe', { method: 'POST', ...json({ agent_url }) }),

  listProtections: () => request<Protection[]>('/pm/protections'),
  getProtection: (id: string) => request<Protection>(`/pm/protections/${id}`),
  createProtection: (body: CreateProtection) =>
    request<Protection>('/pm/protections', { method: 'POST', ...json(body) }),
  updateProtection: (id: string, body: UpdateProtection) =>
    request<Protection>(`/pm/protections/${id}`, { method: 'PUT', ...json(body) }),
  deleteProtection: (id: string) =>
    request<{ deleted: string }>(`/pm/protections/${id}`, { method: 'DELETE' }),
  triggerBackup: (id: string) =>
    request<unknown>(`/pm/protections/${id}/backup`, { method: 'POST' }),
  createBackupTask: (body: CreateBackupTask) =>
    request<BackupGroup>('/pm/backups', { method: 'POST', ...json(body) }),

  listSlas: () => request<Sla[]>('/pm/slas'),
  getSla: (id: string) => request<Sla>(`/pm/slas/${id}`),
  createSla: (body: CreateSla) => request<Sla>('/pm/slas', { method: 'POST', ...json(body) }),
  updateSla: (id: string, body: UpdateSla) =>
    request<Sla>(`/pm/slas/${id}`, { method: 'PUT', ...json(body) }),
  deleteSla: (id: string) => request<{ deleted: string }>(`/pm/slas/${id}`, { method: 'DELETE' }),

  listJobs: () => request<JobRecord[]>('/pm/jobs'),
  getJob: (id: string) => request<JobRecord>(`/pm/jobs/${id}`),
  getJobLogs: (id: string) => requestText(`/pm/jobs/${id}/logs`),
  getJobEvents: (id: string) => request<JobEvent[]>(`/pm/jobs/${id}/events`),
  getJobLive: (id: string) => request<TaskSnapshot>(`/pm/jobs/${id}/live`),
  exportJobLogs: async (ids: string[]) => {
    const headers = new Headers({ 'Content-Type': 'application/json' })
    const token = platform.tokenStore.get()
    if (token) headers.set('Authorization', `Bearer ${token}`)
    const response = await fetch(`${platform.apiBaseUrl}/pm/jobs/export`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ ids }),
    })
    if (response.status === 401) unauthorizedHandler?.()
    if (!response.ok) {
      let message = response.statusText || `HTTP ${response.status}`
      try {
        const body = (await response.json()) as { error?: string }
        if (body.error) message = body.error
      } catch {
        // Keep the status text.
      }
      throw new ApiError(response.status, message)
    }
    return response.blob()
  },
  browseHost: (hostId: string, path: string) =>
    request<FsListing>(`/pm/hosts/${hostId}/browse?path=${encodeURIComponent(path)}`),

  listUsers: () => request<User[]>('/pm/users'),
  createUser: (body: CreateUser) =>
    request<User>('/pm/users', { method: 'POST', ...json(body) }),
  updateUser: (id: string, body: UpdateUser) =>
    request<User>(`/pm/users/${id}`, { method: 'PUT', ...json(body) }),
  deleteUser: (id: string) => request<{ deleted: string }>(`/pm/users/${id}`, { method: 'DELETE' }),
}
