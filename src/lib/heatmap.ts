import type { LinkTestDirection } from './ipc'
import { t } from './i18n'

export type HeatmapLayer = 'rssi' | 'upload' | 'download' | 'none'

export interface HeatmapPoint {
  id: string
  /** 归一化坐标（0–1），相对于户型图 */
  x: number
  y: number
  rssi: number
  signal: number
  ssid: string
  bssid: string
  upload_mbps: number | null
  download_mbps: number | null
  rtt_ms: number | null
  measured_at: number
  /** 该点位联动测速失败时的原因 */
  bandwidth_error?: string | null
}

export interface HeatmapLinkSettings {
  code: string
  host: string | null
  port: number | null
  direction: LinkTestDirection
  seconds: number
}

export interface HeatmapProject {
  version: 1
  image: string
  image_width: number
  image_height: number
  px_per_meter: number | null
  points: HeatmapPoint[]
  link: HeatmapLinkSettings
}

export const DEFAULT_LINK: HeatmapLinkSettings = {
  code: '',
  host: null,
  port: null,
  direction: 'bidirectional',
  seconds: 3,
}

export function makeId(): string {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`
}

export function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value))
}

export function median(values: number[]): number {
  if (values.length === 0) return 0
  const sorted = [...values].sort((a, b) => a - b)
  const middle = Math.floor(sorted.length / 2)
  return sorted.length % 2 === 0 ? (sorted[middle - 1] + sorted[middle]) / 2 : sorted[middle]
}

type Rgb = [number, number, number]

interface ColorStop {
  value: number
  color: Rgb
}

const RSSI_STOPS: ColorStop[] = [
  { value: -90, color: [239, 68, 68] },
  { value: -80, color: [249, 115, 22] },
  { value: -70, color: [251, 191, 36] },
  { value: -60, color: [163, 230, 53] },
  { value: -45, color: [34, 197, 94] },
]

function lerpColor(from: Rgb, to: Rgb, t: number): Rgb {
  const ratio = clamp(t, 0, 1)
  return [
    Math.round(from[0] + (to[0] - from[0]) * ratio),
    Math.round(from[1] + (to[1] - from[1]) * ratio),
    Math.round(from[2] + (to[2] - from[2]) * ratio),
  ]
}

/** dBm → 颜色：-45 以上绿色，-90 以下红色 */
export function rssiColor(dbm: number): Rgb {
  if (dbm <= RSSI_STOPS[0].value) return RSSI_STOPS[0].color
  for (let i = 1; i < RSSI_STOPS.length; i += 1) {
    const prev = RSSI_STOPS[i - 1]
    const next = RSSI_STOPS[i]
    if (dbm <= next.value) {
      const t = (dbm - prev.value) / (next.value - prev.value)
      return lerpColor(prev.color, next.color, t)
    }
  }
  return RSSI_STOPS[RSSI_STOPS.length - 1].color
}

/** 带宽 → 颜色：区间内低值红色，高值绿色 */
export function bandwidthColor(mbps: number, min: number, max: number): Rgb {
  const span = max - min
  const t = span <= 0.0001 ? 0.75 : clamp((mbps - min) / span, 0, 1)
  if (t < 0.5) {
    return lerpColor([239, 68, 68], [251, 191, 36], t / 0.5)
  }
  return lerpColor([251, 191, 36], [34, 197, 94], (t - 0.5) / 0.5)
}

export interface RasterPoint {
  x: number
  y: number
  value: number
}

export interface HeatmapRaster {
  width: number
  height: number
  data: Uint8ClampedArray
}

/**
 * 反距离加权插值（IDW）。points 使用栅格像素坐标，radiusPx 也是栅格像素。
 * 超出半径的格子保持透明。
 */
export function buildHeatmapRaster(
  points: RasterPoint[],
  width: number,
  height: number,
  radiusPx: number,
  power: number,
  color: (value: number) => Rgb,
  alpha = 150,
): HeatmapRaster | null {
  if (points.length === 0 || width <= 0 || height <= 0) return null
  const data = new Uint8ClampedArray(width * height * 4)
  const maxDistSq = radiusPx * radiusPx
  for (let gy = 0; gy < height; gy += 1) {
    const cy = gy + 0.5
    for (let gx = 0; gx < width; gx += 1) {
      const cx = gx + 0.5
      let weightSum = 0
      let valueSum = 0
      let exact: number | null = null
      for (const point of points) {
        const dx = cx - point.x
        const dy = cy - point.y
        const distSq = dx * dx + dy * dy
        if (distSq > maxDistSq) continue
        if (distSq < 0.0001) {
          exact = point.value
          break
        }
        const weight = 1 / Math.pow(Math.sqrt(distSq), power)
        weightSum += weight
        valueSum += weight * point.value
      }
      const value = exact ?? (weightSum > 0 ? valueSum / weightSum : null)
      if (value == null) continue
      const [r, g, b] = color(value)
      const index = (gy * width + gx) * 4
      data[index] = r
      data[index + 1] = g
      data[index + 2] = b
      data[index + 3] = alpha
    }
  }
  return { width, height, data }
}

export function layerValue(point: HeatmapPoint, layer: HeatmapLayer): number | null {
  if (layer === 'rssi') return point.rssi
  if (layer === 'upload') return point.upload_mbps
  if (layer === 'download') return point.download_mbps
  return null
}

export function bandwidthDomain(
  points: HeatmapPoint[],
  layer: 'upload' | 'download',
): [number, number] {
  const values = points
    .map((point) => (layer === 'upload' ? point.upload_mbps : point.download_mbps))
    .filter((value): value is number => value != null && Number.isFinite(value))
  if (values.length === 0) return [0, 1]
  return [Math.min(...values), Math.max(...values)]
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image()
    image.onload = () => resolve(image)
    image.onerror = () => reject(new Error(t('图片加载失败')))
    image.src = src
  })
}

export interface LoadedImage {
  dataUrl: string
  width: number
  height: number
}

/** 读取文件并降采样到最长边 maxSide 像素，避免工程文件过大。 */
export async function downscaleImage(file: File, maxSide = 2000): Promise<LoadedImage> {
  const url = URL.createObjectURL(file)
  try {
    const image = await loadImage(url)
    const scale = Math.min(1, maxSide / Math.max(image.naturalWidth, image.naturalHeight))
    const width = Math.max(1, Math.round(image.naturalWidth * scale))
    const height = Math.max(1, Math.round(image.naturalHeight * scale))
    const canvas = document.createElement('canvas')
    canvas.width = width
    canvas.height = height
    const context = canvas.getContext('2d')
    if (!context) throw new Error(t('无法创建图片画布'))
    context.drawImage(image, 0, 0, width, height)
    const jpeg = /jpe?g/i.test(file.type) || /\.jpe?g$/i.test(file.name)
    const dataUrl = canvas.toDataURL(jpeg ? 'image/jpeg' : 'image/png', 0.85)
    return { dataUrl, width, height }
  } finally {
    URL.revokeObjectURL(url)
  }
}

export function formatDbm(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  return `${Math.round(value)} dBm`
}

export function formatMbps(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} Mbps`
}

