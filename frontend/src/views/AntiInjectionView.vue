<template>
  <div>
    <div class="card">
      <div class="card-header">
        <h3>防注入系统</h3>
        <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
      </div>
      <div v-if="errorMsg" class="error-line">{{ errorMsg }}</div>
      <div v-if="!users.length" class="empty">暂无用户风险数据</div>
      <div v-else class="table-wrap">
        <table>
          <thead><tr><th>用户 ID</th><th>状态</th><th>信誉评分</th><th>违规次数</th><th>识图</th><th>回复惩罚</th><th>操作</th></tr></thead>
          <tbody>
            <tr v-for="u in users" :key="u.user_id">
              <td class="mono">{{ u.user_id }}</td>
              <td>
                <span v-if="u.exempt" class="badge badge-safe">豁免自动限制</span>
                <template v-else>
                  <span v-if="u.banned" class="badge badge-danger">自动封禁</span>
                  <span v-if="u.silent_banned" class="badge badge-danger">静默封禁</span>
                  <span v-if="!u.banned && !u.silent_banned" class="badge badge-safe">正常</span>
                </template>
              </td>
              <td>
                <div class="score-cell">
                  <div class="bar-wrap" style="width:80px"><div class="bar" :style="{ width: Math.min((u.combined_reputation || 0) * 100, 100) + '%', background: u.combined_reputation > 0.6 ? 'var(--success)' : u.combined_reputation > 0.3 ? 'var(--warning)' : 'var(--danger)' }"></div></div>
                  <span class="mono">{{ fmtScore(u.combined_reputation) }}</span>
                </div>
              </td>
              <td class="mono">{{ u.violation_count || 0 }}<span class="muted"> / 高严重度 {{ u.high_severity_count || 0 }}</span></td>
              <td><span class="badge" :class="u.vision_disabled ? 'badge-warn' : 'badge-safe'">{{ u.vision_disabled ? '禁用' : '正常' }}</span></td>
              <td class="mono">{{ u.penalty_multiplier ? (u.penalty_multiplier).toFixed(2) + 'x' : '-' }}</td>
              <td class="actions">
                <button class="btn btn-ghost btn-xs" @click="unban(u.user_id)" v-if="u.banned || u.silent_banned">解除限制</button>
                <button class="btn btn-ghost btn-xs" @click="unbanVision(u.user_id)" v-if="u.vision_disabled">恢复识图</button>
                <button class="btn btn-ghost btn-xs" @click="resetRep(u.user_id)">重置信誉</button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, onMounted } from 'vue'
import { api } from '../api.js'

const users = ref([])
const errorMsg = ref('')

function fmtScore(value) {
  return typeof value === 'number' ? value.toFixed(2) : '—'
}

async function load() {
  errorMsg.value = ''
  try {
    const data = await api('/api/anti-injection/users')
    users.value = (data.users || []).sort((a, b) => a.user_id - b.user_id)
  } catch (error) {
    errorMsg.value = error.message || '读取用户风险状态失败'
  }
}
async function runAction(uid, action) {
  errorMsg.value = ''
  try {
    await api('/api/anti-injection/' + uid + '/' + action, { method: 'POST' })
    await load()
  } catch (error) {
    errorMsg.value = error.message || '操作失败'
  }
}
function unban(uid) { return runAction(uid, 'unban') }
function unbanVision(uid) { return runAction(uid, 'enable-vision') }
function resetRep(uid) { return runAction(uid, 'reset-reputation') }

onMounted(() => { load(); window.addEventListener('refresh-all', load) })
</script>

<style scoped>
.card-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 16px; }
.card-header h3 { font-size: 15px; font-weight: 600; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
.btn-xs { padding: 3px 8px; font-size: 11px; }
.empty { text-align: center; padding: 32px; color: var(--text-3); }
.table-wrap { overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 13px; }
th { text-align: left; padding: 8px 12px; font-weight: 600; font-size: 11px; color: var(--text-3); text-transform: uppercase; border-bottom: 1px solid var(--border); }
td { padding: 8px 12px; border-bottom: 1px solid var(--border); }
tr:hover td { background: var(--surface-hover); }
.mono { font-family: monospace; font-size: 12px; color: var(--text-2); }
.bar-wrap { height: 6px; background: var(--surface); border-radius: 3px; overflow: hidden; }
.bar { height: 100%; border-radius: 3px; transition: width 0.5s ease; }
.actions { display: flex; gap: 4px; }
.badge { font-size: 10px; font-weight: 500; padding: 2px 8px; border-radius: 4px; }
.badge-danger { background: rgba(239,68,68,0.15); color: var(--danger); }
.badge-safe { background: rgba(52,211,153,0.15); color: var(--success); }
.badge-warn { background: rgba(251,191,36,0.15); color: var(--warning); }
.badge + .badge { margin-left: 4px; }
.error-line { margin-bottom: 10px; color: var(--danger); font-size: 12px; }
.score-cell { display: flex; align-items: center; gap: 8px; }
.muted { color: var(--text-3); font-size: 11px; }
</style>