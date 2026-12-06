import { createTheme, type ThemeOptions } from '@mui/material/styles'

export type ColorMode = 'light' | 'dark'

const shared: ThemeOptions = {
  typography: {
    fontFamily:
      '"Inter", "Roboto", "Helvetica Neue", "PingFang SC", "Microsoft YaHei", sans-serif',
    h1: { fontSize: '2rem', fontWeight: 700, letterSpacing: '-0.03em' },
    h2: { fontSize: '1.5rem', fontWeight: 700, letterSpacing: '-0.02em' },
    h3: { fontSize: '1.15rem', fontWeight: 700 },
    button: { textTransform: 'none', fontWeight: 600 },
  },
  shape: { borderRadius: 14 },
  components: {
    MuiButton: {
      defaultProps: { disableElevation: true },
      styleOverrides: { root: { borderRadius: 10 } },
    },
    MuiPaper: {
      styleOverrides: { root: { backgroundImage: 'none' } },
    },
    MuiDialog: {
      styleOverrides: { paper: { borderRadius: 18 } },
    },
    MuiTextField: {
      defaultProps: { size: 'small', fullWidth: true },
    },
    MuiTableHead: {
      styleOverrides: {
        root: {
          '& .MuiTableCell-root': {
            fontSize: '0.72rem',
            fontWeight: 700,
            letterSpacing: '0.06em',
            textTransform: 'uppercase',
          },
        },
      },
    },
  },
}

export function buildTheme(mode: ColorMode) {
  return createTheme({
    ...shared,
    palette:
      mode === 'dark'
        ? {
            mode,
            primary: { main: '#5eead4' },
            secondary: { main: '#93c5fd' },
            background: { default: '#0b1220', paper: '#111b2e' },
            divider: 'rgba(148,163,184,0.16)',
          }
        : {
            mode,
            primary: { main: '#0f766e' },
            secondary: { main: '#1d4ed8' },
            background: { default: '#f4f7f8', paper: '#ffffff' },
            divider: 'rgba(15,23,42,0.09)',
          },
  })
}
