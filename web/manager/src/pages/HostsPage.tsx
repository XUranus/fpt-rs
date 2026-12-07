import { useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import IconButton from '@mui/material/IconButton'
import Stack from '@mui/material/Stack'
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
import NetworkCheckOutlinedIcon from '@mui/icons-material/NetworkCheckOutlined'
import DeleteOutlineIcon from '@mui/icons-material/DeleteOutline'
import EditOutlinedIcon from '@mui/icons-material/EditOutlined'
import DnsOutlinedIcon from '@mui/icons-material/DnsOutlined'
import AppleIcon from '@mui/icons-material/Apple'
import WindowIcon from '@mui/icons-material/Window'
import TerminalIcon from '@mui/icons-material/Terminal'
import ComputerOutlinedIcon from '@mui/icons-material/ComputerOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { AgentCheck, Host } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { PageHeader } from '../components/PageHeader'
import { StatusChip } from '../components/StatusChip'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatUnix } from '../utils'
import { validateAddress, validateAgentUrl, validateDisplayName } from '../validation'

type FormState = { name: string; address: string; agent_url: string }
const emptyForm: FormState = { name: '', address: '', agent_url: '' }

function agentPort(url: string) {
  try {
    const parsed = new URL(url)
    return parsed.port || (parsed.protocol === 'https:' ? '443' : '80')
  } catch {
    return '—'
  }
}

function formatMemory(bytes: number) {
  if (!bytes) return '—'
  const gib = bytes / 1024 / 1024 / 1024
  return `${gib.toFixed(gib >= 10 ? 0 : 1)} GiB`
}

function OsIcon({ os }: { os: string }) {
  const value = os.toLowerCase()
  const Icon = value.includes('win') ? WindowIcon : value.includes('mac') ? AppleIcon : value.includes('linux') ? TerminalIcon : ComputerOutlinedIcon
  return <Icon sx={{ fontSize: 18, color: 'text.secondary' }} />
}

