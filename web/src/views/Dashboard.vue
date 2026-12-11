<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import * as echarts from 'echarts'

type Disk = { mount: string; filesystem: string; total_bytes: number; used_bytes: number; available_bytes: number; used_percent: number; inode_total: number; inode_used: number; inode_used_percent: number }
type Metrics = { timestamp: string; hostname: string; kernel: string; uptime_seconds: number; load: number[]; cpu_percent: number; memory_total: number; memory_used: number; psi_cpu: number; psi_memory: number; psi_io: number; disks: Disk[]; networks: { name: string; rx_bytes: number; tx_bytes: number }[]; disk_read_bytes: number; disk_write_bytes: number }
const m = ref<Metrics | null>(null), history = ref<Metrics[]>([]), chartEl = ref<HTMLElement>(), error = ref('')
let chart: echarts.ECharts | undefined, timer: number | undefined, stream: EventSource | undefined
const pct = (n: number) => `${(n || 0).toFixed(1)}%`
const bytes = (n: number) => { if (!n) return '0 B'; const i = Math.min(Math.floor(Math.log(n) / Math.log(1024)), 4); return `${(n / 1024 ** i).toFixed(i ? 1 : 0)} ${['B', 'KB', 'MB', 'GB', 'TB'][i]}` }
const uptime = computed(() => { const s = m.value?.uptime_seconds || 0; return `${Math.floor(s / 86400)}天 ${Math.floor(s % 86400 / 3600)}小时` })
function render() {
  if (!chartEl.value || !history.value.length) return
  chart ??= echarts.init(chartEl.value)
  chart.setOption({ tooltip: { trigger: 'axis' }, grid: { left: 35, right: 15, top: 14, bottom: 24 }, xAxis: { type: 'category', boundaryGap: false, data: history.value.map(x => new Date(x.timestamp).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })), axisLabel: { color: '#929dab', fontSize: 9 }, axisLine: { lineStyle: { color: '#e9edf2' } } }, yAxis: { type: 'value', max: 100, axisLabel: { formatter: '{value}%', color: '#929dab', fontSize: 9 }, splitLine: { lineStyle: { color: '#f0f2f5' } } }, series: [{ name: 'CPU', type: 'line', smooth: true, symbol: 'none', data: history.value.map(x => x.cpu_percent), lineStyle: { color: '#4c7cf0', width: 2 }, areaStyle: { color: 'rgba(76,124,240,.08)' } }, { name: '内存', type: 'line', smooth: true, symbol: 'none', data: history.value.map(x => x.memory_total ? x.memory_used / x.memory_total * 100 : 0), lineStyle: { color: '#27b58a', width: 2 } }] })
}
async function refresh() {
  try {
    const [current, past] = await Promise.all([fetch('/api/metrics/current'), fetch('/api/metrics/history')])
    if (!current.ok || !past.ok) throw Error()
    m.value = await current.json(); history.value = await past.json(); error.value = ''; render()
  } catch { error.value = '无法连接监控服务，请启动 Rust 服务' }
}
function receive(event: MessageEvent) {
  try {
    const sample = JSON.parse(event.data) as Metrics
    m.value = sample; error.value = ''
    if (!history.value.length || history.value[history.value.length - 1].timestamp !== sample.timestamp) history.value = [...history.value, sample].slice(-120)
    render()
  } catch { /* Ignore malformed SSE events. */ }
}
function resize() { chart?.resize() }
onMounted(() => { refresh(); stream = new EventSource('/api/metrics/stream'); stream.addEventListener('metrics', receive as EventListener); timer = window.setInterval(refresh, 60000); window.addEventListener('resize', resize) })
onUnmounted(() => { clearInterval(timer); stream?.close(); chart?.dispose(); window.removeEventListener('resize', resize) })
</script>

<template>
  <div v-if="error" class="card muted">{{ error }}</div>
  <template v-else-if="m">
    <div class="grid stats">
      <div class="card"><div class="stat-label">CPU 使用率</div><div class="stat-value">{{ pct(m.cpu_percent) }}</div><div class="stat-foot">系统负载 {{ m.load.map(x => x.toFixed(2)).join(' / ') }}</div></div>
      <div class="card"><div class="stat-label">内存使用</div><div class="stat-value">{{ pct(m.memory_total ? m.memory_used / m.memory_total * 100 : 0) }}</div><div class="stat-foot">{{ bytes(m.memory_used) }} / {{ bytes(m.memory_total) }}</div></div>
      <div class="card"><div class="stat-label">磁盘 IO 读速率</div><div class="stat-value">{{ bytes(m.disk_read_bytes) }}<small class="unit">/s</small></div><div class="stat-foot">实时读取速率</div></div>
      <div class="card"><div class="stat-label">磁盘 IO 写速率</div><div class="stat-value">{{ bytes(m.disk_write_bytes) }}<small class="unit">/s</small></div><div class="stat-foot">实时写入速率</div></div>
      <div class="card"><div class="stat-label">PSI CPU / 内存 / IO</div><div class="stat-value psi-value">{{ pct(m.psi_cpu) }} / {{ pct(m.psi_memory) }} / {{ pct(m.psi_io) }}</div><div class="stat-foot">最近 10 秒压力占比</div></div>
      <div class="card"><div class="stat-label">文件系统</div><div class="stat-value">{{ m.disks.length }}</div><div class="stat-foot">已挂载本地磁盘</div></div>
      <div class="card"><div class="stat-label">系统运行时间</div><div class="stat-value" style="font-size:20px">{{ uptime }}</div><div class="stat-foot">{{ m.hostname }} · Linux {{ m.kernel }}</div></div>
    </div>
    <div class="grid content-grid section">
      <section class="card chart-card"><h3 class="section-title">资源使用趋势 · 实时</h3><div ref="chartEl" class="chart"></div></section>
      <section class="card"><h3 class="section-title">磁盘使用情况</h3><div v-for="d in m.disks" :key="d.mount" class="disk-row disk-detail"><span class="disk-name">{{ d.mount }}</span><div class="bar"><i :style="{ width: `${Math.min(d.used_percent, 100)}%`, background: d.used_percent >= 90 ? '#e76c63' : d.used_percent >= 80 ? '#e9a33e' : '' }"></i></div><span class="disk-percent">{{ pct(d.used_percent) }}</span><div class="inode-line">Inode {{ pct(d.inode_used_percent) }} <span>({{ d.inode_used }} / {{ d.inode_total }})</span></div></div><div v-if="!m.disks.length" class="event-empty">暂无磁盘数据</div></section>
    </div>
    <section class="card section"><h3 class="section-title">网络接口累计流量</h3><table class="table"><thead><tr><th>接口</th><th>接收累计</th><th>发送累计</th></tr></thead><tbody><tr v-for="n in m.networks" :key="n.name"><td class="mono">{{ n.name }}</td><td>{{ bytes(n.rx_bytes) }}</td><td>{{ bytes(n.tx_bytes) }}</td></tr></tbody></table></section>
  </template>
</template>
