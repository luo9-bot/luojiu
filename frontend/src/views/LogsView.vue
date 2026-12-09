<template>
  <div>
    <div class="card">
      <div class="card-header">
        <h3>运行日志 <span class="badge">{{ filtered.length }} / {{ entries.length }} 行</span></h3>
        <div class="header-actions">
          <select v-model="file" class="glass-select" @change="load">
            <option value="">最新文件</option>
            <option v-for="f in files" :key="f.name" :value="f.name">{{ f.name }} · {{ size(f.size) }}</option>
          </select>
          <select v-model="level" class="glass-select">
            <option value="TRACE">全部级别</option>
            <option value="DEBUG">调试及以上</option>
            <option value="INFO">信息及以上</option>
            <option value="WARN">警告与错误</option>
            <option value="ERROR">仅错误</option>
          </select>
          <input v-model="keyword" class="glass-input" placeholder="搜索关键词 / 模块 / QQ号" style="width:180px" />
          <button class="btn btn-ghost btn-sm" @click="autoRefresh = !autoRefresh">{{ autoRefresh ? '⏸ 暂停' : '▶ 自动刷新' }}</button>
          <button class="btn btn-ghost btn-sm" @click="load">刷新</button>
          <button class="btn btn-ghost btn-sm" @click="copyVisible" title="复制当前筛选出的日志">📋 复制</button>
          <button class="btn btn-ghost btn-sm" @click="downloadLog" title="把当前筛选结果存成 .txt">⬇ 导出</button>
        </div>
      </div>

      <div class="log-meta">
        <span v-if="error" class="meta-error">读取失败：{{ error }}</span>
        <span v-else-if="!enabled" class="meta-warn">配置里 log.enabled = false：不再写新日志，历史文件仍可查看</span>
        <span v-else>日志级别 <b>{{ cfgLevel || '-' }}</b> · 日志保留 <b>{{ retentionLabel }}</b> · 目录 <code>{{ dir || '-' }}</code></span>
        <span class="muted">
          {{ file || '暂无文件' }}
          <template v-if="hasMore">（末尾 512 KB，更早的内容请用「导出」或直接看文件）</template>
        </span>
      </div>

      <div class="sources" v-if="problemSources.length">
        <span class="sources-label">问题来源</span>
        <button v-for="s in problemSources" :key="s.target" class="chip" :class="{ active: keyword === s.target }" @click="keyword = s.target">
          {{ shortTarget(s.target) }} <b>{{ s.count }}</b>
        </button>
        <button v-if="keyword" class="chip chip-clear" @click="keyword = ''">清除筛选</button>
      </div>

      <div v-if="filtered.length" class="log-body">
        <div v-for="(e, i) in filtered" :key="i" class="log-line" :class="'lv-' + e.level">
          <span class="ts">{{ e.ts.slice(11) }}</span>
          <span class="lv">{{ e.level }}</span>
          <span class="src" :title="e.target || ''">{{ shortTarget(e.target) }}</span>
          <span class="msg">{{ e.message }}</span>
        </div>
      </div>
      <div v-else class="empty">{{ emptyText }}</div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, nextTick, onMounted, onUnmounted } from 'vue'
import { api } from '../api.js'

const RANK = { TRACE: 0, DEBUG: 1, INFO: 2, WARN: 3, ERROR: 4 }
const entries = ref([])
const files = ref([])
const file = ref('')
const level = ref('INFO')
const keyword = ref('')
const autoRefresh = ref(false)
const enabled = ref(true)
const cfgLevel = ref('')
const dir = ref('')
const retentionDays = ref(null)
const hasMore = ref(false)
const error = ref('')
let timer = null

const minRank = computed(() => RANK[level.value] ?? 0)

const retentionLabel = computed(() => {
  if (retentionDays.value === 0) return '全部'
  if (retentionDays.value == null) return '-'
  return retentionDays.value + ' 天'
})

const filtered = computed(() => {
  const kw = keyword.value.trim().toLowerCase()
  return entries.value.filter(e => {
    if ((RANK[e.level] ?? 0) < minRank.value) return false
    if (!kw) return true
    return (e.message + ' ' + (e.target || '')).toLowerCase().includes(kw)
  })
})

const problemSources = computed(() => {
  const counts = new Map()
  for (const e of entries.value) {
    if (e.level !== 'ERROR' && e.level !== 'WARN') continue
    const key = e.target || '（无模块）'
    counts.set(key, (counts.get(key) || 0) + 1)
  }
  return [...counts.entries()]
    .map(([target, count]) => ({ target, count }))
    .sort((a, b) => b.count - a.count)
    .slice(0, 6)
})

