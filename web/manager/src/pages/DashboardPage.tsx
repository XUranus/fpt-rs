import { useEffect, useRef, useState } from 'react'
import Box from '@mui/material/Box'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Chip from '@mui/material/Chip'
import Divider from '@mui/material/Divider'
import Typography from '@mui/material/Typography'
import CheckCircleOutlinedIcon from '@mui/icons-material/CheckCircleOutlined'
import DnsOutlinedIcon from '@mui/icons-material/DnsOutlined'
import ScheduleOutlinedIcon from '@mui/icons-material/ScheduleOutlined'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import BoltOutlinedIcon from '@mui/icons-material/BoltOutlined'
import HubOutlinedIcon from '@mui/icons-material/HubOutlined'
import StorageOutlinedIcon from '@mui/icons-material/StorageOutlined'
import { Link } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { JobRecord, Sla, SystemInfo } from '../api/types'
import { PageHeader } from '../components/PageHeader'
import { StatusChip } from '../components/StatusChip'
import { ErrorBlock, LoadingBlock } from '../components/Feedback'
import { TopologyScene } from '../components/dashboard/TopologyScene'
import { DataCoreScene } from '../components/dashboard/DataCoreScene'
import { useApiData } from '../hooks/useApiData'
import { formatRelative, formatUnix } from '../utils'
import './dashboard-page.css'

const terminal = new Set(['completed', 'failed', 'killed', 'stopped'])

function useCountUp(target: number, duration = 900) {
  const [value, setValue] = useState(0)
  const previous = useRef(0)
  useEffect(() => {
    const from = previous.current
    const start = performance.now()
    let frame = 0
    const tick = (now: number) => {
      const progress = Math.min((now - start) / duration, 1)
      const eased = 1 - Math.pow(1 - progress, 3)
      setValue(Math.round(from + (target - from) * eased))
      if (progress < 1) frame = requestAnimationFrame(tick)
      else previous.current = target
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  }, [target, duration])
  return value
}

function HudStat({
  label,
  value,
  suffix,
  detail,
  icon,
}: {
  label: string
  value: number
  suffix?: string
  detail?: string
  icon: React.ReactNode
}) {
  const display = useCountUp(value)
  return (
    <Box className="hud-stat">
      <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 1 }}>
        <Typography sx={{ fontSize: 10, fontWeight: 800, letterSpacing: '0.12em', color: '#67e8f9', textTransform: 'uppercase' }}>
          {label}
        </Typography>
        <Box sx={{ color: '#5eead4', display: 'grid', placeItems: 'center', '& svg': { fontSize: 18 } }}>
          {icon}
        </Box>
      </Box>
      <Box sx={{ display: 'flex', alignItems: 'baseline', gap: 0.5, mt: 0.7 }}>
        <Typography className="hud-value" sx={{ fontSize: { xs: 26, md: 32 }, fontWeight: 800, color: '#f0fdfa' }}>
          {display}
        </Typography>
        {suffix && (
          <Typography sx={{ color: '#5eead4', fontWeight: 700, fontSize: 13 }}>{suffix}</Typography>
        )}
      </Box>
      <Typography sx={{ fontSize: 10.5, color: '#7dd3fc', mt: 0.25, minHeight: 15 }}>
        {detail ?? '\u00a0'}
      </Typography>
    </Box>
  )
}

function isLoopback(url: string) {
  try {
    const host = new URL(url).hostname
    return host === 'localhost' || host === '127.0.0.1' || host === '::1'
  } catch {
    return true
  }
}

function jobLabel(job: JobRecord) {
  return job.kind ? job.kind[0].toUpperCase() + job.kind.slice(1) : 'Job'
}

