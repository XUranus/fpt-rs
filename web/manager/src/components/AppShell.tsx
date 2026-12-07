import { useState } from 'react'
import AppBar from '@mui/material/AppBar'
import Avatar from '@mui/material/Avatar'
import Box from '@mui/material/Box'
import ButtonBase from '@mui/material/ButtonBase'
import Chip from '@mui/material/Chip'
import Divider from '@mui/material/Divider'
import Drawer from '@mui/material/Drawer'
import IconButton from '@mui/material/IconButton'
import List from '@mui/material/List'
import ListItemButton from '@mui/material/ListItemButton'
import ListItemIcon from '@mui/material/ListItemIcon'
import ListItemText from '@mui/material/ListItemText'
import Menu from '@mui/material/Menu'
import MenuItem from '@mui/material/MenuItem'
import Toolbar from '@mui/material/Toolbar'
import Tooltip from '@mui/material/Tooltip'
import Typography from '@mui/material/Typography'
import useMediaQuery from '@mui/material/useMediaQuery'
import { useTheme } from '@mui/material/styles'
import DashboardOutlinedIcon from '@mui/icons-material/DashboardOutlined'
import DnsOutlinedIcon from '@mui/icons-material/DnsOutlined'
import ShieldOutlinedIcon from '@mui/icons-material/ShieldOutlined'
import ScheduleOutlinedIcon from '@mui/icons-material/ScheduleOutlined'
import HistoryOutlinedIcon from '@mui/icons-material/HistoryOutlined'
import ManageAccountsOutlinedIcon from '@mui/icons-material/ManageAccountsOutlined'
import SettingsOutlinedIcon from '@mui/icons-material/SettingsOutlined'
import MenuIcon from '@mui/icons-material/Menu'
import CloseIcon from '@mui/icons-material/Close'
import LightModeOutlinedIcon from '@mui/icons-material/LightModeOutlined'
import DarkModeOutlinedIcon from '@mui/icons-material/DarkModeOutlined'
import LogoutOutlinedIcon from '@mui/icons-material/LogoutOutlined'
import LanguageOutlinedIcon from '@mui/icons-material/LanguageOutlined'
import { Outlet, useLocation, useNavigate } from 'react-router-dom'
import { useTranslation } from 'react-i18next'
import { useAuth } from '../auth/AuthContext'
import { useColorMode } from '../theme-mode'

const navItems = [
  { path: '/', label: 'nav.dashboard', icon: <DashboardOutlinedIcon /> },
  { path: '/hosts', label: 'nav.hosts', icon: <DnsOutlinedIcon /> },
  { path: '/protections', label: 'nav.protections', icon: <ShieldOutlinedIcon /> },
  { path: '/schedules', label: 'nav.schedules', icon: <ScheduleOutlinedIcon /> },
  { path: '/jobs', label: 'nav.jobs', icon: <HistoryOutlinedIcon /> },
]

function Brand({ compact = false }: { compact?: boolean }) {
  const { t } = useTranslation()
  return (
    <Box sx={{ display: 'flex', alignItems: 'center', gap: 1.2, minWidth: 0 }}>
      <Box
        sx={{
          width: 38,
          height: 38,
          borderRadius: '12px',
          display: 'grid',
          placeItems: 'center',
          color: '#fff',
          flexShrink: 0,
          background: 'linear-gradient(135deg, #0f766e 0%, #1d4ed8 100%)',
          boxShadow: '0 8px 24px rgba(15,118,110,0.24)',
        }}
      >
        <ShieldOutlinedIcon fontSize="small" />
      </Box>
      {!compact && (
        <Box sx={{ minWidth: 0 }}>
          <Typography fontWeight={800} noWrap sx={{ letterSpacing: '-0.02em', lineHeight: 1.1 }}>
            {t('appName')}
          </Typography>
          <Typography variant="caption" color="text.secondary" noWrap>
            {t('appTagline')}
          </Typography>
        </Box>
      )}
    </Box>
  )
}