const emptyText = computed(() => {
  if (error.value) return '日志读取失败'
  if (!entries.value.length) return files.value.length ? '这个文件还没有内容' : '还没有日志文件（首次启动后生成）'
  return '没有匹配当前级别与关键词的日志'
})

function shortTarget(t) {
  if (!t) return '—'
  return t.startsWith('plugin_ai_chat::') ? t.slice(16) : t
}

function size(bytes) {
  if (!bytes) return '0 B'
  return bytes >= 1048576 ? (bytes / 1048576).toFixed(1) + ' MB' : Math.ceil(bytes / 1024) + ' KB'
}

function renderedText() {
  return filtered.value
    .map(e => `[${e.ts}] ${e.level} ${e.target || ''}: ${e.message}`)
    .join('\n')
}

async function copyVisible() {
  try {
    await navigator.clipboard.writeText(renderedText())
  } catch {
    // 非 https / 无剪贴板权限时退化为导出
    downloadLog()
  }
}

function downloadLog() {
  const blob = new Blob([renderedText()], { type: 'text/plain;charset=utf-8' })
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = (file.value || 'ai_chat.log') + '.txt'
  link.click()
  URL.revokeObjectURL(url)
}

function scrollToBottom() {
  const body = document.querySelector('.log-body')
  if (body) body.scrollTop = body.scrollHeight
}

async function load() {
  try {
    const q = file.value ? '?file=' + encodeURIComponent(file.value) : ''
    const d = await api('/api/logs' + q)
    entries.value = d.entries || []
    files.value = d.files || []
    enabled.value = d.enabled !== false
    cfgLevel.value = d.level || ''
    dir.value = d.dir || ''
    retentionDays.value = d.retention_days ?? null
    hasMore.value = !!(d.has_more ?? d.truncated)
    error.value = ''
    await nextTick()
    // 后端按时间正序返回：跟到底部才是最新一条，和 tail -f 一致
    if (autoRefresh.value) scrollToBottom()
  } catch (e) {
    error.value = e.message
  }
}

onMounted(() => {
  load()
  timer = setInterval(() => { if (autoRefresh.value) load() }, 3000)
  window.addEventListener('refresh-all', load)
})
onUnmounted(() => {
  clearInterval(timer)
  window.removeEventListener('refresh-all', load)
})
</script>

<style scoped>
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.card-header h3 { font-size: 15px; font-weight: 600; }
.header-actions { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
.badge { font-size: 10px; font-weight: 500; padding: 2px 8px; border-radius: 20px; background: var(--primary-glow); color: var(--primary); }
.glass-input, .glass-select { padding: 6px 10px; border-radius: var(--radius-xs); border: 1px solid var(--border); background: var(--surface); color: var(--text); font-size: 12px; outline: none; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; transition: var(--transition); }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
.log-meta { display: flex; flex-wrap: wrap; gap: 10px; font-size: 12px; color: var(--text-2); margin-bottom: 10px; }
.log-meta code { background: var(--surface); padding: 1px 6px; border-radius: 4px; }
.muted { color: var(--text-3); }
.meta-warn { color: var(--warning); }
.meta-error { color: var(--danger); font-weight: 600; }
.sources { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin-bottom: 10px; }
.sources-label { font-size: 11px; color: var(--text-3); text-transform: uppercase; letter-spacing: .4px; }
.chip { font-size: 11px; padding: 3px 9px; border-radius: 20px; border: 1px solid var(--border); background: var(--surface); color: var(--text-2); cursor: pointer; font-family: monospace; }
.chip b { color: var(--danger); margin-left: 2px; }
.chip.active { border-color: var(--danger); color: var(--danger); }
.chip-clear { font-family: inherit; }
.log-body { max-height: 64vh; overflow-y: auto; border: 1px solid var(--border); border-radius: var(--radius-xs); background: var(--surface); }
.log-line { display: grid; grid-template-columns: 64px 52px minmax(90px, 190px) 1fr; gap: 10px; padding: 2px 10px; border-bottom: 1px solid var(--border); font-family: monospace; font-size: 12px; line-height: 1.55; }
.log-line:last-child { border-bottom: none; }
.log-line:hover { background: var(--surface-hover); }
.ts { color: var(--text-3); }
.lv { font-weight: 600; }
.lv-INFO .lv { color: var(--info); }
.lv-DEBUG .lv, .lv-TRACE .lv { color: var(--text-3); }
.lv-WARN { background: var(--warning-subtle); }
.lv-WARN .lv { color: var(--warning); }
.lv-ERROR { background: var(--danger-subtle); }
.lv-ERROR .lv { color: var(--danger); }
.src { color: var(--accent); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.msg { white-space: pre-wrap; word-break: break-word; color: var(--text); }
.empty { text-align: center; padding: 40px; color: var(--text-3); }
</style>
