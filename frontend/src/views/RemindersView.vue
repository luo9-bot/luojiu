<template>
  <div>
    <div class="stat-grid">
      <div class="card" v-for="s in summary" :key="s.key">
        <div class="stat-value">{{ s.value }}</div>
        <div class="stat-label">{{ s.label }}</div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <div class="tabs">
          <button class="tab" :class="{ active: kind === 'pending' }" @click="switchKind('pending')">
            待发 <span class="tab-num">{{ counts.pending }}</span>
          </button>
          <button class="tab" :class="{ active: kind === 'fired' }" @click="switchKind('fired')">
            已发 <span class="tab-num">{{ counts.fired }}</span>
          </button>
        </div>
        <div class="header-actions">
          <input v-model="search" placeholder="搜索内容 / QQ 号 / 群号，回车" class="glass-input"
                 style="width:220px" @keydown.enter="applySearch" />
          <button class="btn btn-ghost btn-sm" @click="applySearch">搜索</button>
          <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
          <button v-if="kind === 'pending'" class="btn btn-danger btn-sm"
                  :disabled="!counts.pending || busy" @click="clearAll">清空未到点</button>
        </div>
      </div>

      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!items.length" class="empty">
        {{ search ? '没有匹配的提醒' : (kind === 'pending' ? '现在没有待发的提醒' : '还没有发出过提醒') }}
      </div>
      <div v-else class="reminder-list">
        <div v-for="r in items" :key="r.id" class="reminder-item">
          <span class="reminder-id">#{{ r.id }}</span>
          <span class="reminder-scope" :class="r.scope">{{ scopeLabel(r) }}</span>
          <span class="reminder-content">{{ r.content }}</span>
          <span class="reminder-repeat" v-if="r.repeat && r.repeat !== '一次'">{{ r.repeat }}</span>
          <span class="reminder-due">{{ kind === 'pending' ? when(r.due_at) : when(r.fired_at) }}</span>
          <button v-if="kind === 'pending'" class="btn btn-ghost btn-sm" :disabled="busy" @click="remove(r)">删除</button>
        </div>
      </div>

      <div class="pager">
        <span class="pager-info">共 {{ total }} 条 · 第 {{ page }} / {{ pages }} 页</span>
        <select v-model.number="limit" class="glass-select" @change="resetAndLoad">
          <option :value="20">20 / 页</option>
          <option :value="50">50 / 页</option>
          <option :value="100">100 / 页</option>
        </select>
        <button class="btn btn-ghost btn-sm" :disabled="offset === 0" @click="go(offset - limit)">上一页</button>
        <button class="btn btn-ghost btn-sm" :disabled="offset + limit >= total" @click="go(offset + limit)">下一页</button>
      </div>

      <p class="footer-hint">
        提醒存在状态库（<code>state.db</code>）里，插件重启后照常投递：停运期间错过的会在恢复后补发，
        迟到超过一小时的会注明原定时刻。数据按服务端分页，搜索也在服务端完成。
      </p>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { api } from '../api.js'

const kind = ref('pending')
const offset = ref(0)
const limit = ref(20)
const total = ref(0)
const counts = ref({ pending: 0, fired: 0 })
const items = ref([])
const loading = ref(false)
const busy = ref(false)
const search = ref('')
const applied = ref('')

const pages = computed(() => Math.max(1, Math.ceil(total.value / limit.value)))
const page = computed(() => Math.floor(offset.value / limit.value) + 1)
const summary = computed(() => [
  { key: 'pending', label: '未到点', value: counts.value.pending || 0 },
  { key: 'fired', label: '已发出', value: counts.value.fired || 0 },
  { key: 'pageTotal', label: '当前筛选', value: total.value },
  { key: 'size', label: '每页', value: limit.value },
])

function scopeLabel(r) {
  return (r.scope === 'group' ? '群 ' : '私聊 ') + r.target
}
function when(ts) {
  if (!ts) return '—'
  return new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false })
}
async function load() {
  loading.value = true
  try {
    const q = applied.value ? '&q=' + encodeURIComponent(applied.value) : ''
    const d = await api('/api/reminders?kind=' + kind.value + '&offset=' + offset.value + '&limit=' + limit.value + q)
    items.value = d.items || []
    total.value = d.total || 0
    counts.value = d.counts || { pending: 0, fired: 0 }
  } catch {
    items.value = []
    total.value = 0
  }
  loading.value = false
}
function switchKind(next) {
  if (kind.value === next) return
  kind.value = next
  offset.value = 0
  load()
}
function applySearch() {
  applied.value = search.value.trim()
  offset.value = 0
  load()
}
function resetAndLoad() {
  offset.value = 0
  load()
}
function go(next) {
  offset.value = Math.max(0, next)
  load()
}
async function remove(r) {
  if (!confirm('删除提醒 #' + r.id + '「' + r.content + '」？')) return
  busy.value = true
  try {
    await api('/api/reminders/' + r.id, { method: 'DELETE' })
    await load()
  } catch {}
  busy.value = false
}
async function clearAll() {
  if (!confirm('清空全部 ' + counts.value.pending + ' 条未到点的提醒？')) return
  busy.value = true
  try {
    await api('/api/reminders', { method: 'DELETE' })
    await load()
  } catch {}
  busy.value = false
}
onMounted(() => { load(); window.addEventListener('refresh-all', load) })
</script>

<style scoped>
.stat-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); gap: 12px; margin-bottom: 16px; }
.stat-value { font-size: 26px; font-weight: 700; color: var(--primary); }
.stat-label { font-size: 12px; color: var(--text-2); margin-top: 4px; }
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.header-actions { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.tabs { display: flex; gap: 4px; }
.tab { background: transparent; border: 1px solid var(--border); color: var(--text-2); border-radius: var(--radius-sm); padding: 4px 12px; font-size: 13px; cursor: pointer; }
.tab.active { color: var(--text); border-color: var(--primary); }
.tab-num { font-size: 11px; color: var(--text-3); margin-left: 4px; font-variant-numeric: tabular-nums; }
.reminder-list { display: flex; flex-direction: column; gap: 6px; }
.reminder-item { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); }
.reminder-id { flex-shrink: 0; width: 48px; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.reminder-scope { flex-shrink: 0; font-size: 11px; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--border); color: var(--text-2); }
.reminder-scope.group { color: var(--info); border-color: var(--info); }
.reminder-content { flex: 1; font-size: 13px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.reminder-repeat { flex-shrink: 0; font-size: 11px; color: var(--warning); }
.reminder-due { flex-shrink: 0; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.pager { display: flex; align-items: center; justify-content: flex-end; gap: 10px; margin-top: 14px; flex-wrap: wrap; }
.pager-info { margin-right: auto; font-size: 12px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.footer-hint { margin-top: 14px; font-size: 12px; color: var(--text-3); line-height: 1.7; }
.footer-hint code { font-size: 11px; padding: 0 4px; border-radius: 4px; background: var(--surface); }
.empty { text-align: center; padding: 24px; color: var(--text-3); }
@media (max-width: 720px) {
  .reminder-id, .reminder-scope { display: none; }
}
</style>
