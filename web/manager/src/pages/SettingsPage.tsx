import { useState } from 'react'
import Alert from '@mui/material/Alert'
import Box from '@mui/material/Box'
import Button from '@mui/material/Button'
import Card from '@mui/material/Card'
import CardContent from '@mui/material/CardContent'
import Chip from '@mui/material/Chip'
import Divider from '@mui/material/Divider'
import MenuItem from '@mui/material/MenuItem'
import Stack from '@mui/material/Stack'
import Tab from '@mui/material/Tab'
import Tabs from '@mui/material/Tabs'
import TextField from '@mui/material/TextField'
import Typography from '@mui/material/Typography'
import useMediaQuery from '@mui/material/useMediaQuery'
import { useTheme } from '@mui/material/styles'
import DarkModeOutlinedIcon from '@mui/icons-material/DarkModeOutlined'
import LightModeOutlinedIcon from '@mui/icons-material/LightModeOutlined'
import LanguageOutlinedIcon from '@mui/icons-material/LanguageOutlined'
import StorageOutlinedIcon from '@mui/icons-material/StorageOutlined'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import ScheduleOutlinedIcon from '@mui/icons-material/ScheduleOutlined'
import ContentCopyOutlinedIcon from '@mui/icons-material/ContentCopyOutlined'
import { useNavigate, useParams } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { api } from '../api/client'
import { PageHeader } from '../components/PageHeader'
import { ErrorBlock, LoadingBlock } from '../components/Feedback'
import { useApiData } from '../hooks/useApiData'
import { useColorMode } from '../theme-mode'
import { getActiveTimeZone, setActiveTimeZone } from '../utils'

const sections = ['general', 'appearance', 'system'] as const
type Section = (typeof sections)[number]

const timezones = [
  'UTC',
  'Asia/Shanghai',
  'Asia/Hong_Kong',
  'Asia/Taipei',
  'Asia/Tokyo',
  'Asia/Seoul',
  'Asia/Singapore',
  'Asia/Bangkok',
  'Asia/Kolkata',
  'Asia/Dubai',
  'Europe/London',
  'Europe/Paris',
  'Europe/Berlin',
  'Europe/Moscow',
  'America/New_York',
  'America/Chicago',
  'America/Denver',
  'America/Los_Angeles',
  'America/Sao_Paulo',
  'Australia/Sydney',
  'Pacific/Auckland',
]

function formatBytes(value: number) {
  if (!value) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  const index = Math.min(Math.floor(Math.log(value) / Math.log(1024)), units.length - 1)
  return `${(value / Math.pow(1024, index)).toFixed(index === 0 ? 0 : 1)} ${units[index]}`
}

function InfoRow({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1200)
    } catch {
      // Clipboard may be unavailable outside a secure context.
    }
  }
  return (
    <Box
      sx={{
        display: 'grid',
        gridTemplateColumns: { xs: '1fr', sm: 'minmax(180px, 0.55fr) minmax(0, 1fr) auto' },
        gap: { xs: 0.5, sm: 2 },
        alignItems: 'center',
        py: 1.4,
        borderBottom: 1,
        borderColor: 'divider',
        '&:last-of-type': { borderBottom: 0 },
      }}
    >
      <Typography variant="body2" color="text.secondary" fontWeight={700}>
        {label}
      </Typography>
      <Typography
        variant="body2"
        sx={{ fontFamily: mono ? 'ui-monospace, SFMono-Regular, Menlo, monospace' : undefined, wordBreak: 'break-all' }}
      >
        {value || '—'}
      </Typography>
      <Button size="small" startIcon={<ContentCopyOutlinedIcon />} onClick={() => void copy()}>
        {copied ? t('common.copied') : t('common.copy')}
      </Button>
    </Box>
  )
}

