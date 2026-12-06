import Alert from '@mui/material/Alert'
import Snackbar from '@mui/material/Snackbar'
import Box from '@mui/material/Box'
import CircularProgress from '@mui/material/CircularProgress'
import { useTranslation } from 'react-i18next'

export function LoadingBlock() {
  return (
    <Box sx={{ display: 'grid', placeItems: 'center', minHeight: 220 }}>
      <CircularProgress size={30} />
    </Box>
  )
}

export function ErrorBlock({ message }: { message: string }) {
  const { t } = useTranslation()
  return (
    <Alert severity="error" sx={{ mb: 2 }}>
      {t('errors.load')}: {message}
    </Alert>
  )
}

export function Toast({
  message,
  severity = 'success',
  onClose,
}: {
  message: string | null
  severity?: 'success' | 'info' | 'warning' | 'error'
  onClose: () => void
}) {
  return (
    <Snackbar
      open={Boolean(message)}
      autoHideDuration={4000}
      onClose={onClose}
      anchorOrigin={{ vertical: 'bottom', horizontal: 'center' }}
    >
      <Alert severity={severity} onClose={onClose} variant="filled">
        {message}
      </Alert>
    </Snackbar>
  )
}