export function AppShell() {
  const { t, i18n } = useTranslation()
  const theme = useTheme()
  const desktop = useMediaQuery(theme.breakpoints.up('md'))
  const wide = useMediaQuery(theme.breakpoints.up('lg'))
  const { mode, toggle } = useColorMode()
  const { user, logout } = useAuth()
  const navigate = useNavigate()
  const location = useLocation()
  const [mobileOpen, setMobileOpen] = useState(false)
  const [anchor, setAnchor] = useState<null | HTMLElement>(null)
  const [languageAnchor, setLanguageAnchor] = useState<null | HTMLElement>(null)
  const [settingsAnchor, setSettingsAnchor] = useState<null | HTMLElement>(null)

  const visibleItems = navItems
  const isSelected = (path: string) =>
    path === '/' ? location.pathname === '/' : location.pathname.startsWith(path)

  const go = (path: string) => {
    navigate(path)
    setMobileOpen(false)
  }

  return (
    <Box sx={{ minHeight: '100vh', bgcolor: 'background.default' }}>
      <AppBar
        position="sticky"
        color="transparent"
        elevation={0}
        sx={{
          backdropFilter: 'blur(18px)',
          bgcolor: mode === 'dark' ? 'rgba(11,18,32,0.84)' : 'rgba(255,255,255,0.82)',
          borderBottom: 1,
          borderColor: 'divider',
        }}
      >
        <Toolbar sx={{ minHeight: { xs: 62, md: 70 }, gap: 1.5, maxWidth: 1640, width: '100%', mx: 'auto' }}>
          <Box
            component="button"
            onClick={() => go('/')}
            sx={{ border: 0, bgcolor: 'transparent', p: 0, cursor: 'pointer', textAlign: 'left' }}
          >
            <Brand compact={!wide && desktop} />
          </Box>

          {desktop && (
            <Box sx={{ display: 'flex', alignItems: 'center', gap: 0.5, ml: 2, flex: 1 }}>
              {visibleItems.map((item) => {
                const selected = isSelected(item.path)
                if (!wide) {
                  return (
                    <Tooltip key={item.path} title={t(item.label)}>
                      <IconButton
                        onClick={() => go(item.path)}
                        sx={{
                          color: selected ? 'primary.main' : 'text.secondary',
                          bgcolor: selected ? 'action.selected' : 'transparent',
                        }}
                      >
                        {item.icon}
                      </IconButton>
                    </Tooltip>
                  )
                }
                return (
                  <ButtonBase
                    key={item.path}
                    onClick={() => go(item.path)}
                    sx={{
                      display: 'flex',
                      alignItems: 'center',
                      gap: 0.8,
                      px: 1.6,
                      py: 0.9,
                      borderRadius: 3,
                      color: selected ? 'primary.contrastText' : 'text.secondary',
                      bgcolor: selected ? 'primary.main' : 'transparent',
                      fontWeight: 700,
                      fontSize: 13,
                      transition: 'all 160ms ease',
                      '&:hover': {
                        bgcolor: selected ? 'primary.dark' : 'action.hover',
                        color: selected ? 'primary.contrastText' : 'text.primary',
                      },
                    }}
                  >
                    <Box sx={{ display: 'flex', '& svg': { fontSize: 19 } }}>{item.icon}</Box>
                    {t(item.label)}
                  </ButtonBase>
                )
              })}
            </Box>
          )}

          {!desktop && <Box sx={{ flex: 1 }} />}

          <Tooltip title={t('nav.settings')}>
            <IconButton onClick={(event) => setSettingsAnchor(event.currentTarget)}>
              <SettingsOutlinedIcon fontSize="small" />
            </IconButton>
          </Tooltip>
          <Menu
            anchorEl={settingsAnchor}
            open={Boolean(settingsAnchor)}
            onClose={() => setSettingsAnchor(null)}
            transformOrigin={{ horizontal: 'right', vertical: 'top' }}
            anchorOrigin={{ horizontal: 'right', vertical: 'bottom' }}
          >
            {user?.role === 'admin' && (
              <MenuItem
                onClick={() => {
                  setSettingsAnchor(null)
                  go('/users')
                }}
              >
                <ListItemIcon>
                  <ManageAccountsOutlinedIcon fontSize="small" />
                </ListItemIcon>
                {t('nav.users')}
              </MenuItem>
            )}
          </Menu>

          <Tooltip title={t('common.language')}>
            <IconButton onClick={(event) => setLanguageAnchor(event.currentTarget)}>
              <LanguageOutlinedIcon fontSize="small" />
            </IconButton>
          </Tooltip>
          <Menu
            anchorEl={languageAnchor}
            open={Boolean(languageAnchor)}
            onClose={() => setLanguageAnchor(null)}
          >
            <MenuItem
              selected={i18n.language === 'en'}
              onClick={() => {
                void i18n.changeLanguage('en')
                setLanguageAnchor(null)
              }}
            >
              English
            </MenuItem>
            <MenuItem
              selected={i18n.language === 'zh-CN'}
              onClick={() => {
                void i18n.changeLanguage('zh-CN')
                setLanguageAnchor(null)
              }}
            >
              简体中文
            </MenuItem>
          </Menu>

          <Tooltip title={mode === 'dark' ? t('common.light') : t('common.dark')}>
            <IconButton onClick={toggle}>
              {mode === 'dark' ? <LightModeOutlinedIcon fontSize="small" /> : <DarkModeOutlinedIcon fontSize="small" />}
            </IconButton>
          </Tooltip>

          {desktop ? (
            <>
              <Tooltip title={user?.username ?? ''}>
                <IconButton onClick={(event) => setAnchor(event.currentTarget)}>
                  <Avatar sx={{ width: 34, height: 34, fontSize: 13, fontWeight: 800, bgcolor: 'secondary.main' }}>
                    {user?.username.slice(0, 2).toUpperCase()}
                  </Avatar>
                </IconButton>
              </Tooltip>
              <Menu
                anchorEl={anchor}
                open={Boolean(anchor)}
                onClose={() => setAnchor(null)}
                transformOrigin={{ horizontal: 'right', vertical: 'top' }}
                anchorOrigin={{ horizontal: 'right', vertical: 'bottom' }}
              >
                <Box sx={{ px: 2, py: 1.2, minWidth: 210 }}>
                  <Typography fontWeight={700}>{user?.username}</Typography>
                  <Box sx={{ mt: 0.8 }}>
                    {user && <Chip size="small" variant="outlined" label={t(`roles.${user.role}`)} />}
                  </Box>
                </Box>
                <Divider />
                <MenuItem
                  onClick={() => {
                    setAnchor(null)
                    void logout().then(() => navigate('/login'))
                  }}
                >
                  <ListItemIcon>
                    <LogoutOutlinedIcon fontSize="small" />
                  </ListItemIcon>
                  {t('common.signOut')}
                </MenuItem>
              </Menu>
            </>
          ) : (
            <IconButton edge="end" onClick={() => setMobileOpen(true)} aria-label="menu">
              <MenuIcon />
            </IconButton>
          )}
        </Toolbar>
      </AppBar>

      <Drawer
        anchor="top"
        open={mobileOpen}
        onClose={() => setMobileOpen(false)}
        slotProps={{ paper: { sx: { borderBottomLeftRadius: 24, borderBottomRightRadius: 24 } } }}
      >
        <Box sx={{ p: 2 }}>
          <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', mb: 1 }}>
            <Brand />
            <IconButton onClick={() => setMobileOpen(false)}>
              <CloseIcon />
            </IconButton>
          </Box>
          <List>
            {visibleItems.map((item) => (
              <ListItemButton
                key={item.path}
                selected={isSelected(item.path)}
                onClick={() => go(item.path)}
                sx={{ borderRadius: 2, mb: 0.5 }}
              >
                <ListItemIcon sx={{ minWidth: 40 }}>{item.icon}</ListItemIcon>
                <ListItemText primary={t(item.label)} primaryTypographyProps={{ fontWeight: 700 }} />
              </ListItemButton>
            ))}
          </List>
          {user?.role === 'admin' && (
            <List>
              <ListItemButton
                selected={isSelected('/users')}
                onClick={() => go('/users')}
                sx={{ borderRadius: 2, mb: 0.5 }}
              >
                <ListItemIcon sx={{ minWidth: 40 }}>
                  <SettingsOutlinedIcon />
                </ListItemIcon>
                <ListItemText primary={t('nav.users')} primaryTypographyProps={{ fontWeight: 700 }} />
              </ListItemButton>
            </List>
          )}
          <Divider sx={{ my: 1 }} />
          <Box sx={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', px: 1 }}>
            <Box>
              <Typography fontWeight={700}>{user?.username}</Typography>
              <Typography variant="caption" color="text.secondary">
                {user ? t(`roles.${user.role}`) : ''}
              </Typography>
            </Box>
            <IconButton
              onClick={() => {
                setMobileOpen(false)
                void logout().then(() => navigate('/login'))
              }}
            >
              <LogoutOutlinedIcon />
            </IconButton>
          </Box>
        </Box>
      </Drawer>

      <Box
        component="main"
        sx={{
          maxWidth: 1640,
          mx: 'auto',
          p: { xs: 2, sm: 3, lg: 4 },
          width: '100%',
          boxSizing: 'border-box',
        }}
      >
        <Outlet />
      </Box>
    </Box>
  )
}
