import Box from '@mui/material/Box'
import './brand.css'

export function BrandMark({ size = 42 }: { size?: number }) {
  return (
    <Box className="brand-mark" sx={{ width: size, height: size, flexShrink: 0 }}>
      <svg viewBox="0 0 64 64" role="img" aria-label="ProtectManager">
        <defs>
          <linearGradient id="pmGradA" x1="8" y1="6" x2="56" y2="58" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#5eead4" />
            <stop offset="52%" stopColor="#38bdf8" />
            <stop offset="100%" stopColor="#6366f1" />
          </linearGradient>
          <linearGradient id="pmGradB" x1="18" y1="18" x2="48" y2="50" gradientUnits="userSpaceOnUse">
            <stop offset="0%" stopColor="#ecfeff" stopOpacity="0.95" />
            <stop offset="100%" stopColor="#67e8f9" stopOpacity="0.25" />
          </linearGradient>
          <filter id="pmGlow" x="-40%" y="-40%" width="180%" height="180%">
            <feGaussianBlur stdDeviation="2.4" result="blur" />
            <feMerge>
              <feMergeNode in="blur" />
              <feMergeNode in="SourceGraphic" />
            </feMerge>
          </filter>
        </defs>
        <path
          className="brand-mark__halo"
          d="M32 3.5 55.7 17.2v29.6L32 60.5 8.3 46.8V17.2L32 3.5Z"
          fill="none"
          stroke="url(#pmGradA)"
          strokeWidth="1.4"
          opacity="0.75"
        />
        <path
          d="M32 8 51.5 19.2v25.6L32 56 12.5 44.8V19.2L32 8Z"
          fill="rgba(8,20,38,0.9)"
          stroke="url(#pmGradA)"
          strokeWidth="1.7"
        />
        <path
          className="brand-mark__orbit"
          d="M17 31.5c4.4-8.2 10.2-12.3 17.4-12.3 7.4 0 12.7 4.4 15.6 13.3"
          fill="none"
          stroke="url(#pmGradB)"
          strokeWidth="1.2"
          strokeLinecap="round"
          strokeDasharray="3 4"
        />
        <path
          d="M32 19.5 43 26v11.4c0 6.2-4.4 10.8-11 13.1-6.6-2.3-11-6.9-11-13.1V26l11-6.5Z"
          fill="url(#pmGradA)"
          opacity="0.16"
          stroke="url(#pmGradA)"
          strokeWidth="1.2"
        />
        <path
          className="brand-mark__core"
          d="M32 25.2 37.8 29v8.2L32 41.4l-5.8-4.2V29L32 25.2Z"
          fill="url(#pmGradA)"
          filter="url(#pmGlow)"
        />
        <path d="M32 29v8.3M26.2 33.1h11.6" stroke="#06111f" strokeWidth="1.3" strokeLinecap="round" opacity="0.75" />
        <circle cx="32" cy="33.1" r="1.7" fill="#ecfeff" opacity="0.95" />
      </svg>
    </Box>
  )
}
