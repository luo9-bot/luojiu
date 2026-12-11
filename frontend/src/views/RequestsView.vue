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
        <strong>谁在敲门</strong>
        <div class="header-actions">
          <span class="hint">同意 / 拒绝发给 NapCat，提交后约一秒刷新</span>
          <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
        </div>
      </div>

      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!items.length" class="empty">现在没有人申请加她，也没有人邀请她</div>
      <div v-else class="request-list">
        <div v-for="r in items" :key="r.id" class="request-item">
          <span class="request-kind" :class="r.kind">{{ kindLabel(r.kind) }}</span>
          <span class="request-who">QQ {{ r.user_id }}</span>
          <span class="request-group" v-if="r.group_id">群 {{ r.group_id }}</span>
          <span class="request-comment" :class="{ muted: !r.comment }">{{ r.comment || '没有附言' }}</span>
          <span class="request-time">{{ when(r.at) }}</span>
          <span v-if="r.state !== 'pending'" class="request-state" :class="r.state">{{ stateLabel(r.state) }}</span>
          <template v-else>
            <button class="btn btn-primary btn-sm" :disabled="busy" @click="decide(r, true)">同意</button>
            <button class="btn btn-danger btn-sm" :disabled="busy" @click="decide(r, false)">拒绝</button>
          </template>
        </div>
      </div>

      <p class="footer-hint">
        附言先剥掉 CQ 码、折叠空白、按字符截断，再过一遍防注入滤壳；没过的只留「申请…」这条事实。
        台账在 <code>data/plugin_ai_chat/requests.json</code>，保留最近 200 条，已处理的留一周。
      </p>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { api } from '../api.js'

const items = ref([])
const pending = ref(0)
const loading = ref(false)
const busy = ref(false)

const summary = computed(() => [
  { key: 'pending', label: '待处理', value: pending.value },
  { key: 'approved', label: '已同意', value: items.value.filter(r => r.state === 'approved').length },
  { key: 'rejected', label: '已拒绝', value: items.value.filter(r => r.state === 'rejected').length },
  { key: 'total', label: '台账条数', value: items.value.length },
])

function kindLabel(kind) {
  return { friend: '加好友', group_invite: '拉她进群', group_join: '进群申请' }[kind] || kind
}
function stateLabel(state) {
  return { approved: '已同意', rejected: '已拒绝' }[state] || state
}
function when(ts) {
  return ts ? new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false }) : '—'
}

async function load() {
  loading.value = true
  try {
    const data = await api('/api/requests')
    items.value = data.items || []
    pending.value = data.pending || 0
  } catch {
    items.value = []
    pending.value = 0
  }
  loading.value = false
}

async function decide(r, approve) {
  const verb = approve ? '同意' : '拒绝'
  if (!confirm(verb + ' QQ ' + r.user_id + ' 的' + kindLabel(r.kind) + '申请？')) return
  busy.value = true
  try {
    await api('/api/requests/' + r.id + (approve ? '/approve' : '/reject'), { method: 'POST' })
    setTimeout(load, 900)
  } catch (e) {
    alert(e.message || '提交失败')
  }
  busy.value = false
}

onMounted(() => { load(); window.addEventListener('refresh-all', load) })
onUnmounted(() => window.removeEventListener('refresh-all', load))
</script>

<style scoped>
.stat-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); gap: 12px; margin-bottom: 16px; }
.stat-value { font-size: 26px; font-weight: 700; color: var(--primary); }
.stat-label { font-size: 12px; color: var(--text-2); margin-top: 4px; }
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.header-actions { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.hint { font-size: 12px; color: var(--text-3); }
.request-list { display: flex; flex-direction: column; gap: 6px; }
.request-item { display: flex; align-items: center; gap: 10px; padding: 8px 12px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--surface); }
.request-kind { flex-shrink: 0; font-size: 11px; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--border); color: var(--text-2); }
.request-kind.friend { color: var(--info); border-color: var(--info); }
.request-kind.group_invite, .request-kind.group_join { color: var(--warning); border-color: var(--warning); }
.request-who { flex-shrink: 0; font-size: 12px; color: var(--text); font-variant-numeric: tabular-nums; }
.request-group { flex-shrink: 0; font-size: 11px; color: var(--text-3); }
.request-comment { flex: 1; font-size: 13px; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.request-comment.muted { color: var(--text-3); }
.request-time { flex-shrink: 0; font-size: 11px; color: var(--text-3); font-variant-numeric: tabular-nums; }
.request-state { flex-shrink: 0; font-size: 11px; color: var(--text-2); }
.request-state.approved { color: var(--primary); }
.request-state.rejected { color: var(--danger); }
.footer-hint { margin-top: 14px; font-size: 12px; color: var(--text-3); line-height: 1.7; }
.footer-hint code { font-size: 11px; padding: 0 4px; border-radius: 4px; background: var(--surface); }
.empty { text-align: center; padding: 24px; color: var(--text-3); }
@media (max-width: 720px) {
  .request-group, .request-time { display: none; }
}
</style>
