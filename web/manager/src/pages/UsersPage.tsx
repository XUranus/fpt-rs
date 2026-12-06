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
import Typography from '@mui/material/Typography'
import AddIcon from '@mui/icons-material/Add'
import DeleteOutlineIcon from '@mui/icons-material/DeleteOutline'
import EditOutlinedIcon from '@mui/icons-material/EditOutlined'
import ManageAccountsOutlinedIcon from '@mui/icons-material/ManageAccountsOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { Role, User } from '../api/types'
import { useAuth } from '../auth/AuthContext'
import { ConfirmDialog } from '../components/ConfirmDialog'
import { EnabledChip } from '../components/StatusChip'
import { ErrorBlock, LoadingBlock, Toast } from '../components/Feedback'
import { PageHeader } from '../components/PageHeader'
import { useApiData } from '../hooks/useApiData'
import { errorMessage, formatUnix } from '../utils'

type FormState = {
  username: string
  password: string
  role: Role
  enabled: boolean
}

const emptyForm: FormState = { username: '', password: '', role: 'operator', enabled: true }

function RoleChip({ role }: { role: Role }) {
  const { t } = useTranslation()
  const color = role === 'admin' ? 'secondary' : role === 'operator' ? 'primary' : 'default'
  return <Chip size="small" color={color} variant="outlined" label={t(`roles.${role}`)} />
}

