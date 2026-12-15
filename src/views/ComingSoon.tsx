import { t } from '../lib/i18n'
export default function ComingSoon({
  title,
  points,
}: {
  title: string
  points: string[]
}) {
  return (
    <section className="panel">
      <div className="coming-soon">
        <div className="coming-soon__icon">
          <svg width="24" height="24" viewBox="0 0 24 24" fill="none">
            <path
              d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"
              stroke="currentColor"
              strokeWidth="1.6"
              strokeLinecap="round"
            />
            <circle cx="12" cy="12" r="3.2" stroke="currentColor" strokeWidth="1.6" />
          </svg>
        </div>
        <div className="coming-soon__title">{t('{0} · 即将上线', title)}</div>
        <div className="coming-soon__text">
          {t('该模块已在规格文档中定义，尚未实现。当前版本聚焦 DNS 优选与系统写入。')}
        </div>
        <div className="dns-chips" style={{ justifyContent: 'center' }}>
          {points.map((p) => (
            <span key={p} className="tag">
              {p}
            </span>
          ))}
        </div>
      </div>
    </section>
  )
}
