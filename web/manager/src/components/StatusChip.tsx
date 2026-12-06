import Chip from '@mui/material/Chip'
import type { ChipProps } from '@mui/material/Chip'
import { useTranslation } from 'react-i18next'

const colors: Record<string, ChipProps['color']> = {
  completed: 'success',
  online: 'success',
  enabled: 'success',
  running: 'info',
  starting: 'info',
  copying: 'info',
  scanning: 'info',
  failed: 'error',
  killed: 'error',
  unreachable: 'error',
  unconfigured: 'warning',
  checking: 'info',
  stopped: 'default',
  registered: 'default',
  offline: 'default',
  unknown: 'default',
}

export function StatusChip({ status }: { status: string }) {
  const { t } = useTranslation()
  const key = status.toLowerCase()
  const label = t(`common.${key}`, {
    defaultValue: t(`jobs.states.${key}`, { defaultValue: status }),
  })
  return (
    <Chip
      size="small"
      color={colors[key] ?? 'default'}
      label={label}
      variant={colors[key] === 'default' ? 'outlined' : 'filled'}
    />
  )
}

export function EnabledChip({ enabled }: { enabled: boolean }) {
  const { t } = useTranslation()
  return (
    <Chip
      size="small"
      color={enabled ? 'success' : 'default'}
      variant={enabled ? 'filled' : 'outlined'}
      label={enabled ? t('common.enabled') : t('common.disabled')}
    />
  )
}
