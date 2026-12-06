import { useState } from 'react'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Chip from '@mui/material/Chip'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import FormControlLabel from '@mui/material/FormControlLabel'
import IconButton from '@mui/material/IconButton'
import MenuItem from '@mui/material/MenuItem'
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
import DeleteOutlineIcon from '@mui/icons-material/DeleteOutline'
import EditOutlinedIcon from '@mui/icons-material/EditOutlined'
import PlayArrowOutlinedIcon from '@mui/icons-material/PlayArrowOutlined'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { Protection } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { EnabledChip } from '../components/StatusChip'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { PageHeader } from '../components/PageHeader'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatDuration } from '../utils'
import { validateLocation, validateProtectionName, validateRetentionDays } from '../validation'

type FormState = {
  host_id: string
  name: string
  source: string
  target: string
  format: string
  retention_days: string
  enabled: boolean
}

const emptyForm: FormState = {
  host_id: '',
  name: '',
  source: '',
  target: '',
  format: 'common',
  retention_days: '',
  enabled: true,
}

export function ProtectionsPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { data, loading, error, reload } = useApiData(async () => {
    const [hosts, protections] = await Promise.all([api.listHosts(), api.listProtections()])
    return { hosts, protections }
  }, [])
  const [dialogOpen, setDialogOpen] = useState(false)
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
    setForm({ ...emptyForm, host_id: hosts[0]?.id ?? '' })
    setTouched({ name: false, source: false, target: false, retention_days: false })
    setDialogOpen(true)
  }

  const openEdit = (protection: Protection) => {
    setEditing(protection)
    setForm({
      host_id: protection.host_id,
      name: protection.name,
      source: protection.source,
      target: protection.target,
      format: protection.format,
      retention_days: protection.retention_secs
        ? String(Math.round(protection.retention_secs / 86_400))
        : '',
      enabled: protection.enabled,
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
      source: form.source,
      target: form.target,
      format: form.format,
      retention_secs: form.retention_days ? Number(form.retention_days) * 86_400 : null,
      enabled: form.enabled,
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
                  <Box sx={{ display: 'flex', alignItems: 'center', gap: 1, mt: 1 }}>
                    <Chip size="small" variant="outlined" label={formatLabel(protection.format)} />
                    <Typography variant="caption" color="text.secondary">
                      {protection.retention_secs
                        ? formatDuration(protection.retention_secs)
                        : t('protections.forever')}
                    </Typography>
                  </Box>
                  <Box sx={{ display: 'flex', justifyContent: 'flex-end', mt: 1 }}>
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
        <DialogTitle>{editing ? t('protections.editTitle') : t('protections.addTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <TextField
              select
              label={t('protections.host')}
              value={form.host_id}
              onChange={(event) => setForm({ ...form, host_id: event.target.value })}
              required
              disabled={Boolean(editing)}
            >
              {hosts.map((host) => (
                <MenuItem key={host.id} value={host.id}>
                  {host.name}
                </MenuItem>
              ))}
            </TextField>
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
              label={t('protections.source')}
              value={form.source}
              onChange={(event) => setForm({ ...form, source: event.target.value })}
              onBlur={() => setTouched({ ...touched, source: true })}
              error={touched.source && Boolean(errors.source)}
              helperText={touched.source && errors.source ? t(errors.source) : undefined}
              required
              placeholder="/data or nfs://host/export"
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
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setDialogOpen(false)} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            onClick={() => void save()}
            disabled={saving || !form.host_id || hasErrors}
          >
            {saving ? t('common.loading') : t('common.save')}
          </Button>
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
      <Toast message={toast?.message ?? null} severity={toast?.severity} onClose={() => setToast(null)} />
    </>
  )
}
