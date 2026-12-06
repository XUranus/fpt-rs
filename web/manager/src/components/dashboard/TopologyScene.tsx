import { useTranslation } from 'react-i18next'
import type { Host } from '../../api/types'
import './dashboard.css'

const colors = {
  manager: '#fbbf24',
  server: '#22d3ee',
  storage: '#a78bfa',
  agent: '#5eead4',
  offline: '#fb7185',
}

function shortLabel(value: string, max = 18) {
  return value.length > max ? `${value.slice(0, max - 1)}…` : value
}

function Flow({
  path,
  color,
  duration,
  delay = 0,
  particle = true,
}: {
  path: string
  color: string
  duration: number
  delay?: number
  particle?: boolean
}) {
  return (
    <g>
      <path className="flow-base" d={path} stroke={color} strokeWidth={7} opacity={0.08} />
      <path className="flow-line" d={path} stroke={color} />
      {particle && (
        <>
          <circle r={3.4} fill={color} filter="url(#particleGlow)" opacity={0.95}>
            <animateMotion
              dur={`${duration}s`}
              begin={`${delay}s`}
              repeatCount="indefinite"
              path={path}
            />
          </circle>
          <circle r={1.8} fill="#ffffff" opacity={0.8}>
            <animateMotion
              dur={`${duration}s`}
              begin={`${delay + duration / 2}s`}
              repeatCount="indefinite"
              path={path}
            />
          </circle>
        </>
      )}
    </g>
  )
}

function AgentNode({
  x,
  y,
  name,
  status,
  delay,
}: {
  x: number
  y: number
  name: string
  status: string
  delay: number
}) {
  const online = status === 'online'
  const color = online ? colors.agent : colors.offline
  return (
    <g className="topo-node">
      <circle className="node-pulse" cx={x} cy={y} r={18} fill="none" stroke={color} strokeWidth={1.2} style={{ animationDelay: `${delay}s` }} />
      <circle cx={x} cy={y} r={19} fill="#071827" stroke={color} strokeOpacity={0.35} />
      <circle cx={x} cy={y} r={13} fill={`${color}22`} stroke={color} strokeWidth={1.2} />
      <circle cx={x} cy={y} r={4} fill={color} className="node-core" />
      <text x={x} y={y + 38} textAnchor="middle" fill="#dffcf8" fontSize={12} fontWeight={700}>
        {shortLabel(name, 16)}
      </text>
      <text x={x} y={y + 53} textAnchor="middle" fill={color} fontSize={9} letterSpacing="0.08em">
        {online ? 'ONLINE' : status.toUpperCase()}
      </text>
    </g>
  )
}

function CoreNode({
  x,
  y,
  title,
  subtitle,
  color,
}: {
  x: number
  y: number
  title: string
  subtitle: string
  color: string
}) {
  return (
    <g className="topo-node">
      <rect x={x - 76} y={y - 25} width={152} height={50} rx={12} fill="#081a2b" stroke={color} strokeOpacity={0.45} />
      <rect x={x - 68} y={y - 17} width={136} height={34} rx={8} fill={`${color}12`} stroke={color} strokeOpacity={0.25} />
      <circle cx={x - 48} cy={y} r={4} fill={color} className="node-core" />
      <text x={x + 4} y={y - 2} textAnchor="middle" fill="#ecfeff" fontSize={12} fontWeight={800}>
        {title}
      </text>
      <text x={x + 4} y={y + 13} textAnchor="middle" fill={color} fontSize={8.5} letterSpacing="0.12em">
        {subtitle}
      </text>
    </g>
  )
}

