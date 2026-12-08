import { useEffect, useMemo, useState } from 'react'
import CssBaseline from '@mui/material/CssBaseline'
import { ThemeProvider } from '@mui/material/styles'
import { BrowserRouter, Navigate, Route, Routes } from 'react-router-dom'
import { AppShell } from './components/AppShell'
import { RequireAuth, RequireRole } from './auth/guards'
import { AuthProvider } from './auth/AuthContext'
import { DashboardPage } from './pages/DashboardPage'
import { HostsPage } from './pages/HostsPage'
import { JobsPage } from './pages/JobsPage'
import { LoginPage } from './pages/LoginPage'
import { ProtectionsPage } from './pages/ProtectionsPage'
import { SchedulesPage } from './pages/SchedulesPage'
import { SettingsPage } from './pages/SettingsPage'
import { UsersPage } from './pages/UsersPage'
import { buildTheme, type ColorMode } from './theme'
import { ColorModeContext } from './theme-mode'

const MODE_KEY = 'fpt.pm.color-mode'

export default function App() {
  const [mode, setMode] = useState<ColorMode>(() => {
    const saved = window.localStorage.getItem(MODE_KEY)
    if (saved === 'light' || saved === 'dark') return saved
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'
  })
  const [, setPreferenceRevision] = useState(0)
  useEffect(() => {
    const refresh = () => setPreferenceRevision((value) => value + 1)
    window.addEventListener('fpt-timezone-changed', refresh)
    return () => window.removeEventListener('fpt-timezone-changed', refresh)
  }, [])
  const theme = useMemo(() => buildTheme(mode), [mode])
  const colorMode = useMemo(
    () => ({
      mode,
      toggle: () => {
        setMode((current) => {
          const next = current === 'dark' ? 'light' : 'dark'
          window.localStorage.setItem(MODE_KEY, next)
          return next
        })
      },
    }),
    [mode],
  )

  return (
    <ColorModeContext.Provider value={colorMode}>
      <ThemeProvider theme={theme}>
        <CssBaseline />
        <AuthProvider>
          <BrowserRouter>
            <Routes>
              <Route path="/login" element={<LoginPage />} />
              <Route
                element={
                  <RequireAuth>
                    <AppShell />
                  </RequireAuth>
                }
              >
                <Route index element={<DashboardPage />} />
                <Route path="/hosts" element={<HostsPage />} />
                <Route path="/protections" element={<ProtectionsPage />} />
                <Route path="/schedules" element={<SchedulesPage />} />
                <Route path="/jobs" element={<JobsPage />} />
                <Route path="/settings" element={<Navigate to="/settings/general" replace />} />
                <Route path="/settings/:section" element={<SettingsPage />} />
                <Route
                  path="/users"
                  element={
                    <RequireRole role="admin">
                      <UsersPage />
                    </RequireRole>
                  }
                />
              </Route>
              <Route path="*" element={<Navigate to="/" replace />} />
            </Routes>
          </BrowserRouter>
        </AuthProvider>
      </ThemeProvider>
    </ColorModeContext.Provider>
  )
}
