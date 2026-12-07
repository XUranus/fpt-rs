import { useEffect, useMemo, useState } from 'react'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Checkbox from '@mui/material/Checkbox'
import Chip from '@mui/material/Chip'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import Drawer from '@mui/material/Drawer'
import FormControlLabel from '@mui/material/FormControlLabel'
import IconButton from '@mui/material/IconButton'
import InputAdornment from '@mui/material/InputAdornment'
import LinearProgress from '@mui/material/LinearProgress'
import MenuItem from '@mui/material/MenuItem'
import Stack from '@mui/material/Stack'
import Switch from '@mui/material/Switch'
import Table from '@mui/material/Table'
import TableBody from '@mui/material/TableBody'
import TableCell from '@mui/material/TableCell'
import TableContainer from '@mui/material/TableContainer'
import TableHead from '@mui/material/TableHead'
import TablePagination from '@mui/material/TablePagination'
import TableRow from '@mui/material/TableRow'
import TextField from '@mui/material/TextField'
import Tooltip from '@mui/material/Tooltip'
import Typography from '@mui/material/Typography'
import AddIcon from '@mui/icons-material/Add'
import CloseIcon from '@mui/icons-material/Close'
import ContentCopyOutlinedIcon from '@mui/icons-material/ContentCopyOutlined'
import DownloadOutlinedIcon from '@mui/icons-material/DownloadOutlined'
import FolderOpenOutlinedIcon from '@mui/icons-material/FolderOpenOutlined'
import HistoryOutlinedIcon from '@mui/icons-material/HistoryOutlined'
import RefreshOutlinedIcon from '@mui/icons-material/RefreshOutlined'
import SearchOutlinedIcon from '@mui/icons-material/SearchOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { JobRecord } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { FilePickerDialog } from '../components/FilePickerDialog'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { JobMonitor } from '../components/JobMonitor'
import { PageHeader } from '../components/PageHeader'
import { StatusChip } from '../components/StatusChip'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatUnix, isTerminalJobState, normalizeJobState } from '../utils'
import { validateLocation, validateRetentionDays } from '../validation'

const states = ['', 'pending', 'running', 'succeed', 'partial_succeed', 'failed']

type BackupForm = {
  host_id: string
  paths: string[]
  target: string
  format: string
  retention_days: string
  verify: boolean
  hardlink: boolean
  delete: boolean
  mtime: boolean
  sync: boolean
  create_index: boolean
}

type JobGroup = {
  key: string
  jobs: JobRecord[]
}

const emptyBackupForm: BackupForm = {
  host_id: '',
  paths: [],
  target: '',
  format: 'common',
  retention_days: '',
  verify: false,
  hardlink: false,
  delete: false,
  mtime: false,
  sync: false,
  create_index: false,
}

function groupState(jobs: JobRecord[]) {
  const states = jobs.map((job) => normalizeJobState(job.state))
  if (states.some((state) => state === 'running')) return 'running'
  if (states.some((state) => state === 'pending')) return 'pending'
  if (states.some((state) => state === 'failed')) return 'failed'
  if (states.some((state) => state === 'partial_succeed')) return 'partial_succeed'
  if (states.length > 0 && states.every((state) => state === 'succeed')) return 'succeed'
  return states[0] ?? 'pending'
}

function CopyableId({ value }: { value: string }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1200)
    } catch {
      // Clipboard can be unavailable outside a secure browser context.
    }
  }
  return (
    <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.3, minWidth: 0 }}>
      <Typography
        variant="caption"
        sx={{ fontFamily: 'monospace', wordBreak: 'break-all', lineHeight: 1.35 }}
      >
        {value}
      </Typography>
      <Tooltip title={copied ? t('common.copied') : t('common.copy')}>
        <IconButton size="small" onClick={(event) => { event.stopPropagation(); void copy() }} sx={{ p: 0.4, flexShrink: 0 }}>
          <ContentCopyOutlinedIcon sx={{ fontSize: 15 }} />
        </IconButton>
      </Tooltip>
    </Box>
  )
}

function groupProgress(jobs: JobRecord[]) {
  if (jobs.length === 0) return 0
  const finished = jobs.filter((job) => isTerminalJobState(job.state)).length
  return Math.round((finished / jobs.length) * 100)
}

