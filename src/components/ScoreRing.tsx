import { useEffect, useState } from 'react'
import { t } from '../lib/i18n'

/**
 * 数字滚动：分数变化时用 rAF 平滑过渡，避免生硬跳变。
 * 遵循系统「减少动态效果」设置。
 */
export default function ScoreRing({
  score,
  muted = false,
}: {
  score: number
  muted?: boolean
}) {
  const radius = 56
  const circumference = 2 * Math.PI * radius
  const target = Math.max(0, Math.min(100, score))
  const [display, setDisplay] = useState(target)

  useEffect(() => {
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches
    if (reduce) {
      setDisplay(target)
      return
    }
    let frame = 0
    const from = display
    const start = performance.now()
    const duration = 520
    const tick = (now: number) => {
      const t = Math.min(1, (now - start) / duration)
      const eased = 1 - Math.pow(1 - t, 3)
      setDisplay(from + (target - from) * eased)
      if (t < 1) frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
    // display 只在动画起点读取，不应进入依赖
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target])

  const offset = circumference - (circumference * Math.max(0, Math.min(100, display))) / 100

  return (
    <div className="ring-wrap">
      <svg className="ring" viewBox="0 0 132 132" aria-hidden="true">
        <defs>
          <linearGradient id="ringGrad" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#38e1ff" />
            <stop offset="55%" stopColor="#5fe6ff" />
            <stop offset="100%" stopColor="#7c5cff" />
          </linearGradient>
        </defs>
        <circle className="ring__track" cx="66" cy="66" r={radius} />
        <circle
          className="ring__value"
          cx="66"
          cy="66"
          r={radius}
          strokeDasharray={circumference}
          strokeDashoffset={offset}
          style={{ opacity: muted ? 0.35 : 1 }}
        />
      </svg>
      <div className="ring__inner">
        <span className="ring__score">{Math.round(display)}</span>
        <span className="ring__label">{t('综合评分')}</span>
      </div>
    </div>
  )
}
