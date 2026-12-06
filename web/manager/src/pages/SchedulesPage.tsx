import { useState } from 'react'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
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
import Typography from '@mui/material/Typography'
import AddIcon from '@mui/icons-material/Add'
import DeleteOutlineIcon from '@mui/icons-material/DeleteOutline'
import EditOutlinedIcon from '@mui/icons-material/EditOutlined'
import ScheduleOutlinedIcon from '@mui/icons-material/ScheduleOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { Sla } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { EnabledChip } from '../components/StatusChip'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { PageHeader } from '../components/PageHeader'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatDuration, formatUnix } from '../utils'
import { validateScheduleAmount } from '../validation'

type FormState = {
  protection_id: string
  amount: string
  unit: 'hours' | 'days'
  enabled: boolean
  start_immediately: boolean
}

const emptyForm: FormState = {
  protection_id: '',
  amount: '24',
  unit: 'hours',
  enabled: true,
  start_immediately: false,
}

export function SchedulesPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { data, loading, error, reload } = useApiData(async () => {
    const [protections, slas] = await Promise.all([api.listProtections(), api.listSlas()])
    return { protections, slas }
  }, [])
  const [dialogOpen, setDialogOpen] = useState(false)
  const [editing, setEditing] = useState<Sla | null>(null)
  const [form, setForm] = useState<FormState>(emptyForm)
  const [saving, setSaving] = useState(false)
  const [touchedAmount, setTouchedAmount] = useState(false)
  const [deleteTarget, setDeleteTarget] = useState<Sla | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [toast, setToast] = useState<{ message: string; severity: 'success' | 'error' } | null>(null)

  const canWrite = user?.role !== 'viewer'
  const canDelete = user?.role === 'admin'
  const protections = data?.protections ?? []
  const slas = data?.slas ?? []
  const protectionName = (id: string) => protections.find((item) => item.id === id)?.name ?? id
  const intervalError =
    validateScheduleAmount(form.amount) ??
    (Number(form.amount) * (form.unit === 'days' ? 86_400 : 3_600) > 315_360_000
      ? 'validation.interval'
      : null)

  const openCreate = () => {
    setEditing(null)
    setForm({ ...emptyForm, protection_id: protections[0]?.id ?? '' })
    setTouchedAmount(false)
    setDialogOpen(true)
  }

  const openEdit = (sla: Sla) => {
    const days = sla.interval_secs % 86_400 === 0
    setEditing(sla)
    setForm({
      protection_id: sla.protection_id,
      amount: String(days ? sla.interval_secs / 86_400 : sla.interval_secs / 3_600),
      unit: days ? 'days' : 'hours',
      enabled: sla.enabled,
      start_immediately: false,
    })
    setTouchedAmount(false)
    setDialogOpen(true)
  }

  const save = async () => {
    if (intervalError || !form.protection_id) {
      setTouchedAmount(true)
      return
    }
    const seconds = Number(form.amount) * (form.unit === 'days' ? 86_400 : 3_600)
    setSaving(true)
    try {
      if (editing) {
        await api.updateSla(editing.id, {
          interval_secs: seconds,
          enabled: form.enabled,
        })
        setToast({ message: t('common.updated'), severity: 'success' })
      } else {
        await api.createSla({
          protection_id: form.protection_id,
          interval_secs: seconds,
          enabled: form.enabled,
          start_immediately: form.start_immediately,
        })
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
      await api.deleteSla(deleteTarget.id)
      setDeleteTarget(null)
      setToast({ message: t('common.saved'), severity: 'success' })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setDeleting(false)
    }
  }

  return (
    <>
      <PageHeader
        title={t('schedules.title')}
        subtitle={t('schedules.subtitle')}
        action={
          canWrite ? (
            <Button variant="contained" startIcon={<AddIcon />} onClick={openCreate}>
              {t('schedules.add')}
            </Button>
          ) : undefined
        }
      />

      {loading ? (
        <LoadingBlock />
      ) : error ? (
        <ErrorBlock message={error} />
      ) : slas.length === 0 ? (
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ py: 8, textAlign: 'center' }}>
            <ScheduleOutlinedIcon sx={{ fontSize: 48, color: 'text.secondary', mb: 1 }} />
            <Typography color="text.secondary">
              {protections.length === 0 ? t('schedules.noProtection') : t('schedules.empty')}
            </Typography>
            {canWrite && protections.length > 0 && (
              <Button sx={{ mt: 2 }} variant="outlined" startIcon={<AddIcon />} onClick={openCreate}>
                {t('schedules.add')}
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
                    <TableCell>{t('schedules.protection')}</TableCell>
                    <TableCell>{t('schedules.interval')}</TableCell>
                    <TableCell>{t('schedules.lastRun')}</TableCell>
                    <TableCell>{t('schedules.nextRun')}</TableCell>
                    <TableCell>{t('common.status')}</TableCell>
                    <TableCell align="right">{t('common.actions')}</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {slas.map((sla) => (
                    <TableRow key={sla.id} hover>
                      <TableCell>
                        <Typography fontWeight={600}>{protectionName(sla.protection_id)}</Typography>
                        <Typography variant="caption" color="text.secondary">
                          {sla.id.slice(0, 8)}
                        </Typography>
                      </TableCell>
                      <TableCell>{formatDuration(sla.interval_secs)}</TableCell>
                      <TableCell>{formatUnix(sla.last_run_unix)}</TableCell>
                      <TableCell>{formatUnix(sla.next_run_unix)}</TableCell>
                      <TableCell>
                        <EnabledChip enabled={sla.enabled} />
                      </TableCell>
                      <TableCell align="right">
                        <IconButton disabled={!canWrite} onClick={() => openEdit(sla)}>
                          <EditOutlinedIcon fontSize="small" />
                        </IconButton>
                        <IconButton
                          color="error"
                          disabled={!canDelete}
                          onClick={() => setDeleteTarget(sla)}
                        >
                          <DeleteOutlineIcon fontSize="small" />
                        </IconButton>
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </TableContainer>
          </Card>

          <Stack spacing={2} sx={{ display: { xs: 'flex', md: 'none' } }}>
            {slas.map((sla) => (
              <Card key={sla.id} sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent>
                  <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 1 }}>
                    <Box sx={{ minWidth: 0 }}>
                      <Typography fontWeight={700}>{protectionName(sla.protection_id)}</Typography>
                      <Typography variant="body2" color="text.secondary">
                        {formatDuration(sla.interval_secs)}
                      </Typography>
                    </Box>
                    <EnabledChip enabled={sla.enabled} />
                  </Box>
                  <Typography variant="caption" color="text.secondary" sx={{ display: 'block', mt: 1.5 }}>
                    {t('schedules.nextRun')}: {formatUnix(sla.next_run_unix)}
                  </Typography>
                  <Box sx={{ display: 'flex', justifyContent: 'flex-end', mt: 1 }}>
                    <IconButton disabled={!canWrite} onClick={() => openEdit(sla)}>
                      <EditOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton
                      color="error"
                      disabled={!canDelete}
                      onClick={() => setDeleteTarget(sla)}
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
        <DialogTitle>{editing ? t('schedules.editTitle') : t('schedules.addTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <TextField
              select
              label={t('schedules.protection')}
              value={form.protection_id}
              onChange={(event) => setForm({ ...form, protection_id: event.target.value })}
              disabled={Boolean(editing)}
              required
            >
              {protections.map((protection) => (
                <MenuItem key={protection.id} value={protection.id}>
                  {protection.name}
                </MenuItem>
              ))}
            </TextField>
            <Box sx={{ display: 'grid', gridTemplateColumns: '1fr 140px', gap: 2 }}>
              <TextField
                label={t('schedules.interval')}
                type="number"
                value={form.amount}
                onChange={(event) => setForm({ ...form, amount: event.target.value })}
                onBlur={() => setTouchedAmount(true)}
                error={touchedAmount && Boolean(intervalError)}
                helperText={touchedAmount && intervalError ? t(intervalError) : undefined}
                inputProps={{ min: 1 }}
                required
              />
              <TextField
                select
                value={form.unit}
                onChange={(event) =>
                  setForm({ ...form, unit: event.target.value as FormState['unit'] })
                }
              >
                <MenuItem value="hours">{t('schedules.hours')}</MenuItem>
                <MenuItem value="days">{t('schedules.days')}</MenuItem>
              </TextField>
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
            {!editing && (
              <FormControlLabel
                control={
                  <Switch
                    checked={form.start_immediately}
                    onChange={(event) =>
                      setForm({ ...form, start_immediately: event.target.checked })
                    }
                  />
                }
                label={t('schedules.startNow')}
              />
            )}
          </Stack>
        </DialogContent>
        <DialogActions>
          <Button onClick={() => setDialogOpen(false)} disabled={saving}>
            {t('common.cancel')}
          </Button>
          <Button
            variant="contained"
            onClick={() => void save()}
            disabled={saving || !form.protection_id || Boolean(intervalError)}
          >
            {saving ? t('common.loading') : t('common.save')}
          </Button>
        </DialogActions>
      </Dialog>

      <ConfirmDialog
        open={Boolean(deleteTarget)}
        title={t('schedules.deleteTitle')}
        body={t('schedules.deleteBody')}
        busy={deleting}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void remove()}
      />
      <Toast message={toast?.message ?? null} severity={toast?.severity} onClose={() => setToast(null)} />
    </>
  )
}