function JobGroupDetail({ group, onClose }: { group: JobGroup; onClose: () => void }) {
  const { t } = useTranslation()
  const [selectedId, setSelectedId] = useState(group.jobs[0]?.id ?? '')
  useEffect(() => {
    setSelectedId(group.jobs[0]?.id ?? '')
  }, [group])
  const selected = group.jobs.find((job) => job.id === selectedId) ?? group.jobs[0]
  const state = groupState(group.jobs)
  const done = group.jobs.filter((job) => isTerminalJobState(job.state)).length
  return (
    <Box sx={{ p: 3 }}>
      <Box sx={{ display: 'flex', alignItems: 'flex-start', justifyContent: 'space-between', mb: 2 }}>
        <Box>
          <Typography variant="h2" sx={{ fontSize: '1.3rem' }}>
            {group.jobs.length > 1 ? t('jobs.multiPath') : t('jobs.details')}
          </Typography>
          <Box sx={{ mt: 0.5 }}>
            {group.jobs.length > 1 ? (
              <Typography variant="caption" color="text.secondary">
                {t('jobs.pathProgress', { done, total: group.jobs.length })}
              </Typography>
            ) : (
              <CopyableId value={selected?.id ?? ''} />
            )}
          </Box>
        </Box>
        <IconButton onClick={onClose}>
          <CloseIcon />
        </IconButton>
      </Box>

      <Box sx={{ display: 'flex', gap: 1, alignItems: 'center', mb: 2 }}>
        <StatusChip status={state} />
        {group.jobs.length > 1 && (
          <Chip size="small" variant="outlined" label={t('jobs.pathsCount', { count: group.jobs.length })} />
        )}
      </Box>
      {group.jobs.length > 1 && (
        <>
          <LinearProgress variant="determinate" value={groupProgress(group.jobs)} sx={{ height: 7, borderRadius: 99 }} />
          <Stack spacing={0.7} sx={{ mt: 1.5, mb: 2 }}>
            {group.jobs.map((job) => (
              <Box
                key={job.id}
                onClick={() => setSelectedId(job.id)}
                sx={{
                  display: 'flex',
                  gap: 1,
                  alignItems: 'center',
                  px: 1.2,
                  py: 0.9,
                  borderRadius: 2,
                  border: 1,
                  borderColor: job.id === selected?.id ? 'primary.main' : 'divider',
                  cursor: 'pointer',
                }}
              >
                <Box sx={{ flex: 1, minWidth: 0 }}>
                  <CopyableId value={job.id} />
                </Box>
                <StatusChip status={job.state} />
              </Box>
            ))}
          </Stack>
        </>
      )}
      {selected && <JobMonitor job={selected} />}
    </Box>
  )
}

