const TIMEZONE_KEY = 'fpt.pm.timezone'
let activeTimeZone = typeof window === 'undefined' ? '' : window.localStorage.getItem(TIMEZONE_KEY) ?? ''

export function getActiveTimeZone() {
  return activeTimeZone
}

export function setActiveTimeZone(timeZone: string) {
  activeTimeZone = timeZone
  if (typeof window !== 'undefined') {
    if (timeZone) window.localStorage.setItem(TIMEZONE_KEY, timeZone)
    else window.localStorage.removeItem(TIMEZONE_KEY)
    window.dispatchEvent(new Event('fpt-timezone-changed'))
  }
}

export function formatUnix(unix?: number | null) {
  if (!unix) return '—'
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'short',
    ...(activeTimeZone ? { timeZone: activeTimeZone } : {}),
  }).format(new Date(unix * 1000))
}

export function formatRelative(unix?: number | null) {
  if (!unix) return '—'
  const delta = unix * 1000 - Date.now()
  const abs = Math.abs(delta)
  const formatter = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' })
  if (abs < 60_000) return formatter.format(Math.round(delta / 1000), 'second')
  if (abs < 3_600_000) return formatter.format(Math.round(delta / 60_000), 'minute')
  if (abs < 86_400_000) return formatter.format(Math.round(delta / 3_600_000), 'hour')
  return formatter.format(Math.round(delta / 86_400_000), 'day')
}

export function formatDuration(seconds?: number | null) {
  if (!seconds) return '—'
  if (seconds % 86_400 === 0) {
    const days = seconds / 86_400
    return `${days}d`
  }
  if (seconds % 3_600 === 0) return `${seconds / 3_600}h`
  return `${Math.round(seconds / 60)}m`
}

export function errorMessage(err: unknown) {
  return err instanceof Error ? err.message : String(err)
}

export function normalizeJobState(state: string) {
  switch (state.toLowerCase()) {
    case 'created':
    case 'starting':
    case 'pending':
      return 'pending'
    case 'running':
    case 'stopping':
      return 'running'
    case 'completed':
    case 'succeed':
      return 'succeed'
    case 'partial_succeed':
      return 'partial_succeed'
    case 'failed':
    case 'killed':
    case 'stopped':
      return 'failed'
    default:
      return state.toLowerCase()
  }
}

export function isTerminalJobState(state: string) {
  return ['succeed', 'failed', 'partial_succeed'].includes(normalizeJobState(state))
}
