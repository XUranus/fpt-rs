const TOKEN_KEY = 'fpt.pm.session'

export type TokenStore = {
  get: () => string | null
  set: (token: string) => void
  clear: () => void
}

const browserTokenStore: TokenStore = {
  get: () => window.localStorage.getItem(TOKEN_KEY),
  set: (token) => window.localStorage.setItem(TOKEN_KEY, token),
  clear: () => window.localStorage.removeItem(TOKEN_KEY),
}

/**
 * Single seam for the browser build and a future Tauri/Electron shell.
 * Desktop shells can replace token storage with the OS keychain and keep the
 * rest of the React application unchanged.
 */
export const platform = {
  tokenStore: browserTokenStore,
  apiBaseUrl: (import.meta.env.VITE_API_BASE ?? '/api').replace(/\/$/, ''),
  isDesktop: false,
}
