import { useEffect, useState } from 'react'
import Box from '@mui/material/Box'
import Chip from '@mui/material/Chip'
import LinearProgress from '@mui/material/LinearProgress'
import Stack from '@mui/material/Stack'
import Typography from '@mui/material/Typography'
import CheckCircleIcon from '@mui/icons-material/CheckCircle'
import CircleOutlinedIcon from '@mui/icons-material/CircleOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { JobEvent, JobRecord, TaskSnapshot } from '../api/types'
import { StatusChip } from './StatusChip'
import { isTerminalJobState, normalizeJobState } from '../utils'

const active = new Set(['pending', 'running'])
const phaseProgress = [0, 12, 32, 78, 94]

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`
}

function eventTime(at: string) {
  const date = new Date(at)
  if (Number.isNaN(date.getTime())) return at
  return date.toLocaleTimeString([], { hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit' })
}

function eventNumber(value: unknown) {
  return typeof value === 'number' ? value : Number(value ?? 0) || 0
}

function eventShape(event: JobEvent) {
  const params = event.params ?? {}
  return {
    source: String(params.source ?? ''),
    target: String(params.target ?? ''),
    format: String(params.format ?? ''),
    copy_uuid: String(params.copy_uuid ?? ''),
    copy_name: String(params.copy_name ?? ''),
    message: String(params.message ?? ''),
    policy: String(params.policy ?? ''),
    copy_source: String(params.copy_source ?? ''),
    mount_point: String(params.mount_point ?? ''),
    subtask: String(params.subtask ?? ''),
    phase: String(params.phase ?? ''),
    files: eventNumber(params.files),
    dirs: eventNumber(params.dirs),
    bytes: formatBytes(eventNumber(params.bytes)),
    failed_files: eventNumber(params.failed_files),
    failed_dirs: eventNumber(params.failed_dirs),
    subtasks: eventNumber(params.subtasks),
    subtasks_ok: eventNumber(params.subtasks_ok),
    subtasks_failed: eventNumber(params.subtasks_failed),
  }
}

export function JobMonitor({ job }: { job: JobRecord }) {
  const { t } = useTranslation()
  const [events, setEvents] = useState<JobEvent[]>([])
  const [live, setLive] = useState<TaskSnapshot | null>(null)
  const jobState = normalizeJobState(job.state)
  const isActive = active.has(jobState)

  useEffect(() => {
    let cancelled = false
    const load = async () => {
      const [snapshot, jobEvents] = await Promise.all([
        api.getJobLive(job.id).catch(() => null),
        api.getJobEvents(job.id).catch(() => [] as JobEvent[]),
      ])
      if (!cancelled) {
        setLive(snapshot)
        setEvents(jobEvents)
      }
    }
    void load()
    const timer = isActive ? window.setInterval(() => void load(), 1200) : undefined
    return () => {
      cancelled = true
      if (timer) window.clearInterval(timer)
    }
  }, [job.id, isActive])

  const restoring = job.kind.includes('restore')
  const phase = restoring
    ? events.some((event) => event.label === 'restore_plan_completed' || event.label === 'restore_subtasks_started' || event.label === 'restore_progress')
      ? 2
      : events.some((event) => event.label === 'restore_started' || event.label === 'restore_prereq_completed')
        ? 1
        : 0
    : events.some((event) => event.label === 'backup_started')
      ? 3
      : events.some((event) => event.label === 'scan_started')
        ? 2
        : events.length > 0
          ? 1
          : 0
  const terminalState = isTerminalJobState(jobState)
  const progress = terminalState ? 100 : phaseProgress[Math.min(phase, 4)] || (isActive ? 6 : 0)
  const liveStats = live?.stats.type === 'transfer' ? live.stats : null
  const files = liveStats?.total_files ?? 0
  const bytes = liveStats?.total_bytes ?? 0
  const failed = liveStats?.failed_files ?? 0
  const subtasks = liveStats?.subtasks_ok ?? 0
  const phases = [
    t('jobs.phasePrereq'),
    restoring ? t('jobs.phaseRestore') : t('jobs.phaseScan'),
    t('jobs.phaseSubtasks'),
    t('jobs.phasePost'),
  ]

  return (
    <Stack spacing={2}>
      <Box>
        <Box sx={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', mb: 1 }}>
          <Typography fontWeight={700}>{t('jobs.progress')}</Typography>
          <StatusChip status={jobState} />
        </Box>
        <LinearProgress
          variant={isActive && phase === 0 ? 'indeterminate' : 'determinate'}
          value={progress}
          sx={{ height: 8, borderRadius: 99 }}
        />
        <Typography variant="caption" color="text.secondary" sx={{ mt: 0.7, display: 'block' }}>
          {terminalState ? `${progress}%` : `${Math.min(progress, 99)}% · ${job.message || t('jobs.running')}`}
        </Typography>
      </Box>

      <Box sx={{ display: 'grid', gridTemplateColumns: 'repeat(4, minmax(0, 1fr))', gap: 1 }}>
        {phases.map((label, index) => {
          const number = index + 1
          const done = terminalState || phase > number
          const current = !terminalState && phase === number
          return (
            <Box
              key={label}
              sx={{
                border: 1,
                borderColor: current ? 'primary.main' : 'divider',
                borderRadius: 2,
                p: 1.2,
                bgcolor: current ? 'action.selected' : 'transparent',
              }}
            >
              <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.6 }}>
                {done ? (
                  <CheckCircleIcon sx={{ fontSize: 15, color: 'success.main' }} />
                ) : current ? (
                  <CircleOutlinedIcon sx={{ fontSize: 15, color: 'primary.main' }} />
                ) : (
                  <CircleOutlinedIcon sx={{ fontSize: 15, color: 'text.disabled' }} />
                )}
                <Typography variant="caption" fontWeight={700} noWrap>
                  {label}
                </Typography>
              </Box>
            </Box>
          )
        })}
      </Box>

      {(files > 0 || bytes > 0 || subtasks > 0) && (
        <Box sx={{ display: 'flex', gap: 0.8, flexWrap: 'wrap' }}>
          <Chip size="small" label={`${t('jobs.files')}: ${files}`} />
          <Chip size="small" label={`${t('jobs.bytes')}: ${formatBytes(bytes)}`} />
          <Chip size="small" label={`${t('jobs.subtasks')}: ${subtasks}`} />
          {failed > 0 && <Chip size="small" color="error" label={`${t('jobs.failed')}: ${failed}`} />}
        </Box>
      )}

      <Box>
        <Box sx={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', mb: 1 }}>
          <Typography fontWeight={700}>{t('jobs.events')}</Typography>
          <Typography variant="caption" color="text.secondary">
            {events.length ? t('jobs.eventsCount', { count: events.length }) : ''}
          </Typography>
        </Box>
        {events.length === 0 ? (
          <Typography variant="body2" color="text.secondary" sx={{ py: 1 }}>
            {t('jobs.noEvents')}
          </Typography>
        ) : (
          <Stack
            spacing={0}
            sx={{
              border: 1,
              borderColor: 'divider',
              borderRadius: 2,
              maxHeight: 320,
              overflow: 'auto',
              px: 1.5,
              py: 1,
            }}
          >
            {events.map((event) => {
              const values = eventShape(event)
              const failed = event.level === -1 || (event.level === 0 && event.label.includes('failed'))
              const warning = event.level === 1
              const completed = event.level === 0 && event.label.includes('completed')
              return (
                <Box
                  key={event.seq}
                  sx={{
                    display: 'grid',
                    gridTemplateColumns: '76px 18px minmax(0, 1fr)',
                    alignItems: 'start',
                    py: 0.65,
                  }}
                >
                  <Typography variant="caption" color="text.secondary" sx={{ pt: 0.15 }}>
                    {eventTime(event.at)}
                  </Typography>
                  <Box sx={{ display: 'flex', justifyContent: 'center', pt: 0.55 }}>
                    <Box
                      sx={{
                        width: 8,
                        height: 8,
                        borderRadius: '50%',
                        bgcolor: failed ? 'error.main' : warning ? 'warning.main' : completed ? 'success.main' : 'primary.main',
                      }}
                    />
                  </Box>
                  <Typography
                    variant="body2"
                    color={failed ? 'error.main' : warning ? 'warning.dark' : 'text.primary'}
                    sx={{ lineHeight: 1.55, fontWeight: failed || warning ? 700 : 400 }}
                  >
                    {t(`jobs.eventLabels.${event.label}`, {
                      defaultValue: event.label,
                      ...values,
                    })}
                  </Typography>
                </Box>
              )
            })}
          </Stack>
        )}
      </Box>

    </Stack>
  )
}
