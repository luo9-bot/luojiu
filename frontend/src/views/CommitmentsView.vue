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
        <h3>她答应过的事</h3>
        <div class="header-actions">
          <select v-model="filter" class="glass-select">
            <option value="open">未了结</option>
            <option value="waiting">等对方回应</option>
            <option value="finished">已了结</option>
            <option value="all">全部</option>
          </select>
          <input v-model="search" placeholder="搜索事项或 QQ 号" class="glass-input" style="width:180px" />
          <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
        </div>
      </div>

      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!filtered.length" class="empty">
        {{ tasks.length ? '没有符合筛选的承诺' : '她还没有答应过什么' }}
      </div>
      <div v-else class="commit-list">
        <div v-for="t in filtered" :key="t.id" class="commit-item" :class="{ overdue: t.overdue }">
          <div class="commit-head" @click="toggle(t.id)">
            <span class="commit-title">{{ t.title }}</span>
            <span class="commit-status" :class="t.status">{{ t.status_label }}</span>
            <span class="commit-meta">{{ who(t) }}</span>
            <span class="commit-meta">{{ due(t.review_at) }}</span>
            <span class="commit-toggle">{{ expanded.has(t.id) ? '−' : '+' }}</span>
          </div>
          <div v-if="expanded.has(t.id)" class="commit-body">
            <div v-if="t.overdue" class="overdue-hint">等太久了：她下次见到 {{ who(t) }} 时会先问一句。</div>
            <div v-if="!t.progress.length" class="progress-line muted">还没有进展</div>
            <div v-for="(line, i) in t.progress" :key="i" class="progress-line">{{ line }}</div>
          </div>
        </div>
      </div>

      <p class="footer-hint">
        未了结的承诺会随对话进入她的提示词（最多 3 条）。这里只读：做没做完由她自己决定。
      </p>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { api } from '../api.js'

const OPEN_STATES = ['pending', 'in_progress', 'waiting_for_person', 'snoozed']

const tasks = ref([])
const counts = ref({})
const loading = ref(false)
const filter = ref('open')
const search = ref('')
const expanded = ref(new Set())

const openCount = computed(() => tasks.value.filter(t => OPEN_STATES.includes(t.status)).length)

const summary = computed(() => [
  { key: 'open', label: '未了结', value: openCount.value },
  { key: 'waiting', label: '等对方回应', value: counts.value.waiting_for_person || 0 },
  { key: 'done', label: '已完成', value: counts.value.completed || 0 },
  { key: 'dropped', label: '已放下', value: counts.value.abandoned || 0 },
])

const filtered = computed(() => {
  const q = search.value.trim()
  return tasks.value.filter(t => {
    const isOpen = OPEN_STATES.includes(t.status)
    if (filter.value === 'open' && !isOpen) return false
    if (filter.value === 'waiting' && t.status !== 'waiting_for_person') return false
    if (filter.value === 'finished' && isOpen) return false
    if (!q) return true
    return t.title.includes(q) || String(t.user).includes(q) || String(t.group).includes(q)
  })
})

function who(t) {
  if (t.user) return 'QQ ' + t.user
  if (t.group) return '群 ' + t.group
  return '她自己的事'
}

function due(ts) {
  if (!ts) return '—'
  const diff = ts - Math.floor(Date.now() / 1000)
  const abs = Math.abs(diff)
  if (abs < 60) return diff >= 0 ? '马上' : '刚刚'
  const suffix = diff >= 0 ? '后' : '前'
  if (abs < 3600) return Math.round(abs / 60) + ' 分钟' + suffix
  if (abs < 86400) return Math.round(abs / 3600) + ' 小时' + suffix
  return Math.round(abs / 86400) + ' 天' + suffix
}

function toggle(id) {
  const next = new Set(expanded.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  expanded.value = next
}

async function load() {
  loading.value = true
  try {
    const d = await api('/api/commitments')
    tasks.value = d.tasks || []
    counts.value = d.counts || {}
  } catch {
    tasks.value = []
    counts.value = {}
  }
  loading.value = false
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
.commit-list { display: flex; flex-direction: column; gap: 8px; }
.commit-item { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); }
.commit-item.overdue { border-color: var(--warning); }
.commit-head { display: flex; align-items: center; gap: 10px; padding: 10px 12px; cursor: pointer; }
.commit-title { flex: 1; font-size: 13px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.commit-status { flex-shrink: 0; padding: 1px 8px; border-radius: 999px; font-size: 11px; border: 1px solid var(--border); color: var(--text-2); }
.commit-status.waiting_for_person { color: var(--warning); border-color: var(--warning); }
.commit-status.completed { color: var(--success); border-color: var(--success); }
.commit-status.abandoned { color: var(--text-3); }
.commit-meta { flex-shrink: 0; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.commit-toggle { flex-shrink: 0; width: 16px; text-align: center; color: var(--text-3); }
.commit-body { padding: 0 12px 10px; display: flex; flex-direction: column; gap: 4px; }
.overdue-hint { font-size: 12px; color: var(--warning); }
.progress-line { font-size: 12px; color: var(--text-2); }
.progress-line.muted { color: var(--text-3); }
.footer-hint { margin-top: 12px; font-size: 12px; color: var(--text-3); }
.empty { text-align: center; padding: 24px; color: var(--text-3); }
@media (max-width: 720px) {
  .commit-meta { display: none; }
}
</style>