export function DashboardPage() {
  const { t } = useTranslation()
  const { data, loading, error } = useApiData(async () => {
    const [hosts, protections, slas, jobs, system] = await Promise.all([
      api.listHosts(),
      api.listProtections(),
      api.listSlas(),
      api.listJobs(),
      api.systemInfo(),
    ])
    return { hosts, protections, slas, jobs, system }
  })

  if (loading) return <LoadingBlock />
  if (error) return <ErrorBlock message={error} />

  const hosts = data?.hosts ?? []
  const protections = data?.protections ?? []
  const slas = data?.slas ?? []
  const jobs = data?.jobs ?? []
  const system = data?.system
  const activeJobs = jobs.filter((job) => !terminal.has(job.state))
  const finished = jobs.filter((job) => terminal.has(job.state))
  const successful = finished.filter((job) => job.state === 'completed')
  const successRate = finished.length ? Math.round((successful.length / finished.length) * 100) : 0
  const enabled = protections.filter((item) => item.enabled).length
  const onlineHosts = hosts.filter((host) => host.status === 'online').length
  const upcoming = [...slas]
    .filter((item) => item.enabled)
    .sort((a, b) => a.next_run_unix - b.next_run_unix)
    .slice(0, 5)
  const recent = [...jobs].sort((a, b) => b.created_at_unix - a.created_at_unix).slice(0, 6)
  const protectionName = (id: string) =>
    id ? protections.find((item) => item.id === id)?.name ?? id : t('jobs.manual')
  const fallbackMode = hosts.some((host) => !isLoopback(host.agent_url)) ? 'distributed' : 'standalone'
  const mode = (system?.mode ?? fallbackMode) as SystemInfo['mode']
  const lastJob = recent[0]
  const modeLabel = mode === 'distributed' ? t('dashboard.modeDistributed') : t('dashboard.modeStandalone')
  const modeHint =
    mode === 'distributed' ? t('dashboard.modeDistributedHint') : t('dashboard.modeStandaloneHint')

  return (
    <>
      <PageHeader title={t('dashboard.title')} subtitle={t('dashboard.subtitle')} />

      <Box className="command-deck">
        <Box className="command-deck-grid" />
        <Box sx={{ position: 'relative', zIndex: 1 }}>
          <Box
            sx={{
              display: 'flex',
              gap: 2,
              alignItems: { xs: 'flex-start', md: 'center' },
              justifyContent: 'space-between',
              flexDirection: { xs: 'column', md: 'row' },
            }}
          >
            <Box>
              <Box sx={{ display: 'flex', alignItems: 'center', gap: 1.2, flexWrap: 'wrap' }}>
                <span className="mode-badge">
                  <span className="mode-led" />
                  {modeLabel}
                </span>
                <Typography sx={{ fontSize: 10, letterSpacing: '0.18em', color: '#38bdf8', fontWeight: 800 }}>
                  {t('dashboard.commandCenter')} / {t('dashboard.systemOnline').toUpperCase()}
                </Typography>
              </Box>
              <Typography
                sx={{
                  mt: 1.2,
                  color: '#f0fdfa',
                  fontWeight: 800,
                  letterSpacing: '-0.04em',
                  fontSize: { xs: '1.7rem', md: '2.25rem' },
                }}
              >
                {t('dashboard.dataFlow')}
              </Typography>
              <Typography sx={{ color: '#7dd3fc', fontSize: 13, mt: 0.4 }}>
                {mode === 'distributed'
                  ? 'AGENTS → PROTECTSERVER → STORAGE'
                  : 'LOCAL ENGINE → STORAGE FABRIC'}
                {system?.version ? ` · PM ${system.version}` : ''}
              </Typography>
            </Box>
            <Box sx={{ display: 'flex', gap: 1, alignItems: 'center', flexWrap: 'wrap' }}>
              <Chip
                size="small"
                icon={<HubOutlinedIcon />}
                label={`${onlineHosts}/${hosts.length} ${t('dashboard.onlineAgents')}`}
                sx={{ color: '#a7f3d0', bgcolor: 'rgba(16,185,129,0.12)', border: 1, borderColor: 'rgba(94,234,212,0.25)' }}
              />
              <Chip
                size="small"
                icon={<BoltOutlinedIcon />}
                label={`${activeJobs.length} ${t('dashboard.activeFlows')}`}
                sx={{ color: '#fde68a', bgcolor: 'rgba(245,158,11,0.1)', border: 1, borderColor: 'rgba(251,191,36,0.25)' }}
              />
            </Box>
          </Box>

          <Box
            sx={{
              display: 'grid',
              gridTemplateColumns: { xs: '1fr', lg: 'minmax(0, 1.15fr) minmax(320px, 0.85fr)' },
              gap: 2,
              mt: 2.5,
              alignItems: 'stretch',
            }}
          >
            <DataCoreScene
              hosts={hosts}
              protections={protections.length}
              activeJobs={activeJobs.length}
              successRate={successRate}
              mode={mode}
            />
            <Box className="hud-grid hud-grid--side">
              <HudStat label={t('dashboard.hosts')} value={hosts.length} detail={t('dashboard.onlineCount', { count: onlineHosts })} icon={<DnsOutlinedIcon />} />
              <HudStat label={t('dashboard.protections')} value={protections.length} detail={t('dashboard.enabledProtections', { count: enabled })} icon={<ShieldOutlinedIcon />} />
              <HudStat label={t('dashboard.schedules')} value={slas.length} icon={<ScheduleOutlinedIcon />} />
              <HudStat label={t('dashboard.activeJobs')} value={activeJobs.length} icon={<BoltOutlinedIcon />} />
              <HudStat label={t('dashboard.successRate')} value={successRate} suffix="%" detail={`${successful.length}/${finished.length}`} icon={<CheckCircleOutlinedIcon />} />
            </Box>
          </Box>

          <Box
            sx={{
              display: 'grid',
              gridTemplateColumns: { xs: '1fr', lg: 'minmax(0, 1.55fr) minmax(300px, 0.75fr)' },
              gap: 2,
              mt: 2,
            }}
          >
            <Box>
              <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', mb: 1 }}>
                <Typography sx={{ fontSize: 10, fontWeight: 800, letterSpacing: '0.16em', color: '#67e8f9' }}>
                  {t('dashboard.topology').toUpperCase()}
                </Typography>
                <Typography sx={{ fontSize: 10, color: '#38bdf8' }}>
                  {mode === 'distributed' ? 'DISTRIBUTED MODE' : 'STANDALONE MODE'} · {hosts.length} NODES
                </Typography>
              </Box>
              <TopologyScene hosts={hosts} mode={mode} activeJobs={activeJobs.length} />
            </Box>

            <Box sx={{ display: 'grid', gap: 2, alignContent: 'start' }}>
              <Box className="deck-panel">
                <Box sx={{ display: 'flex', alignItems: 'center', gap: 1, mb: 1 }}>
                  <StorageOutlinedIcon sx={{ color: '#5eead4', fontSize: 19 }} />
                  <Typography sx={{ color: '#ccfbf1', fontWeight: 800, fontSize: 13 }}>
                    {t('dashboard.deploymentMode')}
                  </Typography>
                </Box>
                <Typography sx={{ color: '#f0fdfa', fontWeight: 800, fontSize: 18, letterSpacing: '0.04em' }}>
                  {modeLabel}
                </Typography>
                <Typography sx={{ color: '#7dd3fc', fontSize: 12.5, mt: 0.6, lineHeight: 1.6 }}>
                  {modeHint}
                </Typography>
                <Box sx={{ mt: 1.8, display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 1 }}>
                  <Box>
                    <Typography sx={{ color: '#38bdf8', fontSize: 9.5, letterSpacing: '0.1em' }}>
                      {t('dashboard.protectedPaths').toUpperCase()}
                    </Typography>
                    <Typography sx={{ color: '#f0fdfa', fontSize: 20, fontWeight: 800 }}>{protections.length}</Typography>
                  </Box>
                  <Box>
                    <Typography sx={{ color: '#38bdf8', fontSize: 9.5, letterSpacing: '0.1em' }}>
                      {t('dashboard.lastSignal').toUpperCase()}
                    </Typography>
                    <Typography sx={{ color: '#f0fdfa', fontSize: 12, fontWeight: 700, mt: 0.5 }} noWrap>
                      {lastJob ? formatRelative(lastJob.created_at_unix) : t('dashboard.noSignal')}
                    </Typography>
                  </Box>
                </Box>
              </Box>

              <Box className="deck-panel">
                <Typography sx={{ color: '#ccfbf1', fontWeight: 800, fontSize: 13, mb: 1.4 }}>
                  {t('dashboard.pipeline')}
                </Typography>
                {[
                  { label: t('dashboard.managerNode'), value: modeLabel },
                  { label: t('dashboard.serverNode'), value: activeJobs.length
                      ? t('dashboard.activeCount', { count: activeJobs.length })
                      : t('dashboard.idle') },
                  { label: t('dashboard.storageNode'), value: t('dashboard.pathsCount', { count: protections.length }) },
                ].map((row, index) => (
                  <Box key={row.label} sx={{ mb: index < 2 ? 1.2 : 0 }}>
                    <Box className="pipeline-row">
                      <Box sx={{ width: 6, height: 6, borderRadius: 99, bgcolor: index === 1 && !activeJobs.length ? '#fbbf24' : '#5eead4' }} />
                      <Typography sx={{ color: '#a5f3fc', fontSize: 10.5, minWidth: 72 }}>{row.label}</Typography>
                      <Box className="pipeline-line" />
                      <Typography sx={{ color: '#ecfeff', fontSize: 10.5, fontWeight: 700 }}>{row.value}</Typography>
                    </Box>
                  </Box>
                ))}
                <Typography sx={{ color: '#38bdf8', fontSize: 10, mt: 1.5 }}>
                  {activeJobs.length ? t('dashboard.flowBackup') : t('dashboard.trafficIdle')}
                </Typography>
              </Box>
            </Box>
          </Box>
        </Box>
      </Box>

      <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', lg: '1.35fr 0.9fr' }, gap: 2, mt: 2 }}>
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ p: 0 }}>
            <Box sx={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', p: 2.5 }}>
              <Typography variant="h3">{t('dashboard.recentJobs')}</Typography>
              <Link to="/jobs" style={{ textDecoration: 'none' }}>
                <Typography variant="body2" color="primary" fontWeight={700}>
                  {t('dashboard.viewAll')} →
                </Typography>
              </Link>
            </Box>
            <Divider />
            {recent.length === 0 ? (
              <Typography color="text.secondary" sx={{ p: 3 }}>
                {t('dashboard.noJobs')}
              </Typography>
            ) : (
              recent.map((job) => (
                <Box
                  key={job.id}
                  sx={{
                    display: 'flex',
                    gap: 2,
                    alignItems: 'center',
                    px: 2.5,
                    py: 1.8,
                    borderBottom: 1,
                    borderColor: 'divider',
                    '&:last-of-type': { borderBottom: 0 },
                  }}
                >
                  <Box sx={{ minWidth: 0, flex: 1 }}>
                    <Typography fontWeight={600} noWrap>
                      {jobLabel(job)} · {protectionName(job.protection_id)}
                    </Typography>
                    <Typography variant="caption" color="text.secondary">
                      {formatUnix(job.created_at_unix)} · {job.id.slice(0, 8)}
                    </Typography>
                  </Box>
                  <StatusChip status={job.state} />
                </Box>
              ))
            )}
          </CardContent>
        </Card>

        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ p: 2.5 }}>
            <Typography variant="h3" sx={{ mb: 2 }}>
              {t('dashboard.upcoming')}
            </Typography>
            {upcoming.length === 0 ? (
              <Typography color="text.secondary">{t('dashboard.noSchedules')}</Typography>
            ) : (
              <Box sx={{ display: 'grid', gap: 1.5 }}>
                {upcoming.map((sla: Sla) => (
                  <Box key={sla.id} sx={{ display: 'flex', justifyContent: 'space-between', gap: 2 }}>
                    <Box sx={{ minWidth: 0 }}>
                      <Typography fontWeight={600} noWrap>
                        {protectionName(sla.protection_id)}
                      </Typography>
                      <Typography variant="caption" color="text.secondary">
                        {formatUnix(sla.next_run_unix)}
                      </Typography>
                    </Box>
                    <Chip size="small" label={formatRelative(sla.next_run_unix)} />
                  </Box>
                ))}
              </Box>
            )}
          </CardContent>
        </Card>
      </Box>
    </>
  )
}