export function TopologyScene({
  hosts,
  mode,
  activeJobs,
}: {
  hosts: Host[]
  mode: 'standalone' | 'distributed'
  activeJobs: number
}) {
  const { t } = useTranslation()
  const visible = hosts.slice(0, 5)
  const left = visible.slice(0, 3)
  const right = visible.slice(3, 5)
  const leftY = [86, 194, 302]
  const rightY = [120, 252]
  const centerX = 450
  const managerY = 72
  const serverY = 214
  const storageY = 352
  const activity = activeJobs > 0 ? 1.15 : 2.4

  return (
    <div className="topo-shell">
      <svg className="topo-svg" viewBox="0 0 900 440" role="img" aria-label={t('dashboard.topology')}>
        <defs>
          <pattern id="microGrid" width="18" height="18" patternUnits="userSpaceOnUse">
            <path d="M 18 0 L 0 0 0 18" fill="none" stroke="rgba(34,211,238,0.08)" strokeWidth="0.5" />
          </pattern>
          <radialGradient id="centerGlow">
            <stop offset="0%" stopColor="#22d3ee" stopOpacity="0.22" />
            <stop offset="100%" stopColor="#22d3ee" stopOpacity="0" />
          </radialGradient>
          <linearGradient id="scanGradient" x1="0" x2="1">
            <stop offset="0%" stopColor="#22d3ee" stopOpacity="0" />
            <stop offset="50%" stopColor="#5eead4" stopOpacity="0.4" />
            <stop offset="100%" stopColor="#22d3ee" stopOpacity="0" />
          </linearGradient>
          <filter id="nodeGlow" x="-80%" y="-80%" width="260%" height="260%">
            <feGaussianBlur stdDeviation="2.5" result="blur" />
            <feMerge>
              <feMergeNode in="blur" />
              <feMergeNode in="SourceGraphic" />
            </feMerge>
          </filter>
          <filter id="particleGlow" x="-200%" y="-200%" width="500%" height="500%">
            <feGaussianBlur stdDeviation="2.2" result="blur" />
            <feMerge>
              <feMergeNode in="blur" />
              <feMergeNode in="SourceGraphic" />
            </feMerge>
          </filter>
        </defs>

        <rect width="900" height="440" fill="url(#microGrid)" opacity="0.7" />
        <circle cx={centerX} cy={serverY} r="190" fill="url(#centerGlow)" />
        <circle cx={centerX} cy={serverY} r="124" fill="none" stroke="#22d3ee" strokeOpacity="0.12" strokeDasharray="3 8" />
        <circle cx={centerX} cy={serverY} r="82" fill="none" stroke="#22d3ee" strokeOpacity="0.12" />
        <g className="radar-sweep" opacity="0.5">
          <path d={`M ${centerX} ${serverY} L ${centerX + 124} ${serverY}`} stroke="#22d3ee" strokeOpacity="0.55" />
          <path d={`M ${centerX} ${serverY} A 124 124 0 0 0 ${centerX + 87.7} ${serverY + 87.7} Z`} fill="url(#centerGlow)" opacity="0.25" />
        </g>
        <rect className="scanline" x="0" y="0" width="900" height="1.6" />

        <Flow path={`M ${centerX} ${managerY + 25} L ${centerX} ${serverY - 26}`} color={colors.manager} duration={activity + 0.8} />
        <Flow path={`M ${centerX} ${serverY + 25} L ${centerX} ${storageY - 26}`} color={colors.server} duration={activity} delay={0.35} />
        {left.map((host, index) => {
          const y = leftY[index]
          const path = `M 158 ${y} C 270 ${y}, 350 ${serverY - 34}, ${centerX - 78} ${serverY}`
          return (
            <g key={host.id}>
              <Flow path={path} color={colors.agent} duration={activity + index * 0.35} delay={index * 0.45} />
              <AgentNode x={98} y={y} name={host.name} status={host.status} delay={index * 0.4} />
            </g>
          )
        })}
        {right.map((host, index) => {
          const y = rightY[index]
          const path = `M ${centerX + 78} ${serverY} C 550 ${serverY - 34}, 630 ${y}, 802 ${y}`
          return (
            <g key={host.id}>
              <Flow path={path} color={colors.agent} duration={activity + index * 0.4} delay={0.5 + index * 0.45} />
              <AgentNode x={802} y={y} name={host.name} status={host.status} delay={0.5 + index * 0.4} />
            </g>
          )
        })}

        {visible.length === 0 && (
          <g opacity="0.6">
            <circle cx="98" cy="194" r="19" fill="#071827" stroke="#64748b" strokeDasharray="3 4" />
            <text x="120" y="232" fill="#94a3b8" fontSize={10}>
              {t('dashboard.noAgents')}
            </text>
          </g>
        )}

        <CoreNode x={centerX} y={managerY} title={t('dashboard.managerNode')} subtitle="CONTROL PLANE" color={colors.manager} />
        <CoreNode x={centerX} y={serverY} title={t('dashboard.serverNode')} subtitle="ORCHESTRATOR" color={colors.server} />
        <CoreNode x={centerX} y={storageY} title={t('dashboard.storageNode')} subtitle="DATA PLANE" color={colors.storage} />

        <g opacity="0.75">
          <text x="24" y="26" fill="#5eead4" fontSize={9} letterSpacing="0.16em">
            {mode === 'distributed' ? 'DISTRIBUTED MESH' : 'LOCAL FABRIC'}
          </text>
          <text x="876" y="26" textAnchor="end" fill="#67e8f9" fontSize={9} letterSpacing="0.12em">
            {activeJobs > 0 ? `STREAM ACTIVE · ${activeJobs}` : 'STREAM IDLE'}
          </text>
          <text x="24" y="424" fill="#64748b" fontSize={8} letterSpacing="0.1em">
            FPT / SECURE BACKUP FABRIC / NODE LINK {visible.length}
          </text>
        </g>
      </svg>
    </div>
  )
}
