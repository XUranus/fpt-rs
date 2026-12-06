import { useCallback, useEffect, useMemo, useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Checkbox from '@mui/material/Checkbox'
import Chip from '@mui/material/Chip'
import CircularProgress from '@mui/material/CircularProgress'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import IconButton from '@mui/material/IconButton'
import List from '@mui/material/List'
import ListItem from '@mui/material/ListItem'
import ListItemButton from '@mui/material/ListItemButton'
import ListItemIcon from '@mui/material/ListItemIcon'
import ListItemText from '@mui/material/ListItemText'
import TextField from '@mui/material/TextField'
import Tooltip from '@mui/material/Tooltip'
import Typography from '@mui/material/Typography'
import ArrowUpwardIcon from '@mui/icons-material/ArrowUpward'
import ChevronRightIcon from '@mui/icons-material/ChevronRight'
import FolderOutlinedIcon from '@mui/icons-material/FolderOutlined'
import InsertDriveFileOutlinedIcon from '@mui/icons-material/InsertDriveFileOutlined'
import LinkOutlinedIcon from '@mui/icons-material/LinkOutlined'
import RefreshOutlinedIcon from '@mui/icons-material/RefreshOutlined'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import type { FsEntry, FsListing } from '../api/types'
import { findPathConflict } from '../validation'
import { errorMessage } from '../utils'

export function FilePickerDialog({
  open,
  hostId,
  initialPaths,
  onClose,
  onConfirm,
}: {
  open: boolean
  hostId: string
  initialPaths: string[]
  onClose: () => void
  onConfirm: (paths: string[]) => void
}) {
  const { t } = useTranslation()
  const [current, setCurrent] = useState('/')
  const [pathInput, setPathInput] = useState('/')
  const [listing, setListing] = useState<FsListing | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selected, setSelected] = useState<string[]>(initialPaths)
  const [checked, setChecked] = useState<Record<string, boolean>>({})
  const [conflict, setConflict] = useState<string | null>(null)

  const browse = useCallback(
    async (path: string) => {
      setLoading(true)
      setError(null)
      try {
        const result = await api.browseHost(hostId, path)
        setListing(result)
        setCurrent(result.path)
        setPathInput(result.path)
        setChecked({})
        setConflict(null)
      } catch (err) {
        setError(errorMessage(err))
      } finally {
        setLoading(false)
      }
    },
    [hostId],
  )

  useEffect(() => {
    if (!open) return
    setSelected(initialPaths)
    setChecked({})
    setConflict(null)
    void browse(initialPaths[0] ? initialPaths[0].replace(/[\\/][^\\/]*$/, '') || '/' : '/')
  }, [open, initialPaths, browse])

  const entries = listing?.entries ?? []
  const checkedPaths = useMemo(
    () => entries.filter((entry) => checked[entry.path]).map((entry) => entry.path),
    [entries, checked],
  )

  const addPaths = (paths: string[]) => {
    for (const path of paths) {
      const existing = findPathConflict(selected, path)
      if (existing) {
        setConflict(t('filePicker.conflict', { path, existing }))
        return
      }
      if (!selected.includes(path)) selected.push(path)
    }
    setSelected([...selected])
    setChecked({})
    setConflict(null)
  }

  const toggleEntry = (entry: FsEntry) => {
    setChecked((currentChecked) => ({
      ...currentChecked,
      [entry.path]: !currentChecked[entry.path],
    }))
  }

  const choose = () => {
    const paths = checkedPaths.length > 0 ? checkedPaths : [current]
    for (const path of paths) {
      const existing = findPathConflict(selected, path)
      if (existing) {
        setConflict(t('filePicker.conflict', { path, existing }))
        return
      }
    }
    onConfirm(paths.reduce<string[]>((all, path) => {
      if (!all.includes(path)) all.push(path)
      return all
    }, [...selected]))
    setSelected([])
    onClose()
  }

  return (
    <Dialog open={open} onClose={onClose} fullWidth maxWidth="md">
      <DialogTitle>{t('filePicker.title')}</DialogTitle>
      <DialogContent>
        <Box sx={{ display: 'flex', gap: 1, alignItems: 'center', mb: 1.5 }}>
          <IconButton
            disabled={!listing?.parent || loading}
            onClick={() => listing?.parent && void browse(listing.parent)}
          >
            <ArrowUpwardIcon />
          </IconButton>
          <IconButton disabled={loading} onClick={() => void browse(current)}>
            <RefreshOutlinedIcon />
          </IconButton>
          <TextField
            value={pathInput}
            onChange={(event) => setPathInput(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') void browse(pathInput)
            }}
            size="small"
          />
          <Button variant="outlined" onClick={() => void browse(pathInput)} disabled={loading}>
            {t('filePicker.go')}
          </Button>
        </Box>

        {selected.length > 0 && (
          <Box sx={{ display: 'flex', flexWrap: 'wrap', gap: 0.8, mb: 1.5 }}>
            {selected.map((path) => (
              <Chip
                key={path}
                size="small"
                label={path}
                onDelete={() => setSelected(selected.filter((item) => item !== path))}
              />
            ))}
          </Box>
        )}

        {conflict && (
          <Alert severity="warning" sx={{ mb: 1.5 }} onClose={() => setConflict(null)}>
            {conflict}
          </Alert>
        )}
        {error && (
          <Alert severity="error" sx={{ mb: 1.5 }}>
            {error}
          </Alert>
        )}

        <Box
          sx={{
            border: 1,
            borderColor: 'divider',
            borderRadius: 2,
            minHeight: 300,
            maxHeight: 420,
            overflow: 'auto',
          }}
        >
          <Box sx={{ px: 2, py: 1, bgcolor: 'action.hover', display: 'flex', justifyContent: 'space-between' }}>
            <Typography variant="caption" color="text.secondary">
              {current}
            </Typography>
            <Button size="small" onClick={() => addPaths([current])}>
              {t('filePicker.addCurrent')}
            </Button>
          </Box>
          {loading ? (
            <Box sx={{ display: 'grid', placeItems: 'center', py: 8 }}>
              <CircularProgress size={28} />
            </Box>
          ) : (
            <List dense disablePadding>
              {entries.map((entry) => {
                const isDir = entry.kind === 'dir'
                return (
                  <ListItem
                    key={entry.path}
                    disablePadding
                    secondaryAction={
                      isDir ? (
                        <Tooltip title={t('filePicker.open')}>
                          <IconButton
                            edge="end"
                            onClick={(event) => {
                              event.stopPropagation()
                              void browse(entry.path)
                            }}
                          >
                            <ChevronRightIcon />
                          </IconButton>
                        </Tooltip>
                      ) : undefined
                    }
                  >
                    <ListItemButton onClick={() => toggleEntry(entry)} dense>
                      <Checkbox
                        edge="start"
                        size="small"
                        checked={Boolean(checked[entry.path])}
                        tabIndex={-1}
                        disableRipple
                      />
                      <ListItemIcon sx={{ minWidth: 34 }}>
                        {entry.is_symlink ? (
                          <Tooltip title={t('filePicker.symlink')}>
                            <LinkOutlinedIcon color="warning" fontSize="small" />
                          </Tooltip>
                        ) : isDir ? (
                          <FolderOutlinedIcon color="primary" fontSize="small" />
                        ) : (
                          <InsertDriveFileOutlinedIcon fontSize="small" />
                        )}
                      </ListItemIcon>
                      <ListItemText
                        primary={entry.name}
                        secondary={
                          entry.is_symlink
                            ? t('filePicker.symlinkFile')
                            : isDir
                              ? t('filePicker.directory')
                              : entry.size !== null
                                ? `${entry.size} B`
                                : undefined
                        }
                        slotProps={{ primary: { noWrap: true }, secondary: { noWrap: true } }}
                      />
                    </ListItemButton>
                  </ListItem>
                )
              })}
              {entries.length === 0 && (
                <Typography color="text.secondary" sx={{ p: 3 }}>
                  {t('filePicker.empty')}
                </Typography>
              )}
            </List>
          )}
        </Box>
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose}>{t('common.cancel')}</Button>
        <Button variant="outlined" onClick={() => addPaths(checkedPaths.length ? checkedPaths : [current])}>
          {t('filePicker.addSelected')}
        </Button>
        <Button variant="contained" onClick={choose}>
          {t('filePicker.usePaths', { count: selected.length + (checkedPaths.length || 1) })}
        </Button>
      </DialogActions>
    </Dialog>
  )
}
