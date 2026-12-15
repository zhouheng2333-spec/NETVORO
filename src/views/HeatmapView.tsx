import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent, type PointerEvent } from 'react'
import { api, toAppError, type LinkTestProgress, type WifiSignal } from '../lib/ipc'
import {
  DEFAULT_LINK,
  bandwidthColor,
  bandwidthDomain,
  buildHeatmapRaster,
  clamp,
  compactMbps,
  downscaleImage,
  formatDbm,
  layerValue,
  makeId,
  median,
  pointBandwidthLabel,
  renderHeatmapPng,
  rssiColor,
  type HeatmapLayer,
  type HeatmapLinkSettings,
  type HeatmapPoint,
  type HeatmapProject,
} from '../lib/heatmap'
import { t, tb } from '../lib/i18n'

type Mode = 'add' | 'calibrate' | 'view'

const RASTER_WIDTH = 220
const MAX_IMAGE_SIDE = 2000

const MODE_LABELS: Record<Mode, string> = {
  add: '添加点位',
  calibrate: '标定比例',
  view: '浏览',
}

const LAYER_LABELS: Record<HeatmapLayer, string> = {
  rssi: '信号强度',
  upload: '上传带宽',
  download: '下载带宽',
  none: '关闭热力图',
}

const RSSI_GRADIENT =
  'linear-gradient(90deg, #ef4444 0%, #f97316 25%, #fbbf24 50%, #a3e635 75%, #22c55e 100%)'

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms))
}

function nowLabel(ts: number): string {
  return new Date(ts).toLocaleTimeString('zh-CN', { hour12: false })
}

function exportFileName(): string {
  const now = new Date()
  const pad = (value: number) => String(value).padStart(2, '0')
  return `netvoro-heatmap-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(
    now.getDate(),
  )}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`
}

/** 点位带宽文字：与画布标签一致的紧凑格式，缺失方向用 — 占位（列表用） */
function pointMbps(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  return `${compactMbps(value)} Mbps`
}

const BW_LABEL_FONT_SIZE = 9.5
const BW_LABEL_FONT = `600 ${BW_LABEL_FONT_SIZE}px "Microsoft YaHei UI", sans-serif`
const BW_LABEL_PAD_X = 5
const BW_LABEL_PAD_Y = 2.5
const BW_LABEL_RADIUS = 4
const BW_LABEL_GAP = 6
const BW_LABEL_MARGIN = 2

function roundRectPath(
  context: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.min(radius, width / 2, height / 2)
  context.beginPath()
  context.moveTo(x + r, y)
  context.arcTo(x + width, y, x + width, y + height, r)
  context.arcTo(x + width, y + height, x, y + height, r)
  context.arcTo(x, y + height, x, y, r)
  context.arcTo(x, y, x + width, y, r)
  context.closePath()
}

/**
 * 在点位右侧绘制带宽药丸标签（与圆点垂直居中）。
 * 右侧空间不足时翻到左侧；靠近上下/左右边缘时夹回画布内，避免溢出或压住其他点位文字。
 */
function drawBandwidthPill(
  context: CanvasRenderingContext2D,
  text: string,
  centerX: number,
  centerY: number,
  pointRadius: number,
  canvasWidth: number,
  canvasHeight: number,
): void {
  context.save()
  context.font = BW_LABEL_FONT
  context.textBaseline = 'middle'
  const boxWidth = context.measureText(text).width + BW_LABEL_PAD_X * 2
  const boxHeight = BW_LABEL_FONT_SIZE + BW_LABEL_PAD_Y * 2
  const gap = pointRadius + BW_LABEL_GAP
  const roomRight = centerX + gap + boxWidth <= canvasWidth - BW_LABEL_MARGIN
  const roomLeft = centerX - gap - boxWidth >= BW_LABEL_MARGIN
  const onRight = roomRight || !roomLeft
  const boxX = clamp(
    onRight ? centerX + gap : centerX - gap - boxWidth,
    BW_LABEL_MARGIN,
    Math.max(BW_LABEL_MARGIN, canvasWidth - boxWidth - BW_LABEL_MARGIN),
  )
  const boxY = clamp(
    centerY - boxHeight / 2,
    BW_LABEL_MARGIN,
    Math.max(BW_LABEL_MARGIN, canvasHeight - boxHeight - BW_LABEL_MARGIN),
  )
  roundRectPath(context, boxX, boxY, boxWidth, boxHeight, BW_LABEL_RADIUS)
  context.fillStyle = 'rgba(6, 12, 20, 0.72)'
  context.fill()
  context.fillStyle = '#ffffff'
  context.textAlign = onRight ? 'left' : 'right'
  context.fillText(
    text,
    onRight ? boxX + BW_LABEL_PAD_X : boxX + boxWidth - BW_LABEL_PAD_X,
    boxY + boxHeight / 2,
  )
  context.restore()
}

