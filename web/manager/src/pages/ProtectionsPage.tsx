import { useEffect, useMemo, useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Chip from '@mui/material/Chip'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import Divider from '@mui/material/Divider'
import Drawer from '@mui/material/Drawer'
import FormControlLabel from '@mui/material/FormControlLabel'
import IconButton from '@mui/material/IconButton'
import MenuItem from '@mui/material/MenuItem'
import Radio from '@mui/material/Radio'
import RadioGroup from '@mui/material/RadioGroup'
import Stack from '@mui/material/Stack'
import Switch from '@mui/material/Switch'
import Table from '@mui/material/Table'
import TableBody from '@mui/material/TableBody'
import TableCell from '@mui/material/TableCell'
import TableContainer from '@mui/material/TableContainer'
import TableHead from '@mui/material/TableHead'
import TableRow from '@mui/material/TableRow'
import TextField from '@mui/material/TextField'
import Tooltip from '@mui/material/Tooltip'
import Typography from '@mui/material/Typography'
import AddIcon from '@mui/icons-material/Add'
import CloseIcon from '@mui/icons-material/Close'
import DeleteOutlineIcon from '@mui/icons-material/DeleteOutline'
import EditOutlinedIcon from '@mui/icons-material/EditOutlined'
import PlayArrowOutlinedIcon from '@mui/icons-material/PlayArrowOutlined'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import Inventory2OutlinedIcon from '@mui/icons-material/Inventory2Outlined'
import RestoreOutlinedIcon from '@mui/icons-material/RestoreOutlined'
import LinkOutlinedIcon from '@mui/icons-material/LinkOutlined'
import LinkOffOutlinedIcon from '@mui/icons-material/LinkOffOutlined'
import AccountTreeOutlinedIcon from '@mui/icons-material/AccountTreeOutlined'
import CreateNewFolderOutlinedIcon from '@mui/icons-material/CreateNewFolderOutlined'
import { useTranslation } from 'react-i18next'
import { CopyTreeDialog } from '../components/CopyTreeDialog'
import { api } from '../api/client'
import type { CopyRecord, MountRecord, Protection } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { FilePickerDialog } from '../components/FilePickerDialog'
import { EnabledChip } from '../components/StatusChip'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { PageHeader } from '../components/PageHeader'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatDuration, formatUnix } from '../utils'
import { validateLocation, validateProtectionName, validateRetentionDays } from '../validation'

type FormState = {
  host_id: string
  name: string
  protection_type: string
  source: string
  target: string
  format: string
  retention_days: string
  enabled: boolean
  auto_index: boolean
}

const emptyForm: FormState = {
  host_id: '',
  name: '',
  protection_type: 'fileset',
  source: '',
  target: '',
  format: 'common',
  retention_days: '',
  enabled: true,
  auto_index: false,
}

