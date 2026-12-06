import { createContext, useCallback, useContext, useEffect, useMemo, useState } from 'react'
import type { ReactNode } from 'react'
import { api, onUnauthorized } from '../api/client'
import type { SessionUser } from '../api/types'
import { platform } from '../platform'

type AuthContextValue = {
  user: SessionUser | null
  ready: boolean
  login: (username: string, password: string) => Promise<void>
  logout: () => Promise<void>
}

const AuthContext = createContext<AuthContextValue | null>(null)

export function AuthProvider({ children }: { children: ReactNode }) {
  const [user, setUser] = useState<SessionUser | null>(null)
  const [ready, setReady] = useState(false)

  const clear = useCallback(() => {
    platform.tokenStore.clear()
    setUser(null)
  }, [])

  useEffect(() => {
    onUnauthorized(clear)
    return () => onUnauthorized(null)
  }, [clear])

  useEffect(() => {
    let cancelled = false
    if (!platform.tokenStore.get()) {
      setReady(true)
      return
    }
    api
      .me()
      .then((current) => {
        if (!cancelled) setUser(current)
      })
      .catch(() => {
        if (!cancelled) clear()
      })
      .finally(() => {
        if (!cancelled) setReady(true)
      })
    return () => {
      cancelled = true
    }
  }, [clear])

  const login = useCallback(async (username: string, password: string) => {
    const response = await api.login(username, password)
    platform.tokenStore.set(response.token)
    setUser(response.user)
  }, [])

  const logout = useCallback(async () => {
    try {
      await api.logout()
    } catch {
      // The local session is cleared even if the server session has expired.
    } finally {
      clear()
    }
  }, [clear])

  const value = useMemo(() => ({ user, ready, login, logout }), [user, ready, login, logout])

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>
}

export function useAuth() {
  const context = useContext(AuthContext)
  if (!context) throw new Error('useAuth must be used within AuthProvider')
  return context
}