export default function HeatmapView() {
  const [project, setProject] = useState<HeatmapProject | null>(null)
  const [loaded, setLoaded] = useState(false)
  const [mode, setMode] = useState<Mode>('add')
  const [layer, setLayer] = useState<HeatmapLayer>('rssi')
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [calibA, setCalibA] = useState<{ x: number; y: number } | null>(null)
  const [calibB, setCalibB] = useState<{ x: number; y: number } | null>(null)
  const [calibMeters, setCalibMeters] = useState('5')
  const [liveWifi, setLiveWifi] = useState<WifiSignal | null>(null)
  const [wifiError, setWifiError] = useState<string | null>(null)
  const [link, setLink] = useState<HeatmapLinkSettings>(DEFAULT_LINK)
  const [linkBusy, setLinkBusy] = useState(false)
  const [linkError, setLinkError] = useState<string | null>(null)
  const [busyPoint, setBusyPoint] = useState<string | null>(null)
  const [batchRunning, setBatchRunning] = useState(false)
  const [exporting, setExporting] = useState(false)
  const [testProgress, setTestProgress] = useState<LinkTestProgress | null>(null)
  const [notice, setNotice] = useState<{ text: string; kind: 'ok' | 'err' } | null>(null)
  const [imageReady, setImageReady] = useState(false)
  const [canvasSize, setCanvasSize] = useState({ width: 0, height: 0 })

  const imageRef = useRef<HTMLImageElement | null>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const wrapRef = useRef<HTMLDivElement | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const batchRef = useRef(false)
  const busyRef = useRef(false)
  const tapRef = useRef<{ x: number; y: number; at: number; id: number } | null>(null)

  const flash = useCallback((text: string, kind: 'ok' | 'err' = 'ok') => {
    setNotice({ text, kind })
  }, [])

  useEffect(() => {
    if (!notice) return
    const timer = window.setTimeout(() => setNotice(null), 4500)
    return () => window.clearTimeout(timer)
  }, [notice])

  // 载入上次工程
  useEffect(() => {
    let alive = true
    api
      .heatmapLoad()
      .then((raw) => {
        if (!alive || !raw) return
        try {
          const parsed = JSON.parse(raw) as HeatmapProject
          if (
            parsed &&
            parsed.version === 1 &&
            parsed.image &&
            parsed.image_width > 0 &&
            parsed.image_height > 0
          ) {
            setProject({
              ...parsed,
              points: Array.isArray(parsed.points) ? parsed.points : [],
              // 联动测速固定双向，兼容旧工程里保存的单向设置
              link: { ...DEFAULT_LINK, ...(parsed.link ?? {}), direction: 'bidirectional' },
            })
            setLink({ ...DEFAULT_LINK, ...(parsed.link ?? {}), direction: 'bidirectional' })
          }
        } catch {
          /* 损坏的工程直接忽略 */
        }
      })
      .catch(() => undefined)
      .finally(() => {
        if (alive) setLoaded(true)
      })
    return () => {
      alive = false
    }
  }, [])

  // 防抖自动保存
  useEffect(() => {
    if (!loaded || !project) return
    const timer = window.setTimeout(() => {
      void api
        .heatmapSave(JSON.stringify({ ...project, link: { ...link, direction: 'bidirectional' } }))
        .catch(() => undefined)
    }, 900)
    return () => window.clearTimeout(timer)
  }, [project, link, loaded])

  // 实时 Wi-Fi 信号
  useEffect(() => {
    let alive = true
    const tick = async () => {
      try {
        const signal = await api.wifiSignal()
        if (!alive) return
        setLiveWifi(signal)
        setWifiError(null)
      } catch (error) {
        if (!alive) return
        setLiveWifi(null)
        setWifiError(toAppError(error).message)
      }
    }
    void tick()
    const timer = window.setInterval(() => void tick(), 1500)
    return () => {
      alive = false
      window.clearInterval(timer)
    }
  }, [])

  // 链路实测进度
  useEffect(() => {
    let alive = true
    let dispose: (() => void) | undefined
    api
      .onLinktestProgress((payload) => {
        if (alive) setTestProgress(payload)
      })
      .then((unlisten) => {
        if (alive) dispose = unlisten
        else unlisten()
      })
      .catch(() => undefined)
    return () => {
      alive = false
      dispose?.()
    }
  }, [])

  // 载入户型图
  useEffect(() => {
    if (!project?.image) {
      imageRef.current = null
      setImageReady(false)
      return
    }
    let alive = true
    setImageReady(false)
    const image = new Image()
    image.onload = () => {
      if (!alive) return
      imageRef.current = image
      setImageReady(true)
    }
    image.onerror = () => {
      if (!alive) return
      imageRef.current = null
      setImageReady(false)
    }
    image.src = project.image
    return () => {
      alive = false
    }
  }, [project?.image])

  // 画布尺寸随容器变化
  useEffect(() => {
    const element = wrapRef.current
    if (!element || !project) return
    const update = () => {
      const available = Math.max(200, element.clientWidth)
      const ratio = project.image_height / project.image_width
      const maxHeight = Math.max(260, window.innerHeight * 0.66)
      let width = available
      let height = width * ratio
      if (height > maxHeight) {
        height = maxHeight
        width = height / ratio
      }
      setCanvasSize({ width: Math.round(width), height: Math.round(height) })
    }
    update()
    const observer = new ResizeObserver(update)
    observer.observe(element)
    window.addEventListener('resize', update)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', update)
    }
  }, [project?.image_width, project?.image_height])

  const bandwidth = useMemo(
    () => bandwidthDomain(project?.points ?? [], layer === 'download' ? 'download' : 'upload'),
    [project?.points, layer],
  )

  // 绘制底图、热力层、点位与标尺
  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const cssWidth = canvasSize.width
    const cssHeight = canvasSize.height
    if (!cssWidth || !cssHeight) return
    const dpr = Math.min(2, window.devicePixelRatio || 1)
    canvas.width = Math.round(cssWidth * dpr)
    canvas.height = Math.round(cssHeight * dpr)
    const context = canvas.getContext('2d')
    if (!context) return
    context.setTransform(dpr, 0, 0, dpr, 0, 0)
    context.clearRect(0, 0, cssWidth, cssHeight)

    if (!project) return
    if (imageRef.current && imageReady) {
      context.drawImage(imageRef.current, 0, 0, cssWidth, cssHeight)
    } else {
      context.fillStyle = 'rgba(8, 14, 24, 0.7)'
      context.fillRect(0, 0, cssWidth, cssHeight)
      context.fillStyle = '#8fa1b8'
      context.font = '13px sans-serif'
      context.textAlign = 'center'
      context.fillText(t('图片载入中…'), cssWidth / 2, cssHeight / 2)
      context.textAlign = 'start'
    }

    if (layer !== 'none' && project.points.length > 0) {
      const rasterHeight = Math.max(1, Math.round((RASTER_WIDTH * cssHeight) / cssWidth))
      const rasterPoints = project.points
        .map((point) => ({ point, value: layerValue(point, layer) }))
        .filter((entry): entry is { point: HeatmapPoint; value: number } => entry.value != null)
        .map(({ point, value }) => ({
          x: point.x * RASTER_WIDTH,
          y: point.y * rasterHeight,
          value,
        }))
      if (rasterPoints.length > 0) {
        const radiusImagePx = project.px_per_meter
          ? project.px_per_meter * 3
          : Math.hypot(project.image_width, project.image_height) * 0.15
        const radiusRaster = Math.max(
          2,
          (radiusImagePx * RASTER_WIDTH) / Math.max(1, project.image_width),
        )
        const color =
          layer === 'rssi'
            ? rssiColor
            : (value: number) => bandwidthColor(value, bandwidth[0], bandwidth[1])
        const raster = buildHeatmapRaster(
          rasterPoints,
          RASTER_WIDTH,
          rasterHeight,
          radiusRaster,
          2.5,
          color,
        )
        if (raster) {
          const offscreen = document.createElement('canvas')
          offscreen.width = raster.width
          offscreen.height = raster.height
          const offscreenContext = offscreen.getContext('2d')
          if (offscreenContext) {
            const imageData = offscreenContext.createImageData(raster.width, raster.height)
            imageData.data.set(raster.data)
            offscreenContext.putImageData(imageData, 0, 0)
            context.save()
            context.imageSmoothingEnabled = true
            context.drawImage(offscreen, 0, 0, cssWidth, cssHeight)
            context.restore()
          }
        }
      }
    }

    // 点位
    project.points.forEach((point, index) => {
      const px = point.x * cssWidth
      const py = point.y * cssHeight
      const [r, g, b] = rssiColor(point.rssi)
      const radius = point.id === selectedId ? 8 : 6
      context.save()
      context.beginPath()
      context.arc(px, py, radius, 0, Math.PI * 2)
      context.fillStyle = `rgb(${r}, ${g}, ${b})`
      context.fill()
      context.lineWidth = point.id === selectedId ? 2.5 : 1.5
      context.strokeStyle = point.id === selectedId ? '#ffffff' : 'rgba(8, 14, 24, 0.75)'
      context.stroke()
      context.font = '600 11px sans-serif'
      context.textAlign = 'center'
      context.fillStyle = '#08111d'
      context.fillText(`${Math.round(point.rssi)}`, px, py - 11)
      context.fillStyle = 'rgba(255,255,255,0.72)'
      context.font = '9px sans-serif'
      context.fillText(`#${index + 1}`, px, py + 19)
      context.restore()
      // 上下行带宽标签：与圆点垂直居中，避开上方的 RSSI 与下方的 #编号
      const bandwidthLabel = pointBandwidthLabel(point)
      if (bandwidthLabel) {
        drawBandwidthPill(context, bandwidthLabel, px, py, radius, cssWidth, cssHeight)
      }
    })

    // 标定：第一次点击先画出蓝色起点，第二次点击再连成虚线并标出终点
    if (calibA) {
      const ax = calibA.x * cssWidth
      const ay = calibA.y * cssHeight
      context.save()
      context.shadowColor = 'rgba(0, 0, 0, 0.7)'
      context.shadowBlur = 4
      if (calibB) {
        const bx = calibB.x * cssWidth
        const by = calibB.y * cssHeight
        context.strokeStyle = '#38e1ff'
        context.lineWidth = 2
        context.setLineDash([6, 4])
        context.beginPath()
        context.moveTo(ax, ay)
        context.lineTo(bx, by)
        context.stroke()
        context.setLineDash([])
        context.beginPath()
        context.arc(bx, by, 5, 0, Math.PI * 2)
        context.fillStyle = '#38e1ff'
        context.fill()
        context.strokeStyle = '#ffffff'
        context.lineWidth = 1.5
        context.stroke()
      }
      context.beginPath()
      context.arc(ax, ay, 5, 0, Math.PI * 2)
      context.fillStyle = '#38e1ff'
      context.fill()
      context.strokeStyle = '#ffffff'
      context.lineWidth = 1.5
      context.stroke()
      context.font = '600 11px "Microsoft YaHei UI", sans-serif'
      context.textAlign = 'left'
      context.textBaseline = 'bottom'
      context.fillStyle = '#38e1ff'
      context.fillText(t('起点'), ax + 9, ay - 8)
      if (calibB) {
        context.fillText(t('终点'), calibB.x * cssWidth + 9, calibB.y * cssHeight - 8)
      }
      context.restore()
    }

    // 比例尺
    if (project.px_per_meter) {
      const pxPerMeter = project.px_per_meter * (cssWidth / Math.max(1, project.image_width))
      const candidates = [1, 2, 5, 10, 20]
      const meters = candidates.find((value) => pxPerMeter * value >= 60) ?? 20
      const barWidth = pxPerMeter * meters
      const x = 14
      const y = cssHeight - 16
      context.save()
      context.strokeStyle = 'rgba(255,255,255,0.85)'
      context.lineWidth = 2
      context.beginPath()
      context.moveTo(x, y)
      context.lineTo(x + barWidth, y)
      context.moveTo(x, y - 4)
      context.lineTo(x, y + 4)
      context.moveTo(x + barWidth, y - 4)
      context.lineTo(x + barWidth, y + 4)
      context.stroke()
      context.fillStyle = 'rgba(255,255,255,0.9)'
      context.font = '11px sans-serif'
      context.textAlign = 'left'
      context.fillText(`${meters} m`, x, y - 8)
      context.restore()
    }
  }, [project, layer, selectedId, calibA, calibB, imageReady, canvasSize, bandwidth])

  const updatePoint = useCallback((id: string, patch: Partial<HeatmapPoint>) => {
    setProject((previous) =>
      previous
        ? {
            ...previous,
            points: previous.points.map((point) =>
              point.id === id ? { ...point, ...patch } : point,
            ),
          }
        : previous,
    )
  }, [])

  const sampleRssi = useCallback(async (): Promise<{ rssi: number; info: WifiSignal | null }> => {
    const samples: number[] = []
    let info: WifiSignal | null = null
    for (let index = 0; index < 3; index += 1) {
      try {
        const signal = await api.wifiSignal()
        info = signal
        samples.push(signal.rssi_dbm)
      } catch {
        /* 单次失败不中断，最多三次都失败时使用手动值 */
      }
      if (index < 2) await delay(150)
    }
    return { rssi: samples.length > 0 ? median(samples) : -75, info }
  }, [])

  const runBandwidthForPoint = useCallback(
    async (pointId: string, settings: HeatmapLinkSettings) => {
      if (!settings.host || !settings.port) return
      setBusyPoint(pointId)
      setTestProgress(null)
      try {
        const report = await api.linktestRun(
          settings.host,
          settings.port,
          Math.round(settings.seconds * 1000),
          'bidirectional',
        )
        updatePoint(pointId, {
          upload_mbps: report.upload_mbps,
          download_mbps: report.download_mbps,
          rtt_ms: report.rtt_ms,
          bandwidth_error: null,
        })
      } catch (error) {
        const message = toAppError(error).message
        updatePoint(pointId, { bandwidth_error: message })
        flash(t('点位测速失败：{0}', message), 'err')
      } finally {
        setBusyPoint(null)
        setTestProgress(null)
      }
    },
    [flash, updatePoint],
  )

  const addPointAt = useCallback(
    async (x: number, y: number) => {
      if (!project || busyRef.current) return
      busyRef.current = true
      setBusyPoint('new')
      try {
        const { rssi, info } = await sampleRssi()
        const point: HeatmapPoint = {
          id: makeId(),
          x,
          y,
          rssi,
          signal: info?.signal ?? 0,
          ssid: info?.ssid ?? t('手动'),
          bssid: info?.bssid ?? '',
          upload_mbps: null,
          download_mbps: null,
          rtt_ms: null,
          measured_at: Date.now(),
          bandwidth_error: null,
        }
        setProject((previous) =>
          previous ? { ...previous, points: [...previous.points, point] } : previous,
        )
        setSelectedId(point.id)
        if (!info) {
          flash(t('未能读取 Wi-Fi，已添加点位，请手动填写 dBm'), 'err')
        } else {
          flash(t('已采集 {0} dBm', Math.round(rssi)), 'ok')
        }
        if (link.host && link.port) {
          await runBandwidthForPoint(point.id, link)
        }
      } finally {
        busyRef.current = false
        setBusyPoint(null)
      }
    },
    [project, sampleRssi, link, flash, runBandwidthForPoint],
  )

  const applyTap = useCallback(
    (event: PointerEvent<HTMLCanvasElement>) => {
      if (!project) return
      const rect = event.currentTarget.getBoundingClientRect()
      const x = clamp((event.clientX - rect.left) / rect.width, 0, 1)
      const y = clamp((event.clientY - rect.top) / rect.height, 0, 1)
      if (mode === 'calibrate') {
        if (!calibA || calibB) {
          setCalibA({ x, y })
          setCalibB(null)
        } else {
          setCalibB({ x, y })
        }
        return
      }
      if (mode === 'add') {
        void addPointAt(x, y)
        return
      }
      let best: HeatmapPoint | null = null
      let bestDistance = 0.04
      for (const point of project.points) {
        const distance = Math.hypot(point.x - x, point.y - y)
        if (distance < bestDistance) {
          bestDistance = distance
          best = point
        }
      }
      setSelectedId(best?.id ?? null)
    },
    [project, mode, calibA, calibB, addPointAt],
  )

  // 按下/抬起位移很小才算点击，避免手机上滑动页面时误加点位
  const handlePointerDown = useCallback((event: PointerEvent<HTMLCanvasElement>) => {
    tapRef.current = { x: event.clientX, y: event.clientY, at: Date.now(), id: event.pointerId }
  }, [])

  const handlePointerUp = useCallback(
    (event: PointerEvent<HTMLCanvasElement>) => {
      const start = tapRef.current
      tapRef.current = null
      if (!start || start.id !== event.pointerId) return
      if (Date.now() - start.at > 600) return
      if (Math.hypot(event.clientX - start.x, event.clientY - start.y) > 9) return
      applyTap(event)
    },
    [applyTap],
  )

  const handlePointerCancel = useCallback(() => {
    tapRef.current = null
  }, [])

  const handleFile = useCallback(
    async (event: ChangeEvent<HTMLInputElement>) => {
      const file = event.target.files?.[0]
      event.target.value = ''
      if (!file) return
      if (
        project &&
        project.points.length > 0 &&
        !window.confirm(t('导入新的户型图会清空当前点位与标定，继续？'))
      ) {
        return
      }
      try {
        const image = await downscaleImage(file, MAX_IMAGE_SIDE)
        setProject({
          version: 1,
          image: image.dataUrl,
          image_width: image.width,
          image_height: image.height,
          px_per_meter: null,
          points: [],
          link,
        })
        setSelectedId(null)
        setCalibA(null)
        setCalibB(null)
        setLayer('rssi')
        setMode('calibrate')
        flash(t('户型图已导入，请点两下标注一段实际长度为它定比例'), 'ok')
      } catch (error) {
        flash(toAppError(error).message, 'err')
      }
    },
    [project, link, flash],
  )

  const applyCalibration = useCallback(() => {
    if (!project || !calibA || !calibB) {
      flash(t('请先在图上点选两点'), 'err')
      return
    }
    const meters = Number(calibMeters)
    if (!Number.isFinite(meters) || meters <= 0) {
      flash(t('请输入有效的实际长度（米）'), 'err')
      return
    }
    const dx = (calibB.x - calibA.x) * project.image_width
    const dy = (calibB.y - calibA.y) * project.image_height
    const pixels = Math.hypot(dx, dy)
    if (pixels < 8) {
      flash(t('两点距离太近，请重新标定'), 'err')
      return
    }
    const pxPerMeter = pixels / meters
    setProject((previous) => (previous ? { ...previous, px_per_meter: pxPerMeter } : previous))
    setCalibA(null)
    setCalibB(null)
    setMode('add')
    flash(t('比例已设为 {0} px/m', pxPerMeter.toFixed(1)), 'ok')
  }, [project, calibA, calibB, calibMeters, flash])

  const linkNow = useCallback(async () => {
    const trimmed = link.code.trim()
    if (!/^\d{6}$/.test(trimmed)) {
      setLinkError(t('请输入对端「链路实测」显示的服务端连接码（6 位数字）'))
      return
    }
    setLinkBusy(true)
    setLinkError(null)
    try {
      const found = await api.linktestDiscover(Number(trimmed))
      setLink((previous) => ({ ...previous, host: found.host, port: found.port }))
      flash(t('已联动 {0}:{1}', found.host, found.port), 'ok')
    } catch (error) {
      setLink((previous) => ({ ...previous, host: null, port: null }))
      setLinkError(toAppError(error).message)
    } finally {
      setLinkBusy(false)
    }
  }, [link.code, flash])

  const fillMissingBandwidth = useCallback(async () => {
    if (!project || !link.host || !link.port || batchRef.current) return
    const targets = project.points.filter(
      (point) => point.upload_mbps == null && point.download_mbps == null,
    )
    if (targets.length === 0) {
      flash(t('所有点位都已有带宽数据'), 'ok')
      return
    }
    batchRef.current = true
    setBatchRunning(true)
    try {
      for (const target of targets) {
        if (!batchRef.current) break
        await runBandwidthForPoint(target.id, link)
      }
    } finally {
      batchRef.current = false
      setBatchRunning(false)
    }
  }, [project, link, runBandwidthForPoint, flash])

  const cancelBatch = useCallback(() => {
    batchRef.current = false
    void api.linktestCancel().catch(() => undefined)
  }, [])

  const resamplePoint = useCallback(
    async (pointId: string) => {
      setBusyPoint(pointId)
      try {
        const { rssi, info } = await sampleRssi()
        updatePoint(pointId, {
          rssi,
          signal: info?.signal ?? 0,
          ssid: info?.ssid ?? t('手动'),
          bssid: info?.bssid ?? '',
          measured_at: Date.now(),
        })
        flash(t('已重新采样 {0} dBm', Math.round(rssi)), 'ok')
      } finally {
        setBusyPoint(null)
      }
    },
    [sampleRssi, updatePoint, flash],
  )

  const removePoint = useCallback(
    (pointId: string) => {
      setProject((previous) =>
        previous
          ? { ...previous, points: previous.points.filter((point) => point.id !== pointId) }
          : previous,
      )
      setSelectedId((current) => (current === pointId ? null : current))
    },
    [],
  )

  const undoLastPoint = useCallback(() => {
    setProject((previous) => {
      if (!previous || previous.points.length === 0) return previous
      return { ...previous, points: previous.points.slice(0, -1) }
    })
  }, [])

  const clearProject = useCallback(() => {
    if (!project) return
    if (!window.confirm(t('清空当前户型图与所有点位？'))) return
    setProject(null)
    setSelectedId(null)
    setCalibA(null)
    setCalibB(null)
    void api
      .heatmapSave(
        JSON.stringify({
          version: 1,
          image: '',
          image_width: 0,
          image_height: 0,
          px_per_meter: null,
          points: [],
          link: { ...link, direction: 'bidirectional' },
        }),
      )
      .catch(() => undefined)
  }, [project, link])

  const exportImage = useCallback(async () => {
    if (!project || !imageRef.current || exporting) return
    setExporting(true)
    try {
      const data = renderHeatmapPng(project, {
        layer,
        image: imageRef.current,
        bandwidth,
      })
      const saved = await api.heatmapExport(data, exportFileName())
      flash(t('已导出：{0}', saved), 'ok')
    } catch (error) {
      flash(t('导出失败：{0}', toAppError(error).message), 'err')
    } finally {
      setExporting(false)
    }
  }, [project, layer, bandwidth, exporting, flash])

  const selected = project?.points.find((point) => point.id === selectedId) ?? null
  const selectedIndex = selected && project
    ? project.points.findIndex((point) => point.id === selected.id)
    : -1
  const bssids = new Set((project?.points ?? []).map((point) => point.bssid).filter(Boolean))
  const linked = Boolean(link.host && link.port)

  return (
    <div className="heatmap">
      {notice && (
        <div className={`heatmap-toast heatmap-toast--${notice.kind}`}>{notice.text}</div>
      )}

      <header className="heatmap__head">
        <p>
          {t('导入户型图，标定比例后走动采点；支持联动链路实测记录每个点位的真实上下行带宽。')}
        </p>
        <div className="heatmap__head-meta">
          {liveWifi ? (
            <span className="chip chip--ok" title={liveWifi.bssid}>
              <span className="chip__dot" />
              {liveWifi.ssid} · {liveWifi.rssi_dbm} dBm
            </span>
          ) : (
            <span className="chip chip--warn" title={wifiError ?? undefined}>
              <span className="chip__dot" />
              {wifiError ? t('Wi-Fi 不可用') : t('读取中…')}
            </span>
          )}
          <button
            type="button"
            className="btn btn--ghost"
            onClick={() => void exportImage()}
            disabled={!project || exporting}
          >
            {exporting ? t('导出中…') : t('导出图片')}
          </button>
          <button
            type="button"
            className="btn btn--primary"
            onClick={() => fileInputRef.current?.click()}
          >
            {t('导入户型图')}
          </button>
          <input
            ref={fileInputRef}
            type="file"
            accept="image/*"
            hidden
            onChange={(event) => void handleFile(event)}
          />
        </div>
      </header>

      {wifiError && <div className="heatmap-wifi-hint">{wifiError}</div>}

      <div className="heatmap__layout">
        <section className="panel heatmap__canvas-panel">
          <div className="heatmap-toolbar">
            <div className="heatmap-segmented" role="group" aria-label={t('模式')}>
              {(Object.keys(MODE_LABELS) as Mode[]).map((value) => (
                <button
                  key={value}
                  type="button"
                  className={`heatmap-segmented__btn${mode === value ? ' is-active' : ''}`}
                  aria-pressed={mode === value}
                  onClick={() => setMode(value)}
                >
                  {t(MODE_LABELS[value])}
                </button>
              ))}
            </div>
            <label className="heatmap-select">
              {t('图层')}
              <select
                className="toolbox-input toolbox-input--sm"
                value={layer}
                onChange={(event) => setLayer(event.target.value as HeatmapLayer)}
              >
                {(Object.keys(LAYER_LABELS) as HeatmapLayer[]).map((value) => (
                  <option key={value} value={value}>
                    {t(LAYER_LABELS[value])}
                  </option>
                ))}
              </select>
            </label>
            <button
              type="button"
              className="btn btn--ghost btn--sm"
              onClick={undoLastPoint}
              disabled={!project || project.points.length === 0}
            >
              {t('撤销上一个')}
            </button>
            <button
              type="button"
              className="btn btn--ghost btn--sm"
              onClick={clearProject}
              disabled={!project}
            >
              {t('清空')}
            </button>
            {project && (
              <span className="heatmap-count">
                {t('{0} 个点位', project.points.length)}
                {project.px_per_meter
                  ? ` · ${project.px_per_meter.toFixed(1)} px/m`
                  : t(' · 未标定比例')}
              </span>
            )}
          </div>

          {project && mode === 'calibrate' && (
            <div className="heatmap-calib">
              <span>
                {calibA && !calibB
                  ? t('再点第二个点，形成一段已知长度的墙')
                  : calibA && calibB
                    ? t('输入这段墙的实际长度')
                    : t('在户型图上点选一段已知长度的墙（两点）')}
              </span>
              <input
                className="toolbox-input toolbox-input--sm"
                type="number"
                min={0.1}
                step={0.1}
                value={calibMeters}
                onChange={(event) => setCalibMeters(event.target.value)}
                aria-label={t('实际长度（米）')}
              />
              <span>{t('米')}</span>
              <button
                type="button"
                className="btn btn--primary btn--sm"
                onClick={applyCalibration}
                disabled={!calibA || !calibB}
              >
                {t('确定比例')}
              </button>
            </div>
          )}

          <div className="heatmap-canvas-wrap" ref={wrapRef}>
            {project ? (
              <>
                <canvas
                  ref={canvasRef}
                  className={`heatmap-canvas heatmap-canvas--${mode}`}
                  style={{ width: canvasSize.width, height: canvasSize.height }}
                  onPointerDown={handlePointerDown}
                  onPointerUp={handlePointerUp}
                  onPointerCancel={handlePointerCancel}
                />
                {layer !== 'none' && project.points.length > 0 && (
                  <div className="heatmap-legend">
                    <span className="heatmap-legend__title">
                      {layer === 'rssi' ? t('信号强度 (dBm)') : `${t(LAYER_LABELS[layer])} (Mbps)`}
                    </span>
                    <div
                      className="heatmap-legend__bar"
                      style={{
                        background:
                          layer === 'rssi'
                            ? RSSI_GRADIENT
                            : 'linear-gradient(90deg, #ef4444 0%, #fbbf24 50%, #22c55e 100%)',
                      }}
                    />
                    <div className="heatmap-legend__labels">
                      {layer === 'rssi' ? (
                        <>
                          <span>-90</span>
                          <span>-70</span>
                          <span>-50</span>
                        </>
                      ) : (
                        <>
                          <span>{bandwidth[0].toFixed(0)}</span>
                          <span>{((bandwidth[0] + bandwidth[1]) / 2).toFixed(0)}</span>
                          <span>{bandwidth[1].toFixed(0)}</span>
                        </>
                      )}
                    </div>
                  </div>
                )}
                {busyPoint && (
                  <div className="heatmap-busy">
                    {busyPoint === 'new'
                      ? t('正在采样…')
                      : testProgress?.message || t('正在为点位测速…')}
                  </div>
                )}
              </>
            ) : (
              <div className="heatmap-empty">
                <strong>{t('还没有户型图')}</strong>
                <p>{t('导入一张户型图、自己画的平面图或房间照片，然后标定比例、点击采点。')}</p>
                <button
                  type="button"
                  className="btn btn--primary"
                  onClick={() => fileInputRef.current?.click()}
                >
                  {t('导入户型图')}
                </button>
              </div>
            )}
          </div>
        </section>

        <aside className="heatmap__side">
          <section className="panel">
            <div className="panel__head">
              <div className="panel__title">{t('联动链路实测')}</div>
              <span className={`chip${linked ? ' chip--ok' : ''}`}>
                <span className="chip__dot" />
                {linked ? t('已联动') : t('未联动')}
              </span>
            </div>
            <div className="panel__body heatmap-link">
              <p className="heatmap-link__hint">
                {t('在另一台设备打开「链路实测」并用简单模式启动服务端，把显示的 6 位连接码填到这里；之后每个采点会自动测一次上下行带宽。')}
              </p>
              <div className="heatmap-link__row">
                <input
                  className="toolbox-input"
                  inputMode="numeric"
                  maxLength={6}
                  placeholder={t('对端连接码（6 位数字）')}
                  value={link.code}
                  onChange={(event) => {
                    setLink((previous) => ({
                      ...previous,
                      code: event.target.value.replace(/\D/g, '').slice(0, 6),
                    }))
                    setLinkError(null)
                  }}
                />
                <button
                  type="button"
                  className="btn btn--primary btn--sm"
                  onClick={() => void linkNow()}
                  disabled={linkBusy}
                >
                  {linkBusy ? t('查找中…') : t('联动')}
                </button>
              </div>
              {linked && (
                <div className="heatmap-link__target">
                  {t('对端 {0}:{1}', link.host ?? '', link.port ?? '')}
                </div>
              )}
              {linkError && <div className="heatmap-link__error">{linkError}</div>}
              <div className="heatmap-link__row">
                <span className="heatmap-link__label">{t('每方向时长')}</span>
                <input
                  className="toolbox-input toolbox-input--sm"
                  type="number"
                  min={1}
                  max={10}
                  step={1}
                  value={link.seconds}
                  disabled={busyPoint != null || batchRunning}
                  onChange={(event) =>
                    setLink((previous) => ({
                      ...previous,
                      seconds: clamp(Number(event.target.value) || 3, 1, 10),
                    }))
                  }
                />
                <span className="heatmap-link__unit">{t('秒')}</span>
              </div>
              <div className="heatmap-link__actions">
                <button
                  type="button"
                  className="btn btn--ghost btn--sm"
                  onClick={() => void fillMissingBandwidth()}
                  disabled={!linked || !project || project.points.length === 0 || batchRunning}
                >
                  {batchRunning ? t('补测中…') : t('补测缺失带宽')}
                </button>
                {batchRunning && (
                  <button type="button" className="btn btn--danger btn--sm" onClick={cancelBatch}>
                    {t('取消')}
                  </button>
                )}
              </div>
              {testProgress && busyPoint && (
                <div className="heatmap-link__progress">
                  {testProgress.message || `${testProgress.phase} ${testProgress.mbps.toFixed(1)} Mbps`}
                </div>
              )}
            </div>
          </section>

          <section className="panel heatmap-points">
            <div className="panel__head">
              <div className="panel__title">{t('测量点位')}</div>
              <span className="overview-lower__count">{project?.points.length ?? 0}</span>
            </div>
            <div className="panel__body">
              {bssids.size > 1 && (
                <div className="heatmap-link__error">
                  {t('测量过程中检测到多个 BSSID，可能发生了 AP 漫游，热力图数据会混合不同 AP。')}
                </div>
              )}
              {!project || project.points.length === 0 ? (
                <p className="heatmap-points__empty">
                  {t('切换到「添加点位」，在户型图上点击即可采集当前位置的 Wi-Fi 信号。')}
                </p>
              ) : (
                <ul className="heatmap-points__list">
                  {project.points.map((point, index) => (
                    <li
                      key={point.id}
                      className={`heatmap-point${selectedId === point.id ? ' is-selected' : ''}`}
                      onClick={() => setSelectedId(point.id)}
                    >
                      <div className="heatmap-point__main">
                        <strong>#{index + 1}</strong>
                        <span>{formatDbm(point.rssi)}</span>
                        <span className="heatmap-point__bw">
                          ↑ {pointMbps(point.upload_mbps)} / ↓ {pointMbps(point.download_mbps)}
                        </span>
                      </div>
                      <div className="heatmap-point__meta">
                        {point.ssid} · {nowLabel(point.measured_at)}
                        {point.bandwidth_error ? t(' · 测速失败：{0}', tb(point.bandwidth_error)) : ''}
                      </div>
                      <div className="heatmap-point__actions">
                        <button
                          type="button"
                          className="btn btn--ghost btn--sm"
                          disabled={busyPoint != null}
                          onClick={(event) => {
                            event.stopPropagation()
                            void resamplePoint(point.id)
                          }}
                        >
                          {busyPoint === point.id ? t('采样中…') : t('重新采样')}
                        </button>
                        <button
                          type="button"
                          className="btn btn--ghost btn--sm"
                          disabled={!linked || busyPoint != null || batchRunning}
                          onClick={(event) => {
                            event.stopPropagation()
                            void runBandwidthForPoint(point.id, link)
                          }}
                        >
                          {t('测带宽')}
                        </button>
                        <button
                          type="button"
                          className="btn btn--danger btn--sm"
                          onClick={(event) => {
                            event.stopPropagation()
                            removePoint(point.id)
                          }}
                        >
                          {t('删除')}
                        </button>
                      </div>
                    </li>
                  ))}
                </ul>
              )}

              {selected && (
                <div className="heatmap-point-editor">
                  <div className="heatmap-point-editor__title">
                    {t('点位 #{0} 编辑', selectedIndex + 1)}
                  </div>
                  <label className="heatmap-point-editor__row">
                    <span>{t('信号（dBm）')}</span>
                    <input
                      className="toolbox-input toolbox-input--sm"
                      type="number"
                      min={-100}
                      max={-10}
                      step={1}
                      value={Math.round(selected.rssi)}
                      onChange={(event) => {
                        const value = Number(event.target.value)
                        if (Number.isFinite(value)) {
                          updatePoint(selected.id, {
                            rssi: clamp(value, -100, -10),
                            measured_at: Date.now(),
                          })
                        }
                      }}
                    />
                  </label>
                  <div className="heatmap-point-editor__row">
                    <span>SSID</span>
                    <span>{selected.ssid || '—'}</span>
                  </div>
                  <div className="heatmap-point-editor__row">
                    <span>BSSID</span>
                    <span>{selected.bssid || '—'}</span>
                  </div>
                  {selected.rtt_ms != null && (
                    <div className="heatmap-point-editor__row">
                      <span>RTT</span>
                      <span>{selected.rtt_ms.toFixed(1)} ms</span>
                    </div>
                  )}
                </div>
              )}
            </div>
          </section>
        </aside>
      </div>
    </div>
  )
}