export function ProtectionsPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { data, loading, error, reload } = useApiData(async () => {
    const [hosts, protections] = await Promise.all([api.listHosts(), api.listProtections()])
    return { hosts, protections }
  }, [])
  const [dialogOpen, setDialogOpen] = useState(false)
  const [step, setStep] = useState(0)
  const [editing, setEditing] = useState<Protection | null>(null)
  const [form, setForm] = useState<FormState>(emptyForm)
  const [saving, setSaving] = useState(false)
  const [touched, setTouched] = useState({
    name: false,
    source: false,
    target: false,
    retention_days: false,
  })
  const [deleteTarget, setDeleteTarget] = useState<Protection | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [triggering, setTriggering] = useState<string | null>(null)
  const [copyProtection, setCopyProtection] = useState<Protection | null>(null)
  const [copies, setCopies] = useState<CopyRecord[]>([])
  const [copiesLoading, setCopiesLoading] = useState(false)
  const [copiesError, setCopiesError] = useState<string | null>(null)
  const [restoreCopy, setRestoreCopy] = useState<CopyRecord | null>(null)
  const [deleteCopy, setDeleteCopy] = useState<CopyRecord | null>(null)
  const [copyBusy, setCopyBusy] = useState(false)
  const [mounts, setMounts] = useState<MountRecord[]>([])
  const [mountCopy, setMountCopy] = useState<CopyRecord | null>(null)
  const [mountHostId, setMountHostId] = useState('')
  const [mountPassword, setMountPassword] = useState('')
  const [unmountTarget, setUnmountTarget] = useState<MountRecord | null>(null)
  const [unmountPassword, setUnmountPassword] = useState('')
  const [restoreMode, setRestoreMode] = useState<'original' | 'new'>('original')
  const [restoreTarget, setRestoreTarget] = useState('')
  const [restorePolicy, setRestorePolicy] = useState<'replace' | 'skip' | 'newer'>('replace')
  const [restorePaths, setRestorePaths] = useState<string[]>([])
  const [fineCopy, setFineCopy] = useState<CopyRecord | null>(null)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [toast, setToast] = useState<{ message: string; severity: 'success' | 'error' } | null>(null)

  const canWrite = user?.role !== 'viewer'
  const canDelete = user?.role === 'admin'
  const hosts = data?.hosts ?? []
  const protections = data?.protections ?? []
  const hostName = (id: string) => hosts.find((host) => host.id === id)?.name ?? id
  const errors = {
    name: validateProtectionName(form.name),
    source: validateLocation(form.source, true),
    target: validateLocation(form.target, false),
    retention_days: validateRetentionDays(form.retention_days),
  }
  const hasErrors = Boolean(
    errors.name || errors.source || errors.target || errors.retention_days,
  )

  const openCreate = () => {
    setEditing(null)
    setStep(0)
    setForm({ ...emptyForm, host_id: hosts[0]?.id ?? '' })
    setTouched({ name: false, source: false, target: false, retention_days: false })
    setStep(1)
    setDialogOpen(true)
  }

  const openEdit = (protection: Protection) => {
    setEditing(protection)
    setForm({
      host_id: protection.host_id,
      name: protection.name,
      protection_type: protection.protection_type,
      source: protection.source,
      target: protection.target,
      format: protection.format,
      retention_days: protection.retention_secs
        ? String(Math.round(protection.retention_secs / 86_400))
        : '',
      enabled: protection.enabled,
      auto_index: protection.auto_index,
    })
    setTouched({ name: false, source: false, target: false, retention_days: false })
    setDialogOpen(true)
  }

  const save = async () => {
    if (hasErrors || !form.host_id) {
      setTouched({ name: true, source: true, target: true, retention_days: true })
      return
    }
    const payload = {
      host_id: form.host_id,
      name: form.name,
      protection_type: form.protection_type,
      source: form.source,
      target: form.target,
      format: form.format,
      retention_secs: form.retention_days ? Number(form.retention_days) * 86_400 : null,
      enabled: form.enabled,
      auto_index: form.auto_index,
    }
    setSaving(true)
    try {
      if (editing) {
        await api.updateProtection(editing.id, payload)
        setToast({ message: t('common.updated'), severity: 'success' })
      } else {
        await api.createProtection(payload)
        setToast({ message: t('common.created'), severity: 'success' })
      }
      setDialogOpen(false)
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setSaving(false)
    }
  }

  const remove = async () => {
    if (!deleteTarget) return
    setDeleting(true)
    try {
      await api.deleteProtection(deleteTarget.id)
      setDeleteTarget(null)
      setToast({ message: t('common.saved'), severity: 'success' })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setDeleting(false)
    }
  }

  const trigger = async (protection: Protection) => {
    setTriggering(protection.id)
    try {
      await api.triggerBackup(protection.id)
      setToast({ message: t('protections.backupStarted'), severity: 'success' })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setTriggering(null)
    }
  }

  const loadCopies = async (protection: Protection) => {
    setCopiesLoading(true)
    setCopiesError(null)
    try {
      setCopies(await api.listCopies(protection.id))
    } catch (err) {
      setCopiesError(errorMessage(err))
    } finally {
      setCopiesLoading(false)
    }
  }

  const loadMounts = async (protection: Protection) => {
    try {
      setMounts(await api.listMounts(protection.id))
    } catch {
      setMounts([])
    }
  }

  const openCopies = (protection: Protection) => {
    setCopyProtection(protection)
    setRestoreCopy(null)
    setDeleteCopy(null)
    setCopies([])
    setMounts([])
    void loadCopies(protection)
    void loadMounts(protection)
  }

  const chains = useMemo(() => {
    const ascending = [...copies].sort((left, right) => left.created_at_unix - right.created_at_unix)
    const result: { key: string; copies: CopyRecord[] }[] = []
    let current: { key: string; copies: CopyRecord[] } | null = null
    for (const copy of ascending) {
      if (!current || copy.copy_type === 'full') {
        current = { key: copy.copy_name, copies: [] }
        result.push(current)
      }
      current.copies.push(copy)
    }
    return result.reverse()
  }, [copies])

  useEffect(() => {
    if (!copyProtection) return
    const timer = window.setInterval(() => {
      void loadMounts(copyProtection)
      void loadCopies(copyProtection)
    }, 2000)
    return () => window.clearInterval(timer)
  }, [copyProtection])

  const openMount = (copy: CopyRecord) => {
    const eligible = hosts.filter((host) => host.status === 'online' && host.os === 'linux')
    setMountCopy(copy)
    setMountHostId(eligible[0]?.id ?? '')
    setMountPassword('')
  }

  const submitMount = async () => {
    if (!copyProtection || !mountCopy) return
    setCopyBusy(true)
    try {
      const result = await api.mountCopy(copyProtection.id, mountCopy.copy_name, {
        host_id: mountHostId,
        sudo_password: mountPassword,
      })
      setMountCopy(null)
      setMountPassword('')
      setToast({ message: t('protections.mountSubmitted', { path: result.mount_point }), severity: 'success' })
      void loadMounts(copyProtection)
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCopyBusy(false)
    }
  }

  const submitUnmount = async () => {
    if (!copyProtection || !unmountTarget) return
    setCopyBusy(true)
    try {
      await api.unmountJob(unmountTarget.job_id, unmountPassword)
      setUnmountTarget(null)
      setUnmountPassword('')
      setToast({ message: t('protections.unmountSubmitted'), severity: 'success' })
      void loadMounts(copyProtection)
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCopyBusy(false)
    }
  }

  const openRestore = (copy: CopyRecord) => {
    setRestoreCopy(copy)
    setRestorePaths([])
    setRestoreMode('original')
    setRestoreTarget('')
    setRestorePolicy('replace')
  }

  const startIndex = async (copy: CopyRecord) => {
    if (!copyProtection) return
    setCopyBusy(true)
    try {
      await api.createCopyIndex(copyProtection.id, copy.copy_name)
      setToast({ message: t('protections.indexStarted'), severity: 'success' })
      void loadCopies(copyProtection)
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCopyBusy(false)
    }
  }

  const submitRestore = async () => {
    if (!copyProtection || !restoreCopy) return
    setCopyBusy(true)
    try {
      await api.restoreCopy(copyProtection.id, restoreCopy.copy_name, {
        target_mode: restoreMode,
        target: restoreMode === 'new' ? restoreTarget : undefined,
        policy: restorePolicy,
        paths: restorePaths.length > 0 ? restorePaths : undefined,
      })
      setRestoreCopy(null)
      setRestorePaths([])
      setToast({ message: t('protections.restoreStarted'), severity: 'success' })
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCopyBusy(false)
    }
  }

  const confirmDeleteCopy = async () => {
    if (!copyProtection || !deleteCopy) return
    setCopyBusy(true)
    try {
      await api.deleteCopy(copyProtection.id, deleteCopy.copy_name)
      setDeleteCopy(null)
      setToast({ message: t('common.saved'), severity: 'success' })
      void loadCopies(copyProtection)
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCopyBusy(false)
    }
  }

  const typeLabel = (type: string) =>
    type === 'volume' ? t('protections.typeVolume') : t('protections.typeFileset')
  const formatLabel = (format: string) =>
    format === 'aggregated' || format === 'aggr'
      ? t('protections.formatAggregated')
      : t('protections.formatCommon')

  return (
    <>
      <PageHeader
        title={t('protections.title')}
        subtitle={t('protections.subtitle')}
        action={
          canWrite ? (
            <Button variant="contained" startIcon={<AddIcon />} onClick={openCreate}>
              {t('protections.add')}
            </Button>
          ) : undefined
        }
      />

      {loading ? (
        <LoadingBlock />
      ) : error ? (
        <ErrorBlock message={error} />
      ) : protections.length === 0 ? (
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ py: 8, textAlign: 'center' }}>
            <ShieldOutlinedIcon sx={{ fontSize: 48, color: 'text.secondary', mb: 1 }} />
            <Typography color="text.secondary">
              {hosts.length === 0 ? t('protections.noHost') : t('protections.empty')}
            </Typography>
            {canWrite && hosts.length > 0 && (
              <Button sx={{ mt: 2 }} variant="outlined" startIcon={<AddIcon />} onClick={openCreate}>
                {t('protections.add')}
              </Button>
            )}
          </CardContent>
        </Card>
      ) : (
        <>
          <Card sx={{ border: 1, borderColor: 'divider', display: { xs: 'none', md: 'block' } }}>
            <TableContainer>
              <Table>
                <TableHead>
                  <TableRow>
                    <TableCell>{t('common.name')}</TableCell>
                    <TableCell>{t('protections.type')}</TableCell>
                    <TableCell>{t('protections.host')}</TableCell>
                    <TableCell>{t('protections.source')}</TableCell>
                    <TableCell>{t('protections.format')}</TableCell>
                    <TableCell>{t('protections.retention')}</TableCell>
                    <TableCell>{t('common.status')}</TableCell>
                    <TableCell align="right">{t('common.actions')}</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {protections.map((protection) => (
                    <TableRow key={protection.id} hover>
                      <TableCell>
                        <Typography fontWeight={600}>{protection.name}</Typography>
                        <Typography variant="caption" color="text.secondary">
                          {protection.id.slice(0, 8)}
                        </Typography>
                      </TableCell>
                      <TableCell>
                        <Chip size="small" variant="outlined" color={protection.protection_type === 'volume' ? 'secondary' : 'default'} label={typeLabel(protection.protection_type)} />
                      </TableCell>
                      <TableCell>{hostName(protection.host_id)}</TableCell>
                      <TableCell sx={{ maxWidth: 260 }}>
                        <Typography variant="body2" noWrap title={protection.source}>
                          {protection.source}
                        </Typography>
                      </TableCell>
                      <TableCell>
                        <Chip size="small" variant="outlined" label={formatLabel(protection.format)} />
                      </TableCell>
                      <TableCell>
                        {protection.retention_secs
                          ? formatDuration(protection.retention_secs)
                          : t('protections.forever')}
                      </TableCell>
                      <TableCell>
                        <EnabledChip enabled={protection.enabled} />
                      </TableCell>
                      <TableCell align="right">
                        <Tooltip title={t('protections.copies')}>
                          <IconButton onClick={() => openCopies(protection)}>
                            <Inventory2OutlinedIcon fontSize="small" />
                          </IconButton>
                        </Tooltip>
                        <Tooltip title={t('protections.backupNow')}>
                          <span>
                            <IconButton
                              color="primary"
                              disabled={!canWrite || !protection.enabled || triggering === protection.id}
                              onClick={() => void trigger(protection)}
                            >
                              <PlayArrowOutlinedIcon fontSize="small" />
                            </IconButton>
                          </span>
                        </Tooltip>
                        <Tooltip title={t('common.edit')}>
                          <span>
                            <IconButton disabled={!canWrite} onClick={() => openEdit(protection)}>
                              <EditOutlinedIcon fontSize="small" />
                            </IconButton>
                          </span>
                        </Tooltip>
                        <Tooltip title={t('common.delete')}>
                          <span>
                            <IconButton
                              color="error"
                              disabled={!canDelete}
                              onClick={() => setDeleteTarget(protection)}
                            >
                              <DeleteOutlineIcon fontSize="small" />
                            </IconButton>
                          </span>
                        </Tooltip>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          </Card>

          <Stack spacing={2} sx={{ display: { xs: 'flex', md: 'none' } }}>
            {protections.map((protection) => (
              <Card key={protection.id} sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent>
                  <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 1 }}>
                    <Box sx={{ minWidth: 0 }}>
                      <Typography fontWeight={700}>{protection.name}</Typography>
                      <Typography variant="body2" color="text.secondary">
                        {hostName(protection.host_id)}
                      </Typography>
                    </Box>
                    <EnabledChip enabled={protection.enabled} />
                  </Box>
                  <Typography variant="body2" color="text.secondary" noWrap sx={{ mt: 1.5 }}>
                    {protection.source}
                  </Typography>
                  <Box sx={{ display: 'flex', alignItems: 'center', gap: 1, mt: 1, flexWrap: 'wrap' }}>
                    <Chip size="small" variant="outlined" color={protection.protection_type === 'volume' ? 'secondary' : 'default'} label={typeLabel(protection.protection_type)} />
                    <Chip size="small" variant="outlined" label={formatLabel(protection.format)} />
                    <Typography variant="caption" color="text.secondary">
                      {protection.retention_secs
                        ? formatDuration(protection.retention_secs)
                        : t('protections.forever')}
                    </Typography>
                  </Box>
                  <Box sx={{ display: 'flex', justifyContent: 'flex-end', mt: 1 }}>
                    <IconButton onClick={() => openCopies(protection)}>
                      <Inventory2OutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton
                      color="primary"
                      disabled={!canWrite || !protection.enabled || triggering === protection.id}
                      onClick={() => void trigger(protection)}
                    >
                      <PlayArrowOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton disabled={!canWrite} onClick={() => openEdit(protection)}>
                      <EditOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton
                      color="error"
                      disabled={!canDelete}
                      onClick={() => setDeleteTarget(protection)}
                    >
                      <DeleteOutlineIcon fontSize="small" />
                    </IconButton>
                  </Box>
                </CardContent>
              </Card>
            ))}
          </Stack>
        </>
      )}

      <Dialog open={dialogOpen} onClose={saving ? undefined : () => setDialogOpen(false)} fullWidth maxWidth="sm">
        <DialogTitle>
          {step === 0 ? t('protections.chooseTypeTitle') : editing ? t('protections.editTitle') : t('protections.configureTitle')}
        </DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            {step === 0 ? (
              <>
                <TextField
                  select
                  label={t('protections.host')}
                  value={form.host_id}
                  onChange={(event) => setForm({ ...form, host_id: event.target.value })}
                  required
                  autoFocus
                >
                  {hosts.map((host) => (
                    <MenuItem key={host.id} value={host.id}>
                      {host.name}
                    </MenuItem>
                  ))}
                </TextField>
                <TextField
                  select
                  label={t('protections.type')}
                  value={form.protection_type}
                  onChange={(event) => setForm({ ...form, protection_type: event.target.value })}
                >
                  <MenuItem value="fileset">{t('protections.typeFileset')}</MenuItem>
                  <MenuItem value="volume">{t('protections.typeVolume')}</MenuItem>
                </TextField>
                <Alert severity="info">
                  {form.protection_type === 'volume'
                    ? t('protections.typeVolumeHint')
                    : t('protections.typeFilesetHint')}
                </Alert>
              </>
            ) : (
              <>
                <Box sx={{ display: 'flex', gap: 1, flexWrap: 'wrap' }}>
                  <Chip size="small" color={form.protection_type === 'volume' ? 'secondary' : 'default'} label={typeLabel(form.protection_type)} />
                  <Chip size="small" variant="outlined" label={hostName(form.host_id)} />
                  {!editing && (
                    <Chip
                      size="small"
                      variant="outlined"
                      label={t('protections.changeType')}
                      onClick={() => setStep(0)}
                      sx={{ cursor: 'pointer' }}
                    />
                  )}
                </Box>
                <TextField
                  label={t('common.name')}
                  value={form.name}
                  onChange={(event) => setForm({ ...form, name: event.target.value })}
                  onBlur={() => setTouched({ ...touched, name: true })}
                  error={touched.name && Boolean(errors.name)}
                  helperText={touched.name && errors.name ? t(errors.name) : undefined}
                  required
                  autoFocus
                />
                <TextField
                  label={form.protection_type === 'volume' ? t('protections.volumeSource') : t('protections.source')}
                  value={form.source}
                  onChange={(event) => setForm({ ...form, source: event.target.value })}
                  onBlur={() => setTouched({ ...touched, source: true })}
                  error={touched.source && Boolean(errors.source)}
                  helperText={touched.source && errors.source ? t(errors.source) : undefined}
                  required
                  placeholder={form.protection_type === 'volume' ? '/dev/sdb1 or /dev/vg/lv' : '/data or nfs://host/export'}
                />
                <TextField
                  label={t('protections.target')}
                  value={form.target}
                  onChange={(event) => setForm({ ...form, target: event.target.value })}
                  onBlur={() => setTouched({ ...touched, target: true })}
                  error={touched.target && Boolean(errors.target)}
                  helperText={
                    touched.target && errors.target
                      ? t(errors.target)
                      : t('protections.targetHint')
                  }
                />
                <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', sm: '1fr 1fr' }, gap: 2 }}>
                  <TextField
                    select
                    label={t('protections.format')}
                    value={form.format}
                    onChange={(event) => setForm({ ...form, format: event.target.value })}
                  >
                    <MenuItem value="common">{t('protections.formatCommon')}</MenuItem>
                    <MenuItem value="aggregated">{t('protections.formatAggregated')}</MenuItem>
                  </TextField>
                  <TextField
                    label={t('protections.retention')}
                    type="number"
                    value={form.retention_days}
                    onChange={(event) => setForm({ ...form, retention_days: event.target.value })}
                    onBlur={() => setTouched({ ...touched, retention_days: true })}
                    error={touched.retention_days && Boolean(errors.retention_days)}
                    helperText={
                      touched.retention_days && errors.retention_days
                        ? t(errors.retention_days)
                        : t('protections.retentionHint')
                    }
                    inputProps={{ min: 1, max: 36500 }}
                  />
                </Box>
                <FormControlLabel
                  control={
                    <Switch
                      checked={form.enabled}
                      onChange={(event) => setForm({ ...form, enabled: event.target.checked })}
                    />
                  }
                  label={t('common.enabled')}
                />
                <FormControlLabel
                  control={
                    <Switch
                      checked={form.auto_index}
                      onChange={(event) => setForm({ ...form, auto_index: event.target.checked })}
                    />
                  }
                  label={t('protections.autoIndex')}
                />
              </>
            )}
          </Stack>
        </DialogContent>
        <DialogActions>
          {step === 1 && !editing && (
            <Button onClick={() => setStep(0)} disabled={saving}>
              {t('common.back')}
            </Button>
          )}
          <Button onClick={() => setDialogOpen(false)} disabled={saving}>
            {t('common.cancel')}
          </Button>
          {step === 0 ? (
            <Button variant="contained" onClick={() => setStep(1)} disabled={!form.host_id}>
              {t('common.next')}
            </Button>
          ) : (
            <Button
              variant="contained"
              onClick={() => void save()}
              disabled={saving || !form.host_id || hasErrors}
            >
              {saving ? t('common.loading') : t('common.save')}
            </Button>
          )}
        </DialogActions>
      </Dialog>

      <ConfirmDialog
        open={Boolean(deleteTarget)}
        title={t('protections.deleteTitle')}
        body={t('protections.deleteBody')}
        busy={deleting}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void remove()}
      />
      <Drawer
        anchor="right"
        open={Boolean(copyProtection)}
        onClose={() => setCopyProtection(null)}
        slotProps={{ paper: { sx: { width: { xs: '100%', sm: 620 } } } }}
      >
        <Box sx={{ p: 3 }}>
          <Box sx={{ display: 'flex', alignItems: 'flex-start', justifyContent: 'space-between', gap: 2 }}>
            <Box>
              <Typography variant="h2" sx={{ fontSize: '1.3rem' }}>
                {t('protections.copiesTitle')}
              </Typography>
              <Typography variant="caption" color="text.secondary">
                {copyProtection?.name} · {copyProtection?.source}
              </Typography>
            </Box>
            <Box sx={{ display: 'flex', gap: 1 }}>
              <IconButton disabled={!copyProtection || copiesLoading} onClick={() => copyProtection && void loadCopies(copyProtection)}>
                <RestoreOutlinedIcon />
              </IconButton>
              <IconButton onClick={() => setCopyProtection(null)}>
                <CloseIcon />
              </IconButton>
            </Box>
          </Box>
          <Divider sx={{ my: 2 }} />
          <Box sx={{ mb: 2 }}>
            <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', mb: 1 }}>
              <Typography fontWeight={700}>{t('protections.liveMounts')}</Typography>
              <Typography variant="caption" color="text.secondary">
                {t('protections.liveMountHint')}
              </Typography>
            </Box>
            {mounts.length === 0 ? (
              <Typography variant="body2" color="text.secondary">
                {t('protections.noLiveMounts')}
              </Typography>
            ) : (
              <Stack spacing={0.8}>
                {mounts.map((mount) => (
                  <Box
                    key={mount.job_id}
                    sx={{ border: 1, borderColor: 'divider', borderRadius: 2, px: 1.2, py: 0.9 }}
                  >
                    <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
                      <Box sx={{ flex: 1, minWidth: 0 }}>
                        <Typography variant="caption" color="text.secondary">
                          {t('protections.mountPoint')}
                        </Typography>
                        <Typography variant="body2" sx={{ fontFamily: 'monospace', wordBreak: 'break-all' }}>
                          {mount.mount_point}
                        </Typography>
                        <Typography variant="caption" color="text.secondary">
                          {mount.copy_name} · {mount.state}
                        </Typography>
                      </Box>
                      <Tooltip title={t('protections.unmount')}>
                        <IconButton color="error" onClick={() => { setUnmountTarget(mount); setUnmountPassword('') }}>
                          <LinkOffOutlinedIcon fontSize="small" />
                        </IconButton>
                      </Tooltip>
                    </Box>
                  </Box>
                ))}
              </Stack>
            )}
          </Box>
          {copiesLoading ? (
            <LoadingBlock />
          ) : copiesError ? (
            <ErrorBlock message={copiesError} />
          ) : copies.length === 0 ? (
            <Box sx={{ py: 8, textAlign: 'center' }}>
              <Inventory2OutlinedIcon sx={{ fontSize: 44, color: 'text.secondary', mb: 1 }} />
              <Typography color="text.secondary">{t('protections.noCopies')}</Typography>
            </Box>
          ) : (
            <Stack spacing={2}>
              {chains.map((chain, index) => (
                <Card key={chain.key} variant="outlined">
                  <CardContent>
                    <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 1, mb: 1.5 }}>
                      <Box>
                        <Typography fontWeight={700}>{t('protections.chain', { number: chains.length - index })}</Typography>
                        <Typography variant="caption" color="text.secondary">
                          {t('protections.chainCopies', { count: chain.copies.length })}
                        </Typography>
                      </Box>
                      <Chip size="small" variant="outlined" label={`${chain.copies.length}`} />
                    </Box>
                    <Stack spacing={1}>
                      {chain.copies.map((copy, copyIndex) => (
                        <Box
                          key={copy.copy_name}
                          sx={{
                            display: 'grid',
                            gridTemplateColumns: '22px minmax(0, 1fr) auto',
                            gap: 1,
                            alignItems: 'center',
                            pl: copyIndex === 0 ? 0 : 2,
                          }}
                        >
                          <Box sx={{ width: 10, height: 10, borderRadius: '50%', bgcolor: copy.copy_type === 'full' ? 'primary.main' : 'text.disabled', ml: 0.5 }} />
                          <Box sx={{ minWidth: 0 }}>
                            <Typography variant="body2" fontWeight={600} noWrap title={copy.copy_name}>
                              {copy.copy_name}
                            </Typography>
                            <Box sx={{ display: 'flex', gap: 0.6, flexWrap: 'wrap', mt: 0.4 }}>
                              <Chip size="small" label={copy.copy_type === 'full' ? t('protections.copyFull') : t('protections.copyIncremental')} />
                              <Chip size="small" variant="outlined" label={formatLabel(copy.format)} />
                              <Chip
                                size="small"
                                color={copy.index_state === 'ready' ? 'success' : copy.index_state === 'failed' ? 'error' : 'default'}
                                variant={copy.index_state === 'ready' ? 'filled' : 'outlined'}
                                label={t(`protections.indexStates.${copy.index_state || 'missing'}`)}
                              />
                              <Typography variant="caption" color="text.secondary" sx={{ alignSelf: 'center' }}>
                                {formatUnix(copy.created_at_unix)}
                              </Typography>
                              <Typography variant="caption" color="text.secondary" sx={{ alignSelf: 'center' }}>
                                {copy.retention_until_unix
                                  ? `${t('protections.retention')}: ${formatUnix(copy.retention_until_unix)}`
                                  : t('protections.forever')}
                              </Typography>
                            </Box>
                          </Box>
                          <Box sx={{ display: 'flex', gap: 0.5 }}>
                            <Tooltip title={t('protections.liveMount')}>
                              <span>
                                <IconButton
                                  color="primary"
                                  disabled={!copy.source_path}
                                  onClick={() => openMount(copy)}
                                >
                                  <LinkOutlinedIcon fontSize="small" />
                                </IconButton>
                              </span>
                            </Tooltip>
                            <Tooltip title={t('protections.restoreCopy')}>
                              <IconButton color="primary" onClick={() => openRestore(copy)}>
                                <RestoreOutlinedIcon fontSize="small" />
                              </IconButton>
                            </Tooltip>
                            <Tooltip
                              title={
                                copy.index_state === 'ready'
                                  ? t('protections.fineGrainRestore')
                                  : t('protections.fineGrainNeedsIndex')
                              }
                            >
                              <span>
                                <IconButton
                                  color="primary"
                                  disabled={copy.format !== 'common' || copy.index_state !== 'ready'}
                                  onClick={() => {
                                    setFineCopy(copy)
                                    setRestorePaths([])
                                  }}
                                >
                                  <AccountTreeOutlinedIcon fontSize="small" />
                                </IconButton>
                              </span>
                            </Tooltip>
                            <Tooltip
                              title={
                                copy.index_state === 'ready'
                                  ? t('protections.rebuildIndex')
                                  : t('protections.generateIndex')
                              }
                            >
                              <span>
                                <IconButton
                                  color="secondary"
                                  disabled={copyBusy || copy.index_state === 'building'}
                                  onClick={() => void startIndex(copy)}
                                >
                                  <CreateNewFolderOutlinedIcon fontSize="small" />
                                </IconButton>
                              </span>
                            </Tooltip>
                            <Tooltip title={t('common.delete')}>
                              <IconButton color="error" disabled={!canDelete} onClick={() => setDeleteCopy(copy)}>
                                <DeleteOutlineIcon fontSize="small" />
                              </IconButton>
                            </Tooltip>
                          </Box>
                        </Box>
                      ))}
                    </Stack>
                  </CardContent>
                </Card>
              ))}
            </Stack>
          )}
        </Box>
      </Drawer>

      <Dialog open={Boolean(restoreCopy)} onClose={copyBusy ? undefined : () => setRestoreCopy(null)} fullWidth maxWidth="sm">
        <DialogTitle>{t('protections.restoreTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <Typography variant="body2" color="text.secondary" sx={{ wordBreak: 'break-all' }}>
              {restoreCopy?.copy_name}
            </Typography>
            {restorePaths.length > 0 && (
              <Alert severity="info" sx={{ mb: 2 }}>
                {t('protections.fineGrainChosen', { count: restorePaths.length })}
              </Alert>
            )}
            <RadioGroup
              row
              value={restoreMode}
              onChange={(event) => setRestoreMode(event.target.value as 'original' | 'new')}
            >
              <FormControlLabel value="original" control={<Radio />} label={t('protections.restoreOriginal')} />
              <FormControlLabel value="new" control={<Radio />} label={t('protections.restoreNew')} />
            </RadioGroup>
            {restoreMode === 'original' ? (
              <Alert severity="info">
                {t('protections.restoreOriginalHint', { path: copyProtection?.source })}
              </Alert>
            ) : (
              <Box sx={{ display: 'flex', gap: 1 }}>
                <TextField
                  label={t('protections.restoreTarget')}
                  value={restoreTarget}
                  onChange={(event) => setRestoreTarget(event.target.value)}
                  fullWidth
                  required
                />
                <Button
                  variant="outlined"
                  sx={{ whiteSpace: 'nowrap', height: 56 }}
                  onClick={() => setPickerOpen(true)}
                >
                  {t('jobs.choosePaths')}
                </Button>
              </Box>
            )}
            <TextField
              select
              label={t('protections.restorePolicy')}
              value={restorePolicy}
              onChange={(event) => setRestorePolicy(event.target.value as 'replace' | 'skip' | 'newer')}
            >
              <MenuItem value="replace">{t('protections.policyReplace')}</MenuItem>
              <MenuItem value="skip">{t('protections.policySkip')}</MenuItem>
              <MenuItem value="newer">{t('protections.policyNewer')}</MenuItem>
            </TextField>
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setRestoreCopy(null)} disabled={copyBusy}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            onClick={() => void submitRestore()}
            disabled={copyBusy || (restoreMode === 'new' && !restoreTarget.trim())}
          >
            {copyBusy ? t('common.loading') : t('protections.restoreStart')}
          </Button>
        </DialogActions>
      </Dialog>

      <Dialog open={Boolean(mountCopy)} onClose={copyBusy ? undefined : () => setMountCopy(null)} fullWidth maxWidth="sm">
        <DialogTitle>{t('protections.liveMountTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <Typography variant="body2" color="text.secondary" sx={{ wordBreak: 'break-all' }}>
              {mountCopy?.copy_name}
            </Typography>
            <Alert severity="info">{t('protections.liveMountWarning')}</Alert>
            <TextField
              select
              label={t('protections.mountHost')}
              value={mountHostId}
              onChange={(event) => setMountHostId(event.target.value)}
              helperText={t('protections.mountHostHint')}
            >
              {hosts
                .filter((host) => host.status === 'online' && host.os === 'linux')
                .map((host) => (
                  <MenuItem key={host.id} value={host.id}>
                    {host.name} · {host.address} · {host.os_version || host.os}
                  </MenuItem>
                ))}
            </TextField>
            <TextField
              label={t('protections.sudoPassword')}
              type="password"
              value={mountPassword}
              onChange={(event) => setMountPassword(event.target.value)}
              helperText={t('protections.sudoPasswordHint')}
              autoComplete="current-password"
            />
            <Typography variant="caption" color="text.secondary">
              {t('protections.mountTargetHint')}
            </Typography>
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setMountCopy(null)} disabled={copyBusy}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            onClick={() => void submitMount()}
            disabled={copyBusy || !mountHostId || !mountPassword}
          >
            {copyBusy ? t('common.loading') : t('protections.startMount')}
          </Button>
        </DialogActions>
      </Dialog>

      <Dialog open={Boolean(unmountTarget)} onClose={copyBusy ? undefined : () => setUnmountTarget(null)} fullWidth maxWidth="sm">
        <DialogTitle>{t('protections.unmountTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <Typography variant="body2" color="text.secondary" sx={{ fontFamily: 'monospace', wordBreak: 'break-all' }}>
              {unmountTarget?.mount_point}
            </Typography>
            <Alert severity="warning">{t('protections.unmountWarning')}</Alert>
            <TextField
              label={t('protections.sudoPassword')}
              type="password"
              value={unmountPassword}
              onChange={(event) => setUnmountPassword(event.target.value)}
              helperText={t('protections.sudoPasswordHint')}
              autoComplete="current-password"
            />
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setUnmountTarget(null)} disabled={copyBusy}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            color="error"
            onClick={() => void submitUnmount()}
            disabled={copyBusy || !unmountPassword}
          >
            {copyBusy ? t('common.loading') : t('protections.startUnmount')}
          </Button>
        </DialogActions>
      </Dialog>

      <CopyTreeDialog
        open={Boolean(fineCopy)}
        protectionId={copyProtection?.id ?? ''}
        copyName={fineCopy?.copy_name ?? ''}
        onClose={() => setFineCopy(null)}
        onConfirm={(paths) => {
          if (!fineCopy) return
          setFineCopy(null)
          openRestore(fineCopy)
          setRestorePaths(paths)
        }}
      />

      <FilePickerDialog
        open={pickerOpen}
        hostId={copyProtection?.host_id ?? ''}
        initialPaths={restoreTarget ? [restoreTarget] : []}
        onClose={() => setPickerOpen(false)}
        onConfirm={(paths) => {
          if (paths[0]) setRestoreTarget(paths[0])
          setPickerOpen(false)
        }}
      />

      <ConfirmDialog
        open={Boolean(deleteCopy)}
        title={t('protections.deleteCopyTitle')}
        body={t('protections.deleteCopyBody', { copy: deleteCopy?.copy_name ?? '' })}
        busy={copyBusy}
        onCancel={() => setDeleteCopy(null)}
        onConfirm={() => void confirmDeleteCopy()}
      />

      <Toast message={toast?.message ?? null} severity={toast?.severity} onClose={() => setToast(null)} />
    </>
  )
}