export function UsersPage() {
  const { t } = useTranslation()
  const { user: currentUser } = useAuth()
  const { data, loading, error, reload } = useApiData(() => api.listUsers(), [])
  const [dialogOpen, setDialogOpen] = useState(false)
  const [editing, setEditing] = useState<User | null>(null)
  const [form, setForm] = useState<FormState>(emptyForm)
  const [saving, setSaving] = useState(false)
  const [deleteTarget, setDeleteTarget] = useState<User | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [toast, setToast] = useState<{ message: string; severity: 'success' | 'error' } | null>(null)

  const users = data ?? []

  const openCreate = () => {
    setEditing(null)
    setForm(emptyForm)
    setDialogOpen(true)
  }

  const openEdit = (user: User) => {
    setEditing(user)
    setForm({ username: user.username, password: '', role: user.role, enabled: user.enabled })
    setDialogOpen(true)
  }

  const save = async () => {
    setSaving(true)
    try {
      if (editing) {
        await api.updateUser(editing.id, {
          role: form.role,
          enabled: form.enabled,
          ...(form.password ? { password: form.password } : {}),
        })
        setToast({ message: t('common.updated'), severity: 'success' })
      } else {
        await api.createUser({
          username: form.username,
          password: form.password,
          role: form.role,
          enabled: form.enabled,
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
      await api.deleteUser(deleteTarget.id)
      setDeleteTarget(null)
      setToast({ message: t('common.saved'), severity: 'success' })
      reload()
    } catch (err) {
      setToast({ message: errorMessage(err), severity: 'error' })
    } finally {
      setDeleting(false)
    }
  }

  const invalidPassword = !editing && form.password.length < 8
  const invalidEditPassword = Boolean(editing) && form.password.length > 0 && form.password.length < 8

  return (
    <>
      <PageHeader
        title={t('users.title')}
        subtitle={t('users.subtitle')}
        action={
          <Button variant="contained" startIcon={<AddIcon />} onClick={openCreate}>
            {t('users.add')}
          </Button>
        }
      />

      {loading ? (
        <LoadingBlock />
      ) : error ? (
        <ErrorBlock message={error} />
      ) : users.length === 0 ? (
        <Card sx={{ border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ py: 8, textAlign: 'center' }}>
            <ManageAccountsOutlinedIcon sx={{ fontSize: 48, color: 'text.secondary', mb: 1 }} />
            <Typography color="text.secondary">{t('users.empty')}</Typography>
          </CardContent>
        </Card>
      ) : (
        <>
          <Card sx={{ border: 1, borderColor: 'divider', display: { xs: 'none', md: 'block' } }}>
            <TableContainer>
              <Table>
                <TableHead>
                  <TableRow>
                    <TableCell>{t('common.username')}</TableCell>
                    <TableCell>{t('common.role')}</TableCell>
                    <TableCell>{t('common.status')}</TableCell>
                    <TableCell>{t('common.created')}</TableCell>
                    <TableCell align="right">{t('common.actions')}</TableCell>
                  </TableRow>
                </TableHead>
                <TableBody>
                  {users.map((user) => (
                    <TableRow key={user.id} hover>
                      <TableCell>
                        <Typography fontWeight={600}>{user.username}</Typography>
                        <Typography variant="caption" color="text.secondary">
                          {user.id === currentUser?.id ? 'current session' : user.id.slice(0, 8)}
                        </Typography>
                      </TableCell>
                      <TableCell>
                        <RoleChip role={user.role} />
                      </TableCell>
                      <TableCell>
                        <EnabledChip enabled={user.enabled} />
                      </TableCell>
                      <TableCell>{formatUnix(user.created_at_unix)}</TableCell>
                      <TableCell align="right">
                        <IconButton onClick={() => openEdit(user)}>
                          <EditOutlinedIcon fontSize="small" />
                        </IconButton>
                        <IconButton
                          color="error"
                          disabled={user.id === currentUser?.id}
                          onClick={() => setDeleteTarget(user)}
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
            {users.map((user) => (
              <Card key={user.id} sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent>
                  <Box sx={{ display: 'flex', justifyContent: 'space-between', gap: 1 }}>
                    <Box sx={{ minWidth: 0 }}>
                      <Typography fontWeight={700}>{user.username}</Typography>
                      <Typography variant="caption" color="text.secondary">
                        {user.id === currentUser?.id ? 'current session' : user.id.slice(0, 8)}
                      </Typography>
                    </Box>
                    <RoleChip role={user.role} />
                  </Box>
                  <Box sx={{ mt: 1 }}>
                    <EnabledChip enabled={user.enabled} />
                  </Box>
                  <Box sx={{ display: 'flex', justifyContent: 'flex-end', mt: 1 }}>
                    <IconButton onClick={() => openEdit(user)}>
                      <EditOutlinedIcon fontSize="small" />
                    </IconButton>
                    <IconButton
                      color="error"
                      disabled={user.id === currentUser?.id}
                      onClick={() => setDeleteTarget(user)}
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
        <DialogTitle>{editing ? t('users.editTitle') : t('users.addTitle')}</DialogTitle>
        <DialogContent>
          <Stack spacing={2.2} sx={{ pt: 1 }}>
            <TextField
              label={t('common.username')}
              value={form.username}
              onChange={(event) => setForm({ ...form, username: event.target.value })}
              disabled={Boolean(editing)}
              required
              autoFocus
            />
            <TextField
              label={t('common.password')}
              type="password"
              value={form.password}
              onChange={(event) => setForm({ ...form, password: event.target.value })}
              helperText={t('users.passwordHint')}
              required={!editing}
            />
            <TextField
              select
              label={t('common.role')}
              value={form.role}
              onChange={(event) => setForm({ ...form, role: event.target.value as Role })}
              helperText={t('users.roleHint')}
            >
              <MenuItem value="viewer">{t('roles.viewer')}</MenuItem>
              <MenuItem value="operator">{t('roles.operator')}</MenuItem>
              <MenuItem value="admin">{t('roles.admin')}</MenuItem>
            </TextField>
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
            disabled={saving || !form.username.trim() || invalidPassword || invalidEditPassword}
          >
            {saving ? t('common.loading') : t('common.save')}
          </Button>
        </DialogActions>
      </Dialog>

      <ConfirmDialog
        open={Boolean(deleteTarget)}
        title={t('users.deleteTitle')}
        body={t('users.deleteBody')}
        busy={deleting}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void remove()}
      />
      <Toast message={toast?.message ?? null} severity={toast?.severity} onClose={() => setToast(null)} />
    </>
  )
}