/** 紧凑带宽数值（画布标签用，不带单位）：≥100 取整，其余保留一位小数 */
export function compactMbps(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  return value >= 100 ? value.toFixed(0) : value.toFixed(1)
}

/**
 * 点位带宽标签（画布与导出共用）：`↑328 ↓365`。
 * 只有一个方向有值时只显示该方向；两个方向都缺失返回 null（不绘制标签）。
 */
export function pointBandwidthLabel(point: HeatmapPoint): string | null {
  const hasUp = point.upload_mbps != null && Number.isFinite(point.upload_mbps)
  const hasDown = point.download_mbps != null && Number.isFinite(point.download_mbps)
  if (!hasUp && !hasDown) return null
  const parts: string[] = []
  if (hasUp) parts.push(`↑${compactMbps(point.upload_mbps)}`)
  if (hasDown) parts.push(`↓${compactMbps(point.download_mbps)}`)
  return parts.join(' ')
}

const EXPORT_LAYER_TITLES: Record<HeatmapLayer, string> = {
  rssi: '信号强度 (dBm)',
  upload: '上传带宽 (Mbps)',
  download: '下载带宽 (Mbps)',
  none: '户型图',
}

function exportTimestamp(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`
}

function drawExportTitle(
  context: CanvasRenderingContext2D,
  project: HeatmapProject,
  layer: HeatmapLayer,
  scale: number,
  now: Date,
): void {
  const pad = 14 * scale
  const titleSize = 19 * scale
  const subSize = 12 * scale
  context.save()
  context.textAlign = 'left'
  context.textBaseline = 'top'
  context.font = `600 ${titleSize}px "Microsoft YaHei UI", sans-serif`
  const title = t('NETVORO · Wi-Fi 覆盖热力图')
  const titleWidth = context.measureText(title).width
  const subtitle = t('{0} · {1} 个点位 · {2}', t(EXPORT_LAYER_TITLES[layer]), project.points.length, exportTimestamp(now))
  context.font = `400 ${subSize}px "Microsoft YaHei UI", sans-serif`
  const subtitleWidth = context.measureText(subtitle).width
  const boxWidth = Math.max(titleWidth, subtitleWidth) + pad * 2
  const boxHeight = titleSize + subSize + pad * 2 + 4 * scale
  context.fillStyle = 'rgba(5, 10, 18, 0.74)'
  context.fillRect(pad, pad, boxWidth, boxHeight)
  context.strokeStyle = 'rgba(140, 190, 255, 0.38)'
  context.lineWidth = Math.max(1, scale)
  context.strokeRect(pad, pad, boxWidth, boxHeight)
  context.fillStyle = '#e9f1fb'
  context.font = `600 ${titleSize}px "Microsoft YaHei UI", sans-serif`
  context.fillText(title, pad * 2, pad + pad * 0.7)
  context.fillStyle = '#9aabc2'
  context.font = `400 ${subSize}px "Microsoft YaHei UI", sans-serif`
  context.fillText(subtitle, pad * 2, pad + pad * 0.7 + titleSize + 4 * scale)
  context.restore()
}

function drawExportLegend(
  context: CanvasRenderingContext2D,
  width: number,
  height: number,
  layer: HeatmapLayer,
  bandwidth: [number, number],
  scale: number,
): void {
  if (layer === 'none') return
  const boxWidth = 250 * scale
  const boxHeight = 64 * scale
  const margin = 16 * scale
  const x = width - boxWidth - margin
  const y = height - boxHeight - margin
  context.save()
  context.fillStyle = 'rgba(5, 10, 18, 0.78)'
  context.fillRect(x, y, boxWidth, boxHeight)
  context.strokeStyle = 'rgba(140, 190, 255, 0.38)'
  context.lineWidth = Math.max(1, scale)
  context.strokeRect(x, y, boxWidth, boxHeight)
  context.textAlign = 'left'
  context.textBaseline = 'top'
  context.fillStyle = '#9aabc2'
  context.font = `400 ${11 * scale}px "Microsoft YaHei UI", sans-serif`
  context.fillText(EXPORT_LAYER_TITLES[layer], x + 12 * scale, y + 9 * scale)

  const barX = x + 12 * scale
  const barY = y + 27 * scale
  const barWidth = boxWidth - 24 * scale
  const barHeight = 10 * scale
  const gradient = context.createLinearGradient(barX, barY, barX + barWidth, barY)
  if (layer === 'rssi') {
    gradient.addColorStop(0, 'rgb(239, 68, 68)')
    gradient.addColorStop(0.25, 'rgb(249, 115, 22)')
    gradient.addColorStop(0.5, 'rgb(251, 191, 36)')
    gradient.addColorStop(0.75, 'rgb(163, 230, 53)')
    gradient.addColorStop(1, 'rgb(34, 197, 94)')
  } else {
    gradient.addColorStop(0, 'rgb(239, 68, 68)')
    gradient.addColorStop(0.5, 'rgb(251, 191, 36)')
    gradient.addColorStop(1, 'rgb(34, 197, 94)')
  }
  context.fillStyle = gradient
  context.fillRect(barX, barY, barWidth, barHeight)

  const labels =
    layer === 'rssi'
      ? ['-90', '-70', '-50']
      : [
          bandwidth[0].toFixed(0),
          ((bandwidth[0] + bandwidth[1]) / 2).toFixed(0),
          bandwidth[1].toFixed(0),
        ]
  context.fillStyle = '#60718a'
  context.font = `400 ${10 * scale}px Consolas, monospace`
  context.textBaseline = 'top'
  const labelY = barY + barHeight + 4 * scale
  context.textAlign = 'left'
  context.fillText(labels[0], barX, labelY)
  context.textAlign = 'center'
  context.fillText(labels[1], barX + barWidth / 2, labelY)
  context.textAlign = 'right'
  context.fillText(labels[2], barX + barWidth, labelY)
  context.restore()
}

function drawExportScaleBar(
  context: CanvasRenderingContext2D,
  width: number,
  height: number,
  pxPerMeter: number,
  scale: number,
): void {
  if (!pxPerMeter || pxPerMeter <= 0) return
  const candidates = [1, 2, 5, 10, 20]
  const target = 90 * scale
  let meters = candidates.find((value) => pxPerMeter * value >= target) ?? 20
  if (pxPerMeter * meters > width * 0.4) {
    meters = [...candidates].reverse().find((value) => pxPerMeter * value <= width * 0.4) ?? 1
  }
  const barWidth = pxPerMeter * meters
  const margin = 16 * scale
  const boxX = margin
  const boxY = height - margin - 36 * scale
  const boxWidth = barWidth + 20 * scale
  const boxHeight = 36 * scale
  context.save()
  context.fillStyle = 'rgba(5, 10, 18, 0.74)'
  context.fillRect(boxX, boxY, boxWidth, boxHeight)
  context.strokeStyle = 'rgba(140, 190, 255, 0.38)'
  context.lineWidth = Math.max(1, scale)
  context.strokeRect(boxX, boxY, boxWidth, boxHeight)

  const x = boxX + 10 * scale
  const y = boxY + boxHeight - 10 * scale
  context.strokeStyle = 'rgba(255, 255, 255, 0.9)'
  context.lineWidth = Math.max(1.5, 2 * scale)
  context.beginPath()
  context.moveTo(x, y)
  context.lineTo(x + barWidth, y)
  context.moveTo(x, y - 5 * scale)
  context.lineTo(x, y + 5 * scale)
  context.moveTo(x + barWidth, y - 5 * scale)
  context.lineTo(x + barWidth, y + 5 * scale)
  context.stroke()
  context.fillStyle = 'rgba(255, 255, 255, 0.92)'
  context.font = `400 ${11 * scale}px "Microsoft YaHei UI", sans-serif`
  context.textAlign = 'left'
  context.textBaseline = 'bottom'
  context.fillText(`${meters} m`, x, y - 8 * scale)
  context.restore()
}

function roundedRectPath(
  context: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number,
): void {
  const r = Math.max(0, Math.min(radius, width / 2, height / 2))
  context.beginPath()
  context.moveTo(x + r, y)
  context.arcTo(x + width, y, x + width, y + height, r)
  context.arcTo(x + width, y + height, x, y + height, r)
  context.arcTo(x, y + height, x, y, r)
  context.arcTo(x, y, x + width, y, r)
  context.closePath()
}

/**
 * 在点位圆点右侧绘制带宽药丸标签（`↑328 ↓365 Mbps`）。
 * 右侧放不下时翻到圆点左侧，靠边时夹回画布内。
 */
function drawExportBandwidthLabel(
  context: CanvasRenderingContext2D,
  project: HeatmapProject,
  point: HeatmapPoint,
  px: number,
  py: number,
  radius: number,
  scale: number,
): void {
  const label = pointBandwidthLabel(point)
  if (!label) return
  const size = Math.max(9, Math.min(14, 10 * scale))
  const unitSize = Math.max(8, size * 0.82)
  const padX = Math.max(3, Math.min(5, 4 * scale))
  const padY = Math.max(2, Math.min(5, 3 * scale))
  const gap = radius + 6 * scale
  const margin = Math.max(1, 2 * scale)
  const unit = ' Mbps'
  const canvasWidth = project.image_width
  const canvasHeight = project.image_height

  context.save()
  context.textBaseline = 'middle'
  context.font = `600 ${size}px "Microsoft YaHei UI", sans-serif`
  const valueWidth = context.measureText(label).width
  context.font = `500 ${unitSize}px "Microsoft YaHei UI", sans-serif`
  const unitWidth = context.measureText(unit).width
  const boxWidth = valueWidth + unitWidth + padX * 2
  const boxHeight = size + padY * 2

  const fitsRight = px + gap + boxWidth + margin <= canvasWidth
  const boxX = clamp(
    fitsRight ? px + gap : px - gap - boxWidth,
    margin,
    Math.max(margin, canvasWidth - margin - boxWidth),
  )
  const boxY = clamp(
    py - boxHeight / 2,
    margin,
    Math.max(margin, canvasHeight - margin - boxHeight),
  )
  const centerY = boxY + boxHeight / 2

  roundedRectPath(context, boxX, boxY, boxWidth, boxHeight, Math.max(4, Math.min(6, 5 * scale)))
  context.fillStyle = 'rgba(6, 12, 20, 0.72)'
  context.fill()
  context.strokeStyle = 'rgba(180, 210, 245, 0.28)'
  context.lineWidth = Math.max(1, scale)
  context.stroke()

  context.fillStyle = '#ffffff'
  context.font = `600 ${size}px "Microsoft YaHei UI", sans-serif`
  if (fitsRight) {
    context.textAlign = 'left'
    const valueX = boxX + padX
    context.fillText(label, valueX, centerY)
    context.fillStyle = 'rgba(176, 196, 220, 0.92)'
    context.font = `500 ${unitSize}px "Microsoft YaHei UI", sans-serif`
    context.fillText(unit, valueX + valueWidth, centerY)
  } else {
    context.textAlign = 'right'
    const unitRight = boxX + boxWidth - padX
    context.fillStyle = 'rgba(176, 196, 220, 0.92)'
    context.font = `500 ${unitSize}px "Microsoft YaHei UI", sans-serif`
    context.fillText(unit, unitRight, centerY)
    context.fillStyle = '#ffffff'
    context.font = `600 ${size}px "Microsoft YaHei UI", sans-serif`
    context.fillText(label, unitRight - unitWidth, centerY)
  }
  context.restore()
}

function drawExportPoints(
  context: CanvasRenderingContext2D,
  project: HeatmapProject,
  scale: number,
): void {
  const radius = Math.max(5, 6 * scale)
  const labelSize = Math.max(10, 12 * scale)
  project.points.forEach((point, index) => {
    const px = point.x * project.image_width
    const py = point.y * project.image_height
    const [r, g, b] = rssiColor(point.rssi)
    context.save()
    context.beginPath()
    context.arc(px, py, radius, 0, Math.PI * 2)
    context.fillStyle = `rgb(${r}, ${g}, ${b})`
    context.fill()
    context.lineWidth = Math.max(1.5, 1.6 * scale)
    context.strokeStyle = 'rgba(5, 10, 18, 0.85)'
    context.stroke()
    context.font = `600 ${labelSize}px "Microsoft YaHei UI", sans-serif`
    context.textAlign = 'center'
    context.textBaseline = 'bottom'
    context.lineWidth = Math.max(2, 3 * scale)
    context.strokeStyle = 'rgba(4, 10, 18, 0.9)'
    context.strokeText(`${Math.round(point.rssi)}`, px, py - radius - 3 * scale)
    context.fillStyle = '#ffffff'
    context.fillText(`${Math.round(point.rssi)}`, px, py - radius - 3 * scale)
    context.font = `400 ${Math.max(8, 9 * scale)}px "Microsoft YaHei UI", sans-serif`
    context.textBaseline = 'top'
    context.strokeText(`#${index + 1}`, px, py + radius + 3 * scale)
    context.fillStyle = 'rgba(255, 255, 255, 0.82)'
    context.fillText(`#${index + 1}`, px, py + radius + 3 * scale)
    context.restore()
    drawExportBandwidthLabel(context, project, point, px, py, radius, scale)
  })
}