export function HostsPage() {
  const { t } = useTranslation()
  const { user } = useAuth()
  const { data, loading, error, reload } = useApiData(() => api.listHosts(), [])
  const [dialogOpen, setDialogOpen] = useState(false)
  const [editing, setEditing] = useState<Host | null>(null)
  const [form, setForm] = useState<FormState>(emptyForm)
  const [saving, setSaving] = useState(false)
  const [touched, setTouched] = useState({ name: false, address: false, agent_url: false })
  const [check, setCheck] = useState<AgentCheck | null>(null)
  const [checking, setChecking] = useState(false)
  const [checkingHost, setCheckingHost] = useState<string | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<Host | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [toast, setToast] = useState<{ message: string; severity: 'success' | 'error' } | null>(null)

  const canWrite = user?.role !== 'viewer'
  const canDelete = user?.role === 'admin'
  const hosts = data ?? []
  const errors = {
    name: validateDisplayName(form.name),
    address: validateAddress(form.address),
    agent_url: validateAgentUrl(form.agent_url),
  }
  const hasErrors = Boolean(errors.name || errors.address || errors.agent_url)

  const openCreate = () => {
    setEditing(null)
    setForm(emptyForm)
    setTouched({ name: false, address: false, agent_url: false })
    setCheck(null)
    setDialogOpen(true)
  }

  const openEdit = (host: Host) => {
    setEditing(host)
    setForm({ name: host.name, address: host.address, agent_url: host.agent_url })
    setTouched({ name: false, address: false, agent_url: false })
    setCheck(null)
    setDialogOpen(true)
  }

  const testAgent = async () => {
    setChecking(true)
    setCheck(null)
    try {
      setCheck(await api.probeAgent(form.agent_url))
    } catch (err) {
      setCheck({
        ok: false,
        status: 'unreachable',
        latency_ms: 0,
        tasks: null,
        error: errorMessage(err),
      })
    } finally {
      setChecking(false)
    }
  }

  const recheck = async (host: Host) => {
    setCheckingHost(host.id)
    try {
      const result = await api.checkHost(host.id)
      setToast({
        message: result.ok ? t('hosts.handshakeOk') : t('hosts.handshakeFail'),
        severity: result.ok ? 'success' : 'error',
      })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setCheckingHost(null)
    }
  }

  const save = async () => {
    if (hasErrors) {
      setTouched({ name: true, address: true, agent_url: true })
      return
    }
    setSaving(true)
    try {
      if (editing) {
        await api.updateHost(editing.id, form)
        setToast({ message: t('common.updated'), severity: 'success' })
      } else {
        await api.createHost(form)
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
      await api.deleteHost(deleteTarget.id)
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
        title={t('hosts.title')}
        subtitle={t('hosts.subtitle')}
        action={
          canWrite ? (
            <Button variant="contained" startIcon={<AddIcon />} onClick={openCreate}>
              {t('hosts.add')}
            </Button>
          ) : undefined
        }
      />

      {loading ? (
        <LoadingBlock />
      ) : error ? (
        <ErrorBlock message={error} />
      ) : hosts.length === 0 ? (
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ py: 8, textAlign: 'center' }}>
            <DnsOutlinedIcon sx={{ fontSize: 48, color: 'text.secondary', mb: 1 }} />
            <Typography color="text.secondary">{t('hosts.empty')}</Typography>
            {canWrite && (
              <Button sx={{ mt: 2 }} variant="outlined" startIcon={<AddIcon />} onClick={openCreate}>
                {t('hosts.add')}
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
                    <TableCell>{t('hosts.agent')}</TableCell>
                    <TableCell>{t('hosts.ipAddress')}</TableCell>
                    <TableCell>{t('hosts.management')}</TableCell>
                    <TableCell>{t('hosts.hardware')}</TableCell>
                    <TableCell>{t('common.status')}</TableCell>
                    <TableCell>{t('hosts.registeredAt')}</TableCell>
                    <TableCell align="right">{t('common.actions')}</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {hosts.map((host) => (
                    <TableRow key={host.id} hover>
                      <TableCell>
                        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1 }}>
                          <OsIcon os={host.os} />
                          <Box sx={{ minWidth: 0 }}>
                            <Typography fontWeight={600}>{host.name}</Typography>
                            <Typography variant="caption" color="text.secondary" noWrap>
                              {host.hostname || host.os_version || host.id.slice(0, 8)}
                            </Typography>
                          </Box>
                        </Box>
                      </TableCell>
                      <TableCell>{host.address || '—'}</TableCell>
                      <TableCell>
                        <Typography variant="body2">:{agentPort(host.agent_url)}</Typography>
                        <Typography variant="caption" color="text.secondary">Agent API</Typography>
                      </TableCell>
                      <TableCell sx={{ maxWidth: 300 }}>
                        <Typography variant="body2" noWrap title={host.cpu_model}>
                          {host.cpu_model || '—'}
                        </Typography>
                        <Typography variant="caption" color="text.secondary">
                          {host.cpu_count ? `${host.cpu_count} ${t('hosts.cores')}` : '—'} · {formatMemory(host.memory_bytes)}
                        </Typography>
                      </TableCell>
                      <TableCell>
                        <StatusChip status={host.status} />
                      </TableCell>
                      <TableCell>{formatUnix(host.created_at_unix)}</TableCell>
                      <TableCell align="right">
                        <Tooltip title={t('hosts.check')}>
                          <span>
                            <IconButton
                              disabled={!canWrite || checkingHost === host.id}
                              onClick={() => void recheck(host)}
                            >
                              <NetworkCheckOutlinedIcon fontSize="small" />
                            </IconButton>
                          </span>
                        </Tooltip>
                        <Tooltip title={t('common.edit')}>
                          <span>
                            <IconButton disabled={!canWrite} onClick={() => openEdit(host)}>
                              <EditOutlinedIcon fontSize="small" />
                            </IconButton>
                          </span>
                        </Tooltip>
                        <Tooltip title={t('common.delete')}>
                          <span>
                            <IconButton
                              disabled={!canDelete}
                              color="error"
                              onClick={() => setDeleteTarget(host)}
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
            {hosts.map((host) => (
              <Card key={host.id} sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent>
                  <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 2 }}>
                    <Box sx={{ minWidth: 0, display: 'flex', alignItems: 'center', gap: 1 }}>
                      <OsIcon os={host.os} />
                      <Box sx={{ minWidth: 0 }}>
                        <Typography fontWeight={700}>{host.name}</Typography>
                        <Typography variant="body2" color="text.secondary" noWrap>
                          {host.hostname || host.os_version || host.address || '—'}
                        </Typography>
                      </Box>
                    </Box>
                    <StatusChip status={host.status} />
                  </Box>
                  <Typography variant="caption" color="text.secondary" sx={{ display: 'block', mt: 1 }}>
                    {host.address || '—'}:{agentPort(host.agent_url)} · {host.cpu_count ? `${host.cpu_count} ${t('hosts.cores')}` : '—'} · {formatMemory(host.memory_bytes)}
                  </Typography>
                  <Box sx={{ display: 'flex', justifyContent: 'flex-end', mt: 1 }}>
                    <IconButton
                      disabled={!canWrite || checkingHost === host.id}
                      onClick={() => void recheck(host)}
                    >
                      <NetworkCheckOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton disabled={!canWrite} onClick={() => openEdit(host)}>
                      <EditOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton
                      disabled={!canDelete}
                      color="error"
                      onClick={() => setDeleteTarget(host)}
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
        <DialogTitle>{editing ? t('hosts.editTitle') : t('hosts.addTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <TextField
              label={t('hosts.name')}
              value={form.name}
              onChange={(event) => setForm({ ...form, name: event.target.value })}
              onBlur={() => setTouched({ ...touched, name: true })}
              error={touched.name && Boolean(errors.name)}
              helperText={touched.name && errors.name ? t(errors.name) : undefined}
              required
              autoFocus
            />
            <TextField
              label={t('hosts.address')}
              value={form.address}
              onChange={(event) => setForm({ ...form, address: event.target.value })}
              onBlur={() => setTouched({ ...touched, address: true })}
              error={touched.address && Boolean(errors.address)}
              helperText={touched.address && errors.address ? t(errors.address) : undefined}
            />
            <Box sx={{ display: 'flex', gap: 1, alignItems: 'flex-start' }}>
              <TextField
                label={t('hosts.agentUrl')}
                value={form.agent_url}
                onChange={(event) => {
                  setForm({ ...form, agent_url: event.target.value })
                  setCheck(null)
                }}
                onBlur={() => setTouched({ ...touched, agent_url: true })}
                error={touched.agent_url && Boolean(errors.agent_url)}
                helperText={
                  touched.agent_url && errors.agent_url
                    ? t(errors.agent_url)
                    : t('hosts.agentUrlHint')
                }
                required
                placeholder="https://10.0.0.12:3900"
              />
              <Button
                variant="outlined"
                sx={{ mt: 0.25, whiteSpace: 'nowrap', height: 40 }}
                disabled={checking || Boolean(errors.agent_url)}
                onClick={() => void testAgent()}
              >
                {checking ? t('hosts.checking') : t('hosts.check')}
              </Button>
            </Box>
            {check && (
              <Alert severity={check.ok ? 'success' : 'error'}>
                <Typography fontWeight={700}>
                  {check.ok ? t('hosts.handshakeOk') : t('hosts.handshakeFail')}
                </Typography>
                <Typography variant="body2">
                  {check.ok
                    ? `${t('hosts.latency', { ms: check.latency_ms })}${
                        check.tasks !== null
                          ? ` · ${t('hosts.agentTasks', { count: check.tasks })}`
                          : ''
                      }`
                    : check.error}
                </Typography>
              </Alert>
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
            disabled={saving || hasErrors}
          >
            {saving ? t('common.loading') : t('common.save')}
          </Button>
        </DialogActions>
      </Dialog>

      <ConfirmDialog
        open={Boolean(deleteTarget)}
        title={t('hosts.deleteTitle')}
        body={t('hosts.deleteBody')}
        busy={deleting}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void remove()}
      />
      <Toast
        message={toast?.message ?? null}
        severity={toast?.severity}
        onClose={() => setToast(null)}
      />
    </>
  )
}
