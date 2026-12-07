import { useEffect, useState } from 'react'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Checkbox from '@mui/material/Checkbox'
import CircularProgress from '@mui/material/CircularProgress'
import Dialog from '@mui/material/Dialog'
import DialogActions from '@mui/material/DialogActions'
import DialogContent from '@mui/material/DialogContent'
import DialogTitle from '@mui/material/DialogTitle'
import IconButton from '@mui/material/IconButton'
import Typography from '@mui/material/Typography'
import ExpandLess from '@mui/icons-material/ExpandLess'
import ExpandMore from '@mui/icons-material/ExpandMore'
import FolderOutlined from '@mui/icons-material/FolderOutlined'
import InsertDriveFileOutlined from '@mui/icons-material/InsertDriveFileOutlined'
import { api } from '../api/client'
import type { CopyTreeEntry, CopyTreeListing } from '../api/types'
import { errorMessage } from '../utils'
import { useTranslation } from 'react-i18next'

type Props = {
  open: boolean
  protectionId: string
  copyName: string
  onClose: () => void
  onConfirm: (paths: string[]) => void
}

type NodeState = {
  listing?: CopyTreeListing
  loading?: boolean
  error?: string
}

function parentOf(path: string): string | null {
  if (path === '/') return null
  const idx = path.lastIndexOf('/')
  return idx <= 0 ? '/' : path.slice(0, idx)
}

function isUnder(path: string, parent: string): boolean {
  return parent === '/' ? path !== '/' : path.startsWith(`${parent}/`)
}

export function CopyTreeDialog({ open, protectionId, copyName, onClose, onConfirm }: Props) {
  const { t } = useTranslation()
  const [nodes, setNodes] = useState<Record<string, NodeState>>({})
  const [expanded, setExpanded] = useState<Record<string, boolean>>({ '/': true })
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')

  const load = async (path: string, cursor?: string | null) => {
    setNodes((current) => ({
      ...current,
      [path]: { ...current[path], loading: true, error: undefined },
    }))
    try {
      const listing = await api.listCopyTree(protectionId, copyName, path, cursor)
      setNodes((current) => {
        const previous = current[path]?.listing
        const merged = cursor && previous
          ? { ...listing, entries: [...previous.entries, ...listing.entries] }
          : listing
        return { ...current, [path]: { listing: merged, loading: false } }
      })
    } catch (err) {
      setNodes((current) => ({
        ...current,
        [path]: { ...current[path], loading: false, error: errorMessage(err) },
      }))
    }
  }

  useEffect(() => {
    if (!open) return
    setNodes({})
    setExpanded({ '/': true })
    setSelected(new Set())
    setError('')
    void load('/')
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, protectionId, copyName])

  const toggle = (path: string) => {
    const next = !expanded[path]
    setExpanded((current) => ({ ...current, [path]: next }))
    if (next && !nodes[path]?.listing) void load(path)
  }

  const coveredBy = (path: string): boolean => {
    let parent = parentOf(path)
    while (parent) {
      if (selected.has(parent)) return true
      if (parent === '/') return false
      parent = parentOf(parent)
    }
    return false
  }

  const toggleSelected = (path: string, checked: boolean) => {
    setSelected((current) => {
      const next = new Set(current)
      if (checked) {
        next.add(path)
        for (const item of [...next]) {
          if (item !== path && isUnder(item, path)) next.delete(item)
        }
      } else {
        next.delete(path)
      }
      return next
    })
  }

  const renderEntry = (entry: CopyTreeEntry, depth: number) => {
    const isDir = entry.kind === 'dir'
    const node = nodes[entry.path]
    const covered = coveredBy(entry.path)
    const checked = selected.has(entry.path) || covered
    return (
      <Box key={entry.path}>
        <Box sx={{ display: 'flex', alignItems: 'center', minHeight: 34, pl: depth * 2 }}>
          {isDir ? (
            <IconButton size="small" onClick={() => toggle(entry.path)}>
              {expanded[entry.path] ? <ExpandLess fontSize="small" /> : <ExpandMore fontSize="small" />}
            </IconButton>
          ) : (
            <Box sx={{ width: 34 }} />
          )}
          <Checkbox
            size="small"
            checked={checked}
            disabled={covered}
            onChange={(event) => toggleSelected(entry.path, event.target.checked)}
          />
          {isDir ? <FolderOutlined fontSize="small" sx={{ mr: 0.75 }} /> : <InsertDriveFileOutlined fontSize="small" sx={{ mr: 0.75 }} />}
          <Typography variant="body2" sx={{ flex: 1, minWidth: 0 }} noWrap title={entry.path}>
            {entry.name}
          </Typography>
          {!isDir && entry.size > 0 && (
            <Typography variant="caption" color="text.secondary" sx={{ mr: 1 }}>
              {entry.size} B
            </Typography>
          )}
        </Box>
        {isDir && expanded[entry.path] && (
          <Box sx={{ pl: 1 }}>
            {node?.loading && <CircularProgress size={16} sx={{ ml: 5 }} />}
            {node?.error && <Typography variant="caption" color="error" sx={{ pl: 5 }}>{node.error}</Typography>}
            {node?.listing?.entries.map((child) => renderEntry(child, depth + 1))}
            {node?.listing?.next_cursor && (
              <Button size="small" sx={{ ml: 5 }} onClick={() => void load(entry.path, node.listing?.next_cursor)}>
                {t('common.loadMore')}
              </Button>
            )}
          </Box>
        )}
      </Box>
    )
  }

  return (
    <Dialog open={open} onClose={busy ? undefined : onClose} fullWidth maxWidth="md">
      <DialogTitle>{t('protections.fineGrainTitle')}</DialogTitle>
      <DialogContent dividers>
        <Typography variant="caption" color="text.secondary" display="block" sx={{ mb: 1 }}>
          {t('protections.fineGrainHint')}
        </Typography>
        {error && <Typography color="error" variant="body2">{error}</Typography>}
        {nodes['/']?.loading && !nodes['/']?.listing && <CircularProgress size={20} />}
        {nodes['/']?.error && <Typography color="error" variant="body2">{nodes['/'].error}</Typography>}
        {nodes['/']?.listing?.entries.map((entry) => renderEntry(entry, 0))}
        {nodes['/']?.listing?.next_cursor && (
          <Button size="small" onClick={() => void load('/', nodes['/']?.listing?.next_cursor)}>
            {t('common.loadMore')}
          </Button>
        )}
        <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 2 }}>
          {t('protections.fineGrainSelected', { count: selected.size })}
        </Typography>
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose}>{t('common.cancel')}</Button>
        <Button
          variant="contained"
          disabled={selected.size === 0}
          onClick={() => {
            setBusy(true)
            try {
              onConfirm([...selected].sort())
            } finally {
              setBusy(false)
            }
          }}
        >
          {t('protections.fineGrainNext')}
        </Button>
      </DialogActions>
    </Dialog>
  )
}