export interface HeatmapExportOptions {
  layer: HeatmapLayer
  image: HTMLImageElement
  bandwidth: [number, number]
  now?: Date
}

/** 按户型图原始分辨率合成带热力层、点位、图例和标尺的 PNG（data URL）。 */
export function renderHeatmapPng(
  project: HeatmapProject,
  options: HeatmapExportOptions,
): string {
  const { layer, image, bandwidth } = options
  const width = project.image_width
  const height = project.image_height
  if (width <= 0 || height <= 0) throw new Error(t('户型图尺寸无效，无法导出'))
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  const context = canvas.getContext('2d')
  if (!context) throw new Error(t('无法创建导出画布'))
  context.drawImage(image, 0, 0, width, height)
  const scale = Math.max(0.6, width / 900)

  if (layer !== 'none' && project.points.length > 0) {
    const rasterWidth = Math.min(1000, width)
    const rasterHeight = Math.max(1, Math.round((rasterWidth * height) / width))
    const rasterPoints = project.points
      .map((point) => ({ point, value: layerValue(point, layer) }))
      .filter((entry): entry is { point: HeatmapPoint; value: number } => entry.value != null)
      .map(({ point, value }) => ({
        x: point.x * rasterWidth,
        y: point.y * rasterHeight,
        value,
      }))
    if (rasterPoints.length > 0) {
      const radiusImagePx = project.px_per_meter
        ? project.px_per_meter * 3
        : Math.hypot(width, height) * 0.15
      const radiusRaster = Math.max(2, (radiusImagePx * rasterWidth) / Math.max(1, width))
      const color =
        layer === 'rssi'
          ? rssiColor
          : (value: number) => bandwidthColor(value, bandwidth[0], bandwidth[1])
      const raster = buildHeatmapRaster(
        rasterPoints,
        rasterWidth,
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
          context.drawImage(offscreen, 0, 0, width, height)
          context.restore()
        }
      }
    }
  }

  drawExportPoints(context, project, scale)
  if (project.px_per_meter) {
    drawExportScaleBar(context, width, height, project.px_per_meter, scale)
  }
  drawExportLegend(context, width, height, layer, bandwidth, scale)
  drawExportTitle(context, project, layer, scale, options.now ?? new Date())
  return canvas.toDataURL('image/png')
}

