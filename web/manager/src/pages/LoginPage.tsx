import { useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import CircularProgress from '@mui/material/CircularProgress'
import Divider from '@mui/material/Divider'
import TextField from '@mui/material/TextField'
import Typography from '@mui/material/Typography'
import CheckCircleOutlineIcon from '@mui/icons-material/CheckCircleOutline'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import { Navigate, useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { useAuth } from '../auth/AuthContext'
import { errorMessage } from '../utils'

export function LoginPage() {
  const { t } = useTranslation()
  const { user, login, ready } = useAuth()
  const navigate = useNavigate()
  const location = useLocation()
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const from = (location.state as { from?: string } | null)?.from ?? '/'

  if (ready && user) return <Navigate to={from} replace />

  const submit = async (event: React.FormEvent) => {
    event.preventDefault()
    setBusy(true)
    setError(null)
    try {
      await login(username, password)
      navigate(from, { replace: true })
    } catch (err) {
      setError(errorMessage(err))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Box
      sx={{
        minHeight: '100vh',
        display: 'grid',
        gridTemplateColumns: { xs: '1fr', md: 'minmax(0, 1.15fr) minmax(420px, 0.85fr)' },
        bgcolor: 'background.default',
      }}
    >
      <Box
        sx={{
          display: { xs: 'none', md: 'flex' },
          flexDirection: 'column',
          justifyContent: 'space-between',
          p: 7,
          color: '#ecfeff',
          background:
            'radial-gradient(circle at 20% 20%, rgba(94,234,212,0.24), transparent 34%), linear-gradient(145deg, #062a2a 0%, #0b1220 58%, #0f1d3a 100%)',
        }}
      >
        <Box sx={{ display: 'flex', alignItems: 'center', gap: 1.5 }}>
          <Box
            sx={{
              width: 44,
              height: 44,
              borderRadius: '14px',
              display: 'grid',
              placeItems: 'center',
              bgcolor: 'rgba(94,234,212,0.16)',
              border: '1px solid rgba(94,234,212,0.3)',
            }}
          >
            <ShieldOutlinedIcon />
          </Box>
          <Typography variant="h3" sx={{ fontSize: '1.1rem' }}>
            {t('appName')}
          </Typography>
        </Box>

        <Box sx={{ maxWidth: 600 }}>
          <Typography
            sx={{
              fontSize: { md: '2.9rem', lg: '3.4rem' },
              lineHeight: 1.08,
              fontWeight: 800,
              letterSpacing: '-0.04em',
            }}
          >
            {t('login.heroTitle')}
          </Typography>
          <Typography sx={{ mt: 3, color: 'rgba(236,254,255,0.72)', fontSize: '1.05rem', lineHeight: 1.7 }}>
            {t('login.heroBody')}
          </Typography>
          <Box sx={{ mt: 4, display: 'grid', gap: 1.5 }}>
            {[t('login.feature1'), t('login.feature2'), t('login.feature3')].map((item) => (
              <Box key={item} sx={{ display: 'flex', gap: 1.4, alignItems: 'center' }}>
                <CheckCircleOutlineIcon sx={{ color: '#5eead4' }} />
                <Typography color="rgba(236,254,255,0.88)">{item}</Typography>
              </Box>
            ))}
          </Box>
        </Box>

        <Typography variant="caption" sx={{ color: 'rgba(236,254,255,0.48)' }}>
          Backup engine runs independently · Management API v1 · FPT
        </Typography>
      </Box>

      <Box sx={{ display: 'grid', placeItems: 'center', p: { xs: 2.5, sm: 5 } }}>
        <Card sx={{ width: '100%', maxWidth: 430, border: 1, borderColor: 'divider' }}>
          <CardContent sx={{ p: { xs: 3, sm: 4.5 } }}>
            <Box sx={{ display: { xs: 'flex', md: 'none' }, alignItems: 'center', gap: 1.2, mb: 3 }}>
              <Box
                sx={{
                  width: 38,
                  height: 38,
                  borderRadius: '12px',
                  display: 'grid',
                  placeItems: 'center',
                  color: '#fff',
                  background: 'linear-gradient(135deg, #0f766e 0%, #1d4ed8 100%)',
                }}
              >
                <ShieldOutlinedIcon fontSize="small" />
              </Box>
              <Typography fontWeight={800}>{t('appName')}</Typography>
            </Box>

            <Typography variant="h2" sx={{ fontSize: '1.8rem' }}>
              {t('login.title')}
            </Typography>
            <Typography color="text.secondary" sx={{ mt: 0.8, mb: 3.2 }}>
              {t('login.subtitle')}
            </Typography>

            <Box component="form" onSubmit={submit} sx={{ display: 'grid', gap: 2 }}>
              <TextField
                label={t('login.username')}
                value={username}
                onChange={(event) => setUsername(event.target.value)}
                autoComplete="username"
                autoFocus
                required
              />
              <TextField
                label={t('login.password')}
                type="password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                autoComplete="current-password"
                required
              />
              {error && <Alert severity="error">{error}</Alert>}
              <Button
                type="submit"
                size="large"
                variant="contained"
                disabled={busy || !username || !password}
                sx={{ mt: 0.5, height: 46 }}
              >
                {busy ? (
                  <CircularProgress color="inherit" size={22} />
                ) : (
                  t('login.submit')
                )}
              </Button>
            </Box>

            <Divider sx={{ my: 3 }} />
            <Typography variant="caption" color="text.secondary">
              ProtectManager 0.1 · Responsive console · EN / 中文
            </Typography>
          </CardContent>
        </Card>
      </Box>
    </Box>
  )
}
