import { createContext, useContext } from 'react'
import type { ColorMode } from './theme'

export const ColorModeContext = createContext<{
  mode: ColorMode
  toggle: () => void
}>({ mode: 'light', toggle: () => undefined })

export function useColorMode() {
  return useContext(ColorModeContext)
}