export function JobsPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { data, loading, error, reload } = useApiData(async () => {
    const [jobs, protections, hosts] = await Promise.all([
      api.listJobs(),
      api.listProtections(),
      api.listHosts(),
    ])
    return { jobs, protections, hosts }
  }, [])
  const [query, setQuery] = useState('')
  const [state, setState] = useState('')
  const [kind, setKind] = useState('')
  const [format, setFormat] = useState('')
  const [copyType, setCopyType] = useState('')
  const [dateFrom, setDateFrom] = useState('')
  const [dateTo, setDateTo] = useState('')
  const [sortOrder, setSortOrder] = useState<'desc' | 'asc'>('desc')
  const [page, setPage] = useState(0)
  const [rowsPerPage, setRowsPerPage] = useState(10)
  const [selectedGroups, setSelectedGroups] = useState<Set<string>>(new Set())
  const [exporting, setExporting] = useState(false)
  const [selectedGroup, setSelectedGroup] = useState<JobGroup | null>(null)
  const [dialogOpen, setDialogOpen] = useState(false)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [backupForm, setBackupForm] = useState<BackupForm>(emptyBackupForm)
  const [backupTouched, setBackupTouched] = useState({ paths: false, target: false, retention_days: false })
  const [saving, setSaving] = useState(false)
  const [toast, setToast] = useState<{ message: string; severity: 'success' | 'error' } | null>(null)

  const jobs = data?.jobs ?? []
  const protections = data?.protections ?? []
  const hosts = data?.hosts ?? []
  const protectionName = (id: string) =>
    id ? protections.find((item) => item.id === id)?.name ?? id : t('jobs.manual')
  const canWrite = user?.role !== 'viewer'
  const protectionType = (protectionId: string) =>
    protections.find((item) => item.id === protectionId)?.protection_type ?? 'fileset'
  const jobTypeLabel = (job: JobRecord) => {
    const kind = job.kind || 'backup'
    const resource = protectionType(job.protection_id)
    const key = `${resource}_${kind}`
    return t(`jobs.types.${key}`, { defaultValue: `${resource} ${kind}` })
  }
  const pathError = backupForm.paths.length === 0 ? 'jobs.pathsRequired' : null
  const targetError = validateLocation(backupForm.target, false)
  const retentionError = validateRetentionDays(backupForm.retention_days)
  const backupHasErrors = Boolean(!backupForm.host_id || pathError || targetError || retentionError)

  const groups = useMemo(() => {
    const map = new Map<string, JobRecord[]>()
    for (const job of jobs) {
      const key = job.group_id || job.id
      const list = map.get(key) ?? []
      list.push(job)
      map.set(key, list)
    }
    return [...map.entries()]
      .map(([key, groupJobs]) => ({
        key,
        jobs: [...groupJobs].sort((left, right) => left.source.localeCompare(right.source)),
      }))
      .sort((left, right) => {
        const leftTime = Math.max(...left.jobs.map((job) => job.created_at_unix))
        const rightTime = Math.max(...right.jobs.map((job) => job.created_at_unix))
        return sortOrder === 'desc' ? rightTime - leftTime : leftTime - rightTime
      })
  }, [jobs, sortOrder])

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase()
    const from = dateFrom ? Math.floor(new Date(`${dateFrom}T00:00:00`).getTime() / 1000) : null
    const to = dateTo ? Math.floor(new Date(`${dateTo}T23:59:59`).getTime() / 1000) : null
    return groups.filter((group) => {
      const created = Math.max(...group.jobs.map((job) => job.created_at_unix))
      if (state && groupState(group.jobs) !== state) return false
      if (kind && !group.jobs.some((job) => job.kind === kind)) return false
      if (format && !group.jobs.some((job) => job.format === format)) return false
      if (copyType && !group.jobs.some((job) => job.copy_type === copyType)) return false
      if (from !== null && created < from) return false
      if (to !== null && created > to) return false
      if (!needle) return true
      return group.jobs.some(
        (job) =>
          job.id.toLowerCase().includes(needle) ||
          job.state.toLowerCase().includes(needle) ||
          job.kind.toLowerCase().includes(needle) ||
          job.message.toLowerCase().includes(needle) ||
          job.source.toLowerCase().includes(needle) ||
          protectionName(job.protection_id).toLowerCase().includes(needle),
      )
    })
  }, [groups, query, state, kind, format, copyType, dateFrom, dateTo, protections])

  const paged = filtered.slice(page * rowsPerPage, page * rowsPerPage + rowsPerPage)
  const pageKeys = paged.map((group) => group.key)
  const allPageSelected = pageKeys.length > 0 && pageKeys.every((key) => selectedGroups.has(key))
  const somePageSelected = pageKeys.some((key) => selectedGroups.has(key))
  useEffect(() => {
    setPage(0)
  }, [query, state, kind, format, copyType, dateFrom, dateTo])
  const togglePage = (checked: boolean) => {
    const next = new Set(selectedGroups)
    for (const key of pageKeys) {
      if (checked) next.add(key)
      else next.delete(key)
    }
    setSelectedGroups(next)
  }
  const toggleGroup = (key: string, checked: boolean) => {
    const next = new Set(selectedGroups)
    if (checked) next.add(key)
    else next.delete(key)
    setSelectedGroups(next)
  }
  const exportLogs = async () => {
    const ids = groups
      .filter((group) => selectedGroups.has(group.key))
      .flatMap((group) => group.jobs.map((job) => job.id))
    if (ids.length === 0) return
    setExporting(true)
    try {
      const blob = await api.exportJobLogs(ids)
      const url = URL.createObjectURL(blob)
      const link = document.createElement('a')
      link.href = url
      link.download = `fpt-job-logs-${new Date().toISOString().replace(/[:.]/g, '-')}.zip`
      link.click()
      URL.revokeObjectURL(url)
      setSelectedGroups(new Set())
      setToast({ message: t('jobs.exported', { count: ids.length }), severity: 'success' })
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setExporting(false)
    }
  }

  const openBackupDialog = () => {
    setBackupForm({ ...emptyBackupForm, host_id: hosts[0]?.id ?? '' })
    setBackupTouched({ paths: false, target: false, retention_days: false })
    setDialogOpen(true)
  }

  const submitBackup = async () => {
    if (backupHasErrors) {
      setBackupTouched({ paths: true, target: true, retention_days: true })
      return
    }
    setSaving(true)
    try {
      const result = await api.createBackupTask({
        host_id: backupForm.host_id,
        paths: backupForm.paths,
        target: backupForm.target,
        format: backupForm.format,
        retention_secs: backupForm.retention_days
          ? Number(backupForm.retention_days) * 86_400
          : null,
        verify: backupForm.verify,
        hardlink: backupForm.hardlink,
        delete: backupForm.delete,
        mtime: backupForm.mtime,
        sync: backupForm.sync,
        create_index: backupForm.create_index,
      })
      setDialogOpen(false)
      setToast({
        message: t('jobs.tasksQueued', { count: result.tasks.length }),
        severity: 'success',
      })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setSaving(false)
    }
  }

  return (
    <>
      <PageHeader
        title={t('jobs.title')}
        subtitle={t('jobs.subtitle')}
        action={
          <Box sx={{ display: 'flex', gap: 1, flexWrap: 'wrap' }}>
            {canWrite && (
              <Button variant="contained" startIcon={<AddIcon />} onClick={openBackupDialog}>
                {t('jobs.newBackup')}
              </Button>
            )}
            <Button
              variant="outlined"
              startIcon={<DownloadOutlinedIcon />}
              disabled={selectedGroups.size === 0 || exporting}
              onClick={() => void exportLogs()}
            >
              {exporting
                ? t('common.loading')
                : `${t('jobs.exportLogs')}${selectedGroups.size ? ` (${selectedGroups.size})` : ''}`}
            </Button>
            <Button variant="outlined" startIcon={<RefreshOutlinedIcon />} onClick={reload}>
              {t('common.refresh')}
            </Button>
          </Box>
        }
      />

      <Box sx={{ display: 'flex', gap: 2, mb: 2, flexWrap: 'wrap' }}>
        <TextField
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={t('jobs.search')}
          InputProps={{
            startAdornment: (
              <InputAdornment position="start">
                <SearchOutlinedIcon fontSize="small" />
              </InputAdornment>
            ),
          }}
          sx={{ flex: '1 1 260px', maxWidth: { sm: 420 } }}
        />
        <TextField
          select
          value={state}
          onChange={(event) => setState(event.target.value)}
          sx={{ width: { xs: '100%', sm: 160 } }}
          label={t('jobs.state')}
        >
          {states.map((item) => (
            <MenuItem key={item || 'all'} value={item}>
              {item ? t(`jobs.states.${item}`, { defaultValue: item }) : t('common.all')}
            </MenuItem>
          ))}
        </TextField>
        <TextField
          select
          value={kind}
          onChange={(event) => setKind(event.target.value)}
          sx={{ width: { xs: '100%', sm: 150 } }}
          label={t('jobs.taskType')}
        >
          <MenuItem value="">{t('common.all')}</MenuItem>
          <MenuItem value="backup">{t('jobs.types.fileset_backup')}</MenuItem>
          <MenuItem value="restore">{t('jobs.types.fileset_restore')}</MenuItem>
          <MenuItem value="fine_grained_restore">{t('jobs.kinds.fine_grained_restore')}</MenuItem>
          <MenuItem value="instant_mount">{t('jobs.kinds.instant_mount')}</MenuItem>
          <MenuItem value="fileset_index">{t('jobs.kinds.fileset_index')}</MenuItem>
        </TextField>
        <TextField
          select
          value={copyType}
          onChange={(event) => setCopyType(event.target.value)}
          sx={{ width: { xs: '100%', sm: 160 } }}
          label={t('jobs.copyType')}
        >
          <MenuItem value="">{t('common.all')}</MenuItem>
          <MenuItem value="full">{t('jobs.copyTypes.full')}</MenuItem>
          <MenuItem value="incremental">{t('jobs.copyTypes.incremental')}</MenuItem>
        </TextField>
        <TextField
          select
          value={format}
          onChange={(event) => setFormat(event.target.value)}
          sx={{ width: { xs: '100%', sm: 170 } }}
          label={t('jobs.format')}
        >
          <MenuItem value="">{t('common.all')}</MenuItem>
          <MenuItem value="common">{t('jobs.formats.common')}</MenuItem>
          <MenuItem value="aggregated">{t('jobs.formats.aggregated')}</MenuItem>
        </TextField>
        <TextField
          type="date"
          value={dateFrom}
          onChange={(event) => setDateFrom(event.target.value)}
          label={t('jobs.fromDate')}
          InputLabelProps={{ shrink: true }}
          sx={{ width: { xs: '100%', sm: 165 } }}
        />
        <TextField
          type="date"
          value={dateTo}
          onChange={(event) => setDateTo(event.target.value)}
          label={t('jobs.toDate')}
          InputLabelProps={{ shrink: true }}
          sx={{ width: { xs: '100%', sm: 165 } }}
        />
        <TextField
          select
          value={sortOrder}
          onChange={(event) => setSortOrder(event.target.value as 'desc' | 'asc')}
          sx={{ width: { xs: '100%', sm: 165 } }}
          label={t('jobs.sort')}
        >
          <MenuItem value="desc">{t('jobs.newest')}</MenuItem>
          <MenuItem value="asc">{t('jobs.oldest')}</MenuItem>
        </TextField>
      </Box>

      {loading ? (
        <LoadingBlock />
      ) : error ? (
        <ErrorBlock message={error} />
      ) : filtered.length === 0 ? (
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ py: 8, textAlign: 'center' }}>
            <HistoryOutlinedIcon sx={{ fontSize: 48, color: 'text.secondary', mb: 1 }} />
            <Typography color="text.secondary">{t('jobs.empty')}</Typography>
          </CardContent>
        </Card>
      ) : (
        <>
          <Card sx={{ border: 1, borderColor: 'divider', display: { xs: 'none', md: 'block' } }}>
            <TableContainer>
              <Table size="small">
                <TableHead>
                  <TableRow>
                    <TableCell padding="checkbox">
                      <Checkbox
                        checked={allPageSelected}
                        indeterminate={!allPageSelected && somePageSelected}
                        onChange={(event) => togglePage(event.target.checked)}
                      />
                    </TableCell>
                    <TableCell>{t('jobs.kind')}</TableCell>
                    <TableCell>{t('jobs.taskUuid')}</TableCell>
                    <TableCell>{t('jobs.state')}</TableCell>
                    <TableCell>{t('jobs.progressFinished')}</TableCell>
                    <TableCell>{t('jobs.started')}</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {paged.map((group) => {
                    const primary = group.jobs[0]
                    const state = groupState(group.jobs)
                    const progress = groupProgress(group.jobs)
                    return (
                      <TableRow
                        key={group.key}
                        hover
                        onClick={() => setSelectedGroup(group)}
                        sx={{ cursor: 'pointer', '& td': { py: 0.55 } }}
                      >
                        <TableCell padding="checkbox" onClick={(event) => event.stopPropagation()}>
                          <Checkbox
                            checked={selectedGroups.has(group.key)}
                            onChange={(event) => toggleGroup(group.key, event.target.checked)}
                          />
                        </TableCell>
                        <TableCell>
                          <Typography fontWeight={600}>
                            {jobTypeLabel(primary)}
                          </Typography>
                        </TableCell>
                        <TableCell sx={{ minWidth: 300, maxWidth: 520 }}>
                          <Stack spacing={0.15}>
                            {group.jobs.map((job) => <CopyableId key={job.id} value={job.id} />)}
                          </Stack>
                        </TableCell>
                        <TableCell>
                          <StatusChip status={state} />
                        </TableCell>
                        <TableCell sx={{ minWidth: 150 }}>
                          {isTerminalJobState(state) ? (
                            <Typography variant="body2">
                              {formatUnix(Math.max(...group.jobs.map((job) => job.updated_at_unix)))}
                            </Typography>
                          ) : (
                            <>
                              <LinearProgress variant="determinate" value={progress} sx={{ height: 5, borderRadius: 99 }} />
                              <Typography variant="caption" color="text.secondary">
                                {progress}%
                              </Typography>
                            </>
                          )}
                        </TableCell>
                        <TableCell>{formatUnix(primary.created_at_unix)}</TableCell>
                      </TableRow>
                    )
                  })}
                </TableBody>
              </Table>
            </TableContainer>
          </Card>

          <Stack spacing={2} sx={{ display: { xs: 'flex', md: 'none' } }}>
            {paged.map((group) => {
              const primary = group.jobs[0]
              const state = groupState(group.jobs)
              return (
                <Card
                  key={group.key}
                  sx={{ border: 1, borderColor: 'divider', cursor: 'pointer' }}
                  onClick={() => setSelectedGroup(group)}
                >
                  <CardContent>
                    <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 1 }}>
                      <Checkbox
                        checked={selectedGroups.has(group.key)}
                        onClick={(event) => event.stopPropagation()}
                        onChange={(event) => toggleGroup(group.key, event.target.checked)}
                        sx={{ p: 0.5, ml: -0.5 }}
                      />
                      <Box sx={{ minWidth: 0, flex: 1 }}>
                        <Typography fontWeight={700}>
                          {jobTypeLabel(primary)}
                        </Typography>
                        <Stack spacing={0.2} sx={{ mt: 0.4 }}>
                          {group.jobs.map((job) => <CopyableId key={job.id} value={job.id} />)}
                        </Stack>
                      </Box>
                      <StatusChip status={state} />
                    </Box>
                    {isTerminalJobState(state) ? (
                      <Typography variant="caption" color="text.secondary" sx={{ display: 'block', mt: 1 }}>
                        {t('jobs.finished')}: {formatUnix(Math.max(...group.jobs.map((job) => job.updated_at_unix)))}
                      </Typography>
                    ) : (
                      <>
                        <LinearProgress variant="determinate" value={groupProgress(group.jobs)} sx={{ mt: 1.5, height: 5, borderRadius: 99 }} />
                        <Typography variant="caption" color="text.secondary" sx={{ display: 'block', mt: 1 }}>
                          {formatUnix(primary.created_at_unix)}
                        </Typography>
                      </>
                    )}
                  </CardContent>
                </Card>
              )
            })}
          </Stack>
          <TablePagination
            component="div"
            count={filtered.length}
            page={Math.min(page, Math.max(0, Math.ceil(filtered.length / rowsPerPage) - 1))}
            onPageChange={(_, next) => setPage(next)}
            rowsPerPage={rowsPerPage}
            onRowsPerPageChange={(event) => {
              setRowsPerPage(Number(event.target.value))
              setPage(0)
            }}
            rowsPerPageOptions={[5, 10, 25, 50]}
          />
        </>
      )}

      <Dialog
        open={dialogOpen}
        onClose={saving ? undefined : () => setDialogOpen(false)}
        fullWidth
        maxWidth="sm"
      >
        <DialogTitle>{t('jobs.createBackup')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <TextField
              select
              label={t('jobs.agent')}
              value={backupForm.host_id}
              onChange={(event) => setBackupForm({ ...backupForm, host_id: event.target.value })}
              helperText={hosts.length === 0 ? t('protections.noHost') : t('jobs.agentHint')}
              required
            >
              {hosts.map((host) => (
                <MenuItem key={host.id} value={host.id}>
                  {host.name} · {host.status}
                </MenuItem>
              ))}
            </TextField>

            <Box
              sx={{
                border: 1,
                borderColor: backupTouched.paths && pathError ? 'error.main' : 'divider',
                borderRadius: 2,
                p: 1.5,
              }}
            >
              <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 1 }}>
                <Box>
                  <Typography fontWeight={700}>{t('jobs.backupPaths')}</Typography>
                  <Typography variant="caption" color="text.secondary">
                    {t('jobs.backupPathsHint')}
                  </Typography>
                </Box>
                <Button
                  variant="outlined"
                  size="small"
                  startIcon={<FolderOpenOutlinedIcon />}
                  disabled={!backupForm.host_id}
                  onClick={() => setPickerOpen(true)}
                >
                  {t('jobs.choosePaths')}
                </Button>
              </Box>
              {backupForm.paths.length === 0 ? (
                <Typography variant="body2" color={backupTouched.paths && pathError ? 'error.main' : 'text.secondary'} sx={{ mt: 1 }}>
                  {t('jobs.pathsRequired')}
                </Typography>
              ) : (
                <Box sx={{ display: 'flex', flexWrap: 'wrap', gap: 0.8, mt: 1.2 }}>
                  {backupForm.paths.map((path) => (
                    <Chip
                      key={path}
                      size="small"
                      label={path}
                      onDelete={() =>
                        setBackupForm({
                          ...backupForm,
                          paths: backupForm.paths.filter((item) => item !== path),
                        })
                      }
                    />
                  ))}
                </Box>
              )}
            </Box>

            <TextField
              label={t('jobs.target')}
              value={backupForm.target}
              onChange={(event) => setBackupForm({ ...backupForm, target: event.target.value })}
              onBlur={() => setBackupTouched({ ...backupTouched, target: true })}
              error={backupTouched.target && Boolean(targetError)}
              helperText={backupTouched.target && targetError ? t(targetError) : t('jobs.targetHint')}
            />
            <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', sm: '1fr 1fr' }, gap: 2 }}>
              <TextField
                select
                label={t('jobs.format')}
                value={backupForm.format}
                onChange={(event) => setBackupForm({ ...backupForm, format: event.target.value })}
              >
                <MenuItem value="common">{t('protections.formatCommon')}</MenuItem>
                <MenuItem value="aggregated">{t('protections.formatAggregated')}</MenuItem>
              </TextField>
              <TextField
                label={t('jobs.retention')}
                type="number"
                value={backupForm.retention_days}
                onChange={(event) =>
                  setBackupForm({ ...backupForm, retention_days: event.target.value })
                }
                onBlur={() => setBackupTouched({ ...backupTouched, retention_days: true })}
                error={backupTouched.retention_days && Boolean(retentionError)}
                helperText={
                  backupTouched.retention_days && retentionError
                    ? t(retentionError)
                    : t('jobs.retentionHint')
                }
                inputProps={{ min: 1, max: 36500 }}
              />
            </Box>
            <Box>
              <Typography variant="caption" color="text.secondary" fontWeight={700}>
                {t('jobs.options')}
              </Typography>
              <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr 1fr', sm: '1fr 1fr 1fr' }, gap: 0.5, mt: 0.5 }}>
                {[
                  ['verify', t('jobs.verify')],
                  ['hardlink', t('jobs.hardlink')],
                  ['delete', t('jobs.delete')],
                  ['mtime', t('jobs.mtime')],
                  ['sync', t('jobs.sync')],
                  ['create_index', t('jobs.createIndex')],
                ].map(([key, label]) => (
                  <FormControlLabel
                    key={key}
                    control={
                      <Switch
                        size="small"
                        checked={Boolean(backupForm[key as keyof BackupForm])}
                        onChange={(event) =>
                          setBackupForm({ ...backupForm, [key]: event.target.checked })
                        }
                      />
                    }
                    label={<Typography variant="body2">{label}</Typography>}
                  />
                ))}
              </Box>
            </Box>
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setDialogOpen(false)} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            onClick={() => void submitBackup()}
            disabled={saving || backupHasErrors}
          >
            {saving ? t('common.loading') : t('jobs.start')}
          </Button>
        </DialogActions>
      </Dialog>

      <FilePickerDialog
        open={pickerOpen}
        hostId={backupForm.host_id}
        initialPaths={backupForm.paths}
        onClose={() => setPickerOpen(false)}
        onConfirm={(paths) => setBackupForm({ ...backupForm, paths })}
      />

      <Toast message={toast?.message ?? null} severity={toast?.severity} onClose={() => setToast(null)} />

      <Drawer
        anchor="right"
        open={Boolean(selectedGroup)}
        onClose={() => setSelectedGroup(null)}
        slotProps={{ paper: { sx: { width: { xs: '100%', sm: 720 } } } }}
      >
        {selectedGroup && (
          <JobGroupDetail group={selectedGroup} onClose={() => setSelectedGroup(null)} />
        )}
      </Drawer>
    </>
  )
}
