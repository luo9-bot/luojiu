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
        <h3>待发提醒</h3>
        <div class="header-actions">
          <input v-model="search" placeholder="搜索内容 / QQ 号 / 群号" class="glass-input" style="width:200px" />
          <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
          <button class="btn btn-danger btn-sm" :disabled="!pending.length || busy" @click="clearAll">清空未到点</button>
        </div>
      </div>

      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!filtered.length" class="empty">
        {{ pending.length ? '没有符合筛选的提醒' : '现在没有待发的提醒' }}
      </div>
      <div v-else class="reminder-list">
        <div v-for="r in filtered" :key="r.id" class="reminder-item">
          <span class="reminder-id">#{{ r.id }}</span>
          <span class="reminder-scope" :class="r.scope">{{ scopeLabel(r) }}</span>
          <span class="reminder-content">{{ r.content }}</span>
          <span class="reminder-repeat" v-if="r.repeat && r.repeat !== '一次'">{{ r.repeat }}</span>
          <span class="reminder-due">{{ when(r.due_at) }}</span>
          <button class="btn btn-ghost btn-sm" :disabled="busy" @click="remove(r)">删除</button>
        </div>
      </div>

      <p class="footer-hint">
        重复提醒触发后自动排下一次。删除只影响未到点的提醒；已经发出去的留在下面。
      </p>
    </div>

    <div class="card" v-if="recent.length">
      <div class="card-header"><h3>最近已发</h3></div>
      <div class="reminder-list">
        <div v-for="r in recent" :key="'f' + r.id" class="reminder-item fired">
          <span class="reminder-id">#{{ r.id }}</span>
          <span class="reminder-scope" :class="r.scope">{{ scopeLabel(r) }}</span>
          <span class="reminder-content">{{ r.content }}</span>
          <span class="reminder-due">{{ when(r.fired_at) }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { api } from '../api.js'

const pending = ref([])
const recent = ref([])
const loading = ref(false)
const busy = ref(false)
const search = ref('')

const repeated = computed(() => pending.value.filter(r => r.repeat && r.repeat !== '一次').length)
const summary = computed(() => [
  { key: 'pending', label: '未到点', value: pending.value.length },
  { key: 'once', label: '一次性', value: pending.value.length - repeated.value },
  { key: 'repeat', label: '重复', value: repeated.value },
  { key: 'fired', label: '最近已发', value: recent.value.length },
])

const filtered = computed(() => {
  const q = search.value.trim()
  if (!q) return pending.value
  return pending.value.filter(r =>
    String(r.content).includes(q) || String(r.target).includes(q) || String(r.id) === q)
})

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
    const d = await api('/api/reminders')
    pending.value = d.pending || []
    recent.value = d.recent || []
  } catch {
    pending.value = []
    recent.value = []
  }
  loading.value = false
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
  if (!confirm('清空全部 ' + pending.value.length + ' 条未到点的提醒？')) return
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
.card-header h3 { font-size: 15px; font-weight: 600; }
.header-actions { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.reminder-list { display: flex; flex-direction: column; gap: 6px; }
.reminder-item { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); }
.reminder-item.fired { opacity: .72; }
.reminder-id { flex-shrink: 0; width: 48px; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.reminder-scope { flex-shrink: 0; font-size: 11px; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--border); color: var(--text-2); }
.reminder-scope.group { color: var(--info); border-color: var(--info); }
.reminder-content { flex: 1; font-size: 13px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.reminder-repeat { flex-shrink: 0; font-size: 11px; color: var(--warning); }
.reminder-due { flex-shrink: 0; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.footer-hint { margin-top: 12px; font-size: 12px; color: var(--text-3); }
.empty { text-align: center; padding: 24px; color: var(--text-3); }
@media (max-width: 720px) {
  .reminder-id, .reminder-scope { display: none; }
}
</style>
