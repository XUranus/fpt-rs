const NAME_RE = /^[\p{L}\p{N}][\p{L}\p{N} ._()@-]*$/u
const HOSTNAME_RE = /^(?=.{1,253}$)([a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)(\.[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*\.?$/

function controlChars(value: string) {
  return /[\u0000-\u001f\u007f]/.test(value)
}

export function validateDisplayName(value: string): string | null {
  const name = value.trim()
  if (name.length < 2) return 'validation.nameShort'
  if (name.length > 64) return 'validation.nameLong'
  if (controlChars(name) || !NAME_RE.test(name)) return 'validation.nameChars'
  return null
}

export function validateProtectionName(value: string): string | null {
  const name = value.trim()
  if (name.length < 2) return 'validation.nameShort'
  if (name.length > 128) return 'validation.nameLong'
  if (controlChars(name) || !NAME_RE.test(name)) return 'validation.nameChars'
  return null
}

export function validateAddress(value: string): string | null {
  const address = value.trim()
  if (!address) return null
  const ipv4 = address.split('.')
  if (ipv4.length === 4 && ipv4.every((part) => /^\d+$/.test(part))) {
    return ipv4.every((part) => Number(part) <= 255) ? null : 'validation.address'
  }
  if (address.includes(':')) {
    try {
      const url = new URL(`http://[${address}]`)
      return url.hostname ? null : 'validation.address'
    } catch {
      return 'validation.address'
    }
  }
  return HOSTNAME_RE.test(address) ? null : 'validation.address'
}

export function validateAgentUrl(value: string): string | null {
  const raw = value.trim()
  if (!raw) return 'validation.agentUrlRequired'
  let url: URL
  try {
    url = new URL(raw)
  } catch {
    return 'validation.agentUrl'
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return 'validation.agentUrlScheme'
  if (url.username || url.password) return 'validation.agentUrlCredentials'
  if (!url.hostname) return 'validation.agentUrl'
  if (url.search || url.hash) return 'validation.agentUrlQuery'
  if (url.pathname !== '/' && url.pathname !== '') return 'validation.agentUrlPath'
  return null
}

export function validateLocation(
  value: string,
  required: boolean,
): string | null {
  const raw = value.trim()
  if (!raw) return required ? 'validation.locationRequired' : null
  if (controlChars(raw)) return 'validation.location'
  if (raw.startsWith('nfs://') || raw.startsWith('smb://') || raw.startsWith('cifs://')) {
    try {
      const url = new URL(raw)
      if (!url.hostname || url.pathname === '/' || !url.pathname) return 'validation.location'
      return null
    } catch {
      return 'validation.location'
    }
  }
  if (raw.includes('://')) return 'validation.locationScheme'
  const windowsDrive = /^[a-zA-Z]:[\\/]/.test(raw)
  return raw.startsWith('/') || windowsDrive ? null : 'validation.locationAbsolute'
}

export function validateRetentionDays(value: string): string | null {
  if (!value.trim()) return null
  if (!/^\d+$/.test(value.trim())) return 'validation.retention'
  const days = Number(value)
  if (days < 1 || days > 36_500) return 'validation.retention'
  return null
}

export function validateScheduleAmount(value: string): string | null {
  if (!value.trim() || !/^\d+$/.test(value.trim())) return 'validation.interval'
  const amount = Number(value)
  if (amount < 1 || amount > 876_000) return 'validation.interval'
  return null
}

function comparablePath(path: string) {
  let value = path.replace(/\\/g, '/')
  while (value.length > 1 && value.endsWith('/')) value = value.slice(0, -1)
  return value
}

function containsPath(parent: string, child: string) {
  if (parent === child) return true
  if (parent === '/') return child.startsWith('/')
  return child.startsWith(`${parent}/`)
}

export function findPathConflict(paths: string[], candidate: string): string | null {
  const next = comparablePath(candidate.trim())
  for (const path of paths) {
    const current = comparablePath(path)
    if (containsPath(current, next) || containsPath(next, current)) return path
  }
  return null
}