export function SettingsPage() {
  const { t, i18n } = useTranslation()
  const params = useParams()
  const navigate = useNavigate()
  const { mode, toggle } = useColorMode()
  const theme = useTheme()
  const desktop = useMediaQuery(theme.breakpoints.up('lg'))
  const [timeZone, setTimeZone] = useState(getActiveTimeZone())
  const { data, loading, error } = useApiData(async () => api.systemInfo(), [])
  const section = sections.includes(params.section as Section) ? (params.section as Section) : 'general'

  const changeTimeZone = (value: string) => {
    setTimeZone(value)
    setActiveTimeZone(value)
  }

  return (
    <>
      <PageHeader title={t('settings.title')} subtitle={t('settings.subtitle')} />
      <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', lg: '230px minmax(0, 1fr)' }, gap: 2.5 }}>
        <Card sx={{ border: 1, borderColor: 'divider', alignSelf: 'start' }}>
          <Tabs
            orientation={desktop ? 'vertical' : 'horizontal'}
            value={section}
            onChange={(_, value) => navigate(`/settings/${value}`)}
            variant="scrollable"
            sx={{ p: 1, '& .MuiTab-root': { alignItems: 'flex-start', borderRadius: 2, minHeight: 48 } }}
          >
            <Tab value="general" label={t('settings.general')} />
            <Tab value="appearance" label={t('settings.appearance')} />
            <Tab value="system" label={t('settings.system')} />
          </Tabs>
        </Card>

        <Box>
          {section === 'general' && (
            <Card sx={{ border: 1, borderColor: 'divider' }}>
              <CardContent sx={{ p: { xs: 2, sm: 3 } }}>
                <Typography variant="h3">{t('settings.generalTitle')}</Typography>
                <Typography color="text.secondary" variant="body2" sx={{ mt: 0.5, mb: 2.5 }}>
                  {t('settings.generalHint')}
                </Typography>
                <TextField
                  select
                  label={t('settings.timezone')}
                  value={timeZone || 'system'}
                  onChange={(event) => changeTimeZone(event.target.value === 'system' ? '' : event.target.value)}
                  helperText={t('settings.timezoneHint')}
                >
                  <MenuItem value="system">{t('settings.systemDefault')}</MenuItem>
                  {timezones.map((zone) => (
                    <MenuItem key={zone} value={zone}>
                      {zone}
                    </MenuItem>
                  ))}
                </TextField>
                <Box sx={{ mt: 2, p: 2, borderRadius: 3, bgcolor: 'action.hover' }}>
                  <Typography variant="caption" color="text.secondary" fontWeight={700}>
                    {t('settings.preview')}
                  </Typography>
                  <Typography fontWeight={700} sx={{ mt: 0.5 }}>
                    {new Intl.DateTimeFormat(undefined, {
                      dateStyle: 'full',
                      timeStyle: 'long',
                      ...(timeZone ? { timeZone } : {}),
                    }).format(new Date())}
                  </Typography>
                </Box>
              </CardContent>
            </Card>
          )}

          {section === 'appearance' && (
            <Stack spacing={2}>
              <Card sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent sx={{ p: { xs: 2, sm: 3 } }}>
                  <Typography variant="h3">{t('settings.theme')}</Typography>
                  <Typography color="text.secondary" variant="body2" sx={{ mt: 0.5, mb: 2 }}>
                    {t('settings.themeHint')}
                  </Typography>
                  <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', sm: '1fr 1fr' }, gap: 1.5 }}>
                    {[
                      { value: 'light', label: t('common.light'), icon: <LightModeOutlinedIcon /> },
                      { value: 'dark', label: t('common.dark'), icon: <DarkModeOutlinedIcon /> },
                    ].map((item) => (
                      <Button
                        key={item.value}
                        variant={mode === item.value ? 'contained' : 'outlined'}
                        startIcon={item.icon}
                        onClick={() => {
                          if (mode !== item.value) toggle()
                        }}
                        sx={{ justifyContent: 'flex-start', py: 1.6 }}
                      >
                        {item.label}
                      </Button>
                    ))}
                  </Box>
                </CardContent>
              </Card>
              <Card sx={{ border: 1, borderColor: 'divider' }}>
                <CardContent sx={{ p: { xs: 2, sm: 3 } }}>
                  <Typography variant="h3">{t('common.language')}</Typography>
                  <Typography color="text.secondary" variant="body2" sx={{ mt: 0.5, mb: 2 }}>
                    {t('settings.languageHint')}
                  </Typography>
                  <Box sx={{ display: 'grid', gridTemplateColumns: { xs: '1fr', sm: '1fr 1fr' }, gap: 1.5 }}>
                    {[
                      { value: 'en', label: 'English' },
                      { value: 'zh-CN', label: '简体中文' },
                    ].map((item) => (
                      <Button
                        key={item.value}
                        variant={i18n.language === item.value ? 'contained' : 'outlined'}
                        startIcon={<LanguageOutlinedIcon />}
                        onClick={() => void i18n.changeLanguage(item.value)}
                        sx={{ justifyContent: 'flex-start', py: 1.6 }}
                      >
                        {item.label}
                      </Button>
                    ))}
                  </Box>
                </CardContent>
              </Card>
            </Stack>
          )}

          {section === 'system' && (
            <Card sx={{ border: 1, borderColor: 'divider' }}>
              <CardContent sx={{ p: { xs: 2, sm: 3 } }}>
                <Typography variant="h3">{t('settings.systemTitle')}</Typography>
                <Typography color="text.secondary" variant="body2" sx={{ mt: 0.5, mb: 2 }}>
                  {t('settings.systemHint')}
                </Typography>
                {loading && <LoadingBlock />}
                {error && <ErrorBlock message={error} />}
                {data && (
                  <>
                    <Box sx={{ display: 'flex', gap: 1, flexWrap: 'wrap', mb: 1.5 }}>
                      <Chip icon={<StorageOutlinedIcon />} label={data.database_type} />
                      <Chip icon={<ShieldOutlinedIcon />} label={`${data.hosts_online}/${data.hosts_total} ${t('settings.agentsOnline')}`} />
                      <Chip icon={<ScheduleOutlinedIcon />} label={data.mode} />
                    </Box>
                    <Alert severity="info" sx={{ mb: 1.5 }}>
                      {t('settings.databaseHint')}
                    </Alert>
                    <InfoRow label={t('settings.databaseType')} value={data.database_type} />
                    <InfoRow label={t('settings.databasePath')} value={data.database_path} mono />
                    <InfoRow label={t('settings.databaseSize')} value={formatBytes(data.database_size_bytes)} />
                    <Divider sx={{ my: 2 }} />
                    <InfoRow label={t('settings.managerAddress')} value={`${data.manager_host}:${data.manager_port}`} mono />
                    <InfoRow label={t('settings.publicUrl')} value={data.public_url} mono />
                    <InfoRow label={t('settings.protectServerUrl')} value={data.protect_server_url} mono />
                    <InfoRow label={t('settings.uiDir')} value={data.ui_dir} mono />
                    <InfoRow label={t('settings.sessionTtl')} value={`${data.session_ttl_secs}s`} />
                    <InfoRow label={t('settings.slaTick')} value={`${data.sla_tick_secs}s`} />
                    <InfoRow label={t('settings.version')} value={data.version} />
                  </>
                )}
              </CardContent>
            </Card>
          )}
        </Box>
      </Box>
    </>
  )
}
