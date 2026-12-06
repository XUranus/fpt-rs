import { useEffect, useMemo, useRef, useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Chip from '@mui/material/Chip'
import LinearProgress from '@mui/material/LinearProgress'
import Stack from '@mui/material/Stack'
import Typography from '@mui/material/Typography'
import CheckCircleIcon from '@mui/icons-material/CheckCircle'
import CircleOutlinedIcon from '@mui/icons-material/CircleOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { JobRecord, TaskSnapshot } from '../api/types'
import { formatUnix } from '../utils'
import { StatusChip } from './StatusChip'

const terminal = new Set(['completed', 'failed', 'killed', 'stopped'])
const active = new Set(['created', 'starting', 'running', 'stopping'])
const phaseProgress = [0, 12, 32, 78, 94]

function phaseFromLogs(logs: string) {
  const matches = [...logs.matchAll(/===\s*Phase\s+(\d)[^=]*===/g)]
  if (matches.length === 0) return 0
  return Number(matches[matches.length - 1][1])
}

function statsFromLogs(logs: string) {
  let files = 0
  let bytes = 0
  let failed = 0
  let subtasks = 0
  for (const match of logs.matchAll(/complete:\s*(\d+)\s+files,\s*(\d+)\s+bytes,\s*(\d+)\s+dirs,\s*(\d+)\s+failed/g)) {
    files += Number(match[1])
    bytes += Number(match[2])
    failed += Number(match[4])
    subtasks += 1
  }
  const started = [...logs.matchAll(/Subtask .* starting/g)].length
  return { files, bytes, failed, subtasks: Math.max(subtasks, started) }
}

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`
}

export function JobMonitor({ job }: { job: JobRecord }) {
  const { t } = useTranslation()
  const [logs, setLogs] = useState('')
  const [live, setLive] = useState<TaskSnapshot | null>(null)
  const [logError, setLogError] = useState<string | null>(null)
  const logRef = useRef<HTMLPreElement | null>(null)
  const isActive = active.has(job.state)

  useEffect(() => {
    let cancelled = false
    const load = async () => {
      try {
        const [text, snapshot] = await Promise.all([
          api.getJobLogs(job.id),
          api.getJobLive(job.id).catch(() => null),
        ])
        if (!cancelled) {
          setLogs(text)
          setLive(snapshot)
          setLogError(null)
        }
      } catch (err) {
        if (!cancelled) setLogError(err instanceof Error ? err.message : String(err))
      }
    }
    void load()
    const timer = isActive ? window.setInterval(() => void load(), 1200) : undefined
    return () => {
      cancelled = true
      if (timer) window.clearInterval(timer)
    }
  }, [job.id, isActive])

  useEffect(() => {
    if (logRef.current && isActive) {
      logRef.current.scrollTop = logRef.current.scrollHeight
    }
  }, [logs, isActive])

  const phase = phaseFromLogs(logs)
  const terminalState = terminal.has(job.state)
  const progress = terminalState ? 100 : phaseProgress[Math.min(phase, 4)] || (isActive ? 6 : 0)
  const parsed = useMemo(() => statsFromLogs(logs), [logs])
  const liveStats = live?.stats.type === 'transfer' ? live.stats : null
  const files = liveStats?.total_files ?? parsed.files
  const bytes = liveStats?.total_bytes ?? parsed.bytes
  const failed = liveStats?.failed_files ?? parsed.failed
  const subtasks = liveStats?.subtasks_ok ?? parsed.subtasks
  const phases = [
    t('jobs.phasePrereq'),
    t('jobs.phaseScan'),
    t('jobs.phaseSubtasks'),
    t('jobs.phasePost'),
  ]
  const visibleLogs = logs.split('\n').slice(-900).join('\n')

  return (
    <Stack spacing={2}>
      <Box>
        <Box sx={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', mb: 1 }}>
          <Typography fontWeight={700}>{t('jobs.progress')}</Typography>
          <StatusChip status={job.state} />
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
          <Typography fontWeight={700}>{t('jobs.log')}</Typography>
          {live?.started_at && (
            <Typography variant="caption" color="text.secondary">
              {formatUnix(Math.floor(Date.parse(live.started_at) / 1000))}
            </Typography>
          )}
        </Box>
        {logError && <Alert severity="error" sx={{ mb: 1 }}>{logError}</Alert>}
        <Box
          component="pre"
          ref={logRef}
          sx={{
            m: 0,
            p: 1.5,
            minHeight: 180,
            maxHeight: 360,
            overflow: 'auto',
            borderRadius: 2,
            bgcolor: '#07101d',
            color: '#a7f3d0',
            fontSize: 11.5,
            lineHeight: 1.55,
            whiteSpace: 'pre-wrap',
            wordBreak: 'break-word',
          }}
        >
          {visibleLogs || t('jobs.noLogs')}
        </Box>
      </Box>
    </Stack>
  )
}
