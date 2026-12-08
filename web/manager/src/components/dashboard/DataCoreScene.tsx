import type { CSSProperties } from 'react'
import { useTranslation } from 'react-i18next'
import type { Host } from '../../api/types'
import './data-core.css'

const orbitColors = ['#5eead4', '#38bdf8', '#a78bfa', '#fbbf24', '#fb7185', '#22d3ee']

export function DataCoreScene({
  hosts,
  protections,
  activeJobs,
  successRate,
  mode,
}: {
  hosts: Host[]
  protections: number
  activeJobs: number
  successRate: number
  mode: 'standalone' | 'distributed'
}) {
  const { t } = useTranslation()
  const online = hosts.filter((host) => host.status === 'online').length
  const nodes = hosts.slice(0, 6)

  return (
    <div className="data-core">
      <div className="data-core__grid" />
      <div className="data-core__stage">
        <div className="data-core__halo" />
        <div className="data-core__orb">
          <div className="data-core__ring ring-x" />
          <div className="data-core__ring ring-y" />
          <div className="data-core__ring ring-z" />
          <div className="data-core__beam beam-a" />
          <div className="data-core__beam beam-b" />
          <div className="data-core__cube">
            <div className="cube-face face-front"><span>PM</span></div>
            <div className="cube-face face-back"><span>PM</span></div>
            <div className="cube-face face-right" />
            <div className="cube-face face-left" />
            <div className="cube-face face-top" />
            <div className="cube-face face-bottom" />
          </div>
          {nodes.map((host, index) => (
            <div
              key={host.id}
              className="data-core__node"
              style={{ '--orbit-index': index, '--orbit-color': orbitColors[index % orbitColors.length] } as CSSProperties}
            >
              <span className={host.status === 'online' ? 'node-dot online' : 'node-dot'} />
              <em>{host.name}</em>
            </div>
          ))}
          {nodes.length === 0 && <div className="data-core__empty">{t('dashboard.noAgents')}</div>}
        </div>
        <div className="data-core__scan" />
      </div>

      <div className="data-core__readout">
        <div>
          <span>{t('dashboard.coreProtected')}</span>
          <strong>{protections}</strong>
        </div>
        <div>
          <span>{t('dashboard.coreOnline')}</span>
          <strong>{online}/{hosts.length}</strong>
        </div>
        <div>
          <span>{t('dashboard.coreActive')}</span>
          <strong>{activeJobs}</strong>
        </div>
        <div>
          <span>{t('dashboard.coreSuccess')}</span>
          <strong>{successRate}%</strong>
        </div>
      </div>
      <div className="data-core__tag">
        <span className="data-core__led" />
        {mode === 'distributed' ? 'DISTRIBUTED DATA FABRIC' : 'LOCAL DATA FABRIC'}
      </div>
    </div>
  )
}
