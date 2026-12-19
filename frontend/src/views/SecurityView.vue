<template>
  <div>
    <div class="card restriction-card">
      <div class="head-row">
        <h3>自动限制用户 <span class="count-chip" v-if="restricted.length">{{ restricted.length }}</span></h3>
        <button class="btn-refresh" @click="load" :disabled="loading">↻ 刷新</button>
      </div>
      <div v-if="actionError" class="error-line">{{ actionError }}</div>
      <div v-if="!restricted.length" class="empty">当前没有被自动限制的用户</div>
      <div v-else class="table-wrap">
        <table class="table">
          <thead>
            <tr>
              <th>用户</th>
              <th>状态</th>
              <th>信誉</th>
              <th>违规</th>
              <th>最近违规</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="u in restricted" :key="u.user_id">
              <td class="cell-user">
                <span class="user-id">{{ u.user_id }}</span>
                <span v-if="u.display_name" class="user-name">{{ u.display_name }}</span>
              </td>
              <td>
                <span v-if="u.banned" class="status-chip danger">自动封禁</span>
                <span v-if="u.silent_banned" class="status-chip danger">静默封禁</span>
                <span v-if="u.vision_disabled" class="status-chip warn">识图禁用</span>
              </td>
              <td class="mono">{{ fmtScore(u.combined_reputation) }}</td>
              <td class="mono">{{ u.violation_count }} <span class="muted">/ 高严重度 {{ u.high_severity_count }}</span></td>
              <td class="cell-time">{{ fmtAbs(u.last_violation) }}</td>
              <td>
                <button class="btn-release" :disabled="releasing.has(u.user_id)" @click="release(u.user_id)">
                  {{ releasing.has(u.user_id) ? '解除中…' : '解除限制' }}
                </button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <div class="card">
      <div class="head-row">
        <h3>审计事件 <span class="count-chip" v-if="events.length">{{ events.length }}</span></h3>
        <div class="summary" v-if="blacklistCount">
          <span class="alert-chip">零容忍拉黑 {{ blacklistCount }}</span>
        </div>
      </div>

      <div v-if="events.length" class="table-wrap">
        <table class="table">
          <thead>
            <tr>
              <th>时间</th>
              <th>用户</th>
              <th>滤壳</th>
              <th>处置</th>
              <th>详情</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="(e, i) in events" :key="i" :class="{ 'row-blacklist': e.action === 'zero_tolerance_blacklist' }">
              <td class="cell-time">{{ fmtAbs(e.time) }}</td>
              <td class="cell-user">{{ e.user_id ?? '—' }}</td>
              <td><span class="gate-chip">{{ gateLabel(e.gate) }}</span></td>
              <td>
                <span class="action-chip" :class="{ zero: e.action === 'zero_tolerance_blacklist' }">
                  {{ actionLabel(e.action) }}
                </span>
              </td>
              <td class="cell-detail">{{ e.detail }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div v-else class="empty">滤壳尚未记录任何事件</div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { api } from '../api.js'

const events = ref([])
const restricted = ref([])
const releasing = ref(new Set())
const loading = ref(false)
const actionError = ref('')

const GATES = {
  perception: '感知',
  translation: '转译',
  inner_dialog: '内心独白',
  consolidation: '睡前整理',
  persona: '人格',
  vision_perception: '表情描述',
  wake_plan: '唤醒计划',
  wake_reason_read: '唤醒理由',
  reminder: '提醒',
  plan_next: '计划',
  admin: '管理',
}
const ACTIONS = {
  zero_tolerance_blacklist: '零容忍拉黑',
  automatic_restriction: '自动限制',
  blocked: '拦截消息',
  released: '人工解除',
  rejected: '拒收',
  quarantined: '隔离',
  warned: '警告',
}

function gateLabel(g) { return GATES[g] || g || '—' }
function actionLabel(a) { return ACTIONS[a] || a || '—' }

const blacklistCount = computed(() => events.value.filter(e => e.action === 'zero_tolerance_blacklist').length)

function fmtAbs(secs) {
  if (!secs) return '—'
  return new Date(secs * 1000).toLocaleString('zh-CN', {
    hour12: false, year: 'numeric', month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit', second: '2-digit',
  })
}
function fmtScore(value) {
  return typeof value === 'number' ? value.toFixed(2) : '—'
}

async function load() {
  loading.value = true
  actionError.value = ''
  try {
    const data = await api('/api/mind/security')
    events.value = data.events || []
    restricted.value = data.restricted_users || []
  } catch (error) {
    actionError.value = error.message || '读取安全状态失败'
  } finally {
    loading.value = false
  }
}
async function release(uid) {
  if (releasing.value.has(uid)) return
  releasing.value = new Set(releasing.value).add(uid)
  actionError.value = ''
  try {
    await api('/api/anti-injection/' + uid + '/unban', { method: 'POST' })
    await load()
  } catch (error) {
    actionError.value = error.message || '解除限制失败'
  } finally {
    const next = new Set(releasing.value)
    next.delete(uid)
    releasing.value = next
  }
}
onMounted(() => { load(); window.addEventListener('refresh-all', load) })
</script>

<style scoped>
.card h3 { font-size: 14px; font-weight: 600; }
.head-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 14px; }
.count-chip {
  display: inline-flex; align-items: center; justify-content: center;
  min-width: 18px; height: 18px; padding: 0 6px; margin-left: 6px;
  border-radius: var(--radius-full); background: var(--primary-subtle);
  color: var(--primary); font-size: 11px; font-weight: 600;
}
.alert-chip {
  padding: 4px 12px; border-radius: var(--radius-full);
  background: var(--accent-subtle); color: var(--accent);
  border: 1px solid var(--accent);
  font-size: 12px; font-weight: 600; font-variant-numeric: tabular-nums;
}

.table-wrap { overflow-x: auto; }
.table td, .table th { vertical-align: top; }
.cell-time { white-space: nowrap; color: var(--text-2); font-size: 12px; font-variant-numeric: tabular-nums; }
.cell-user { white-space: nowrap; font-variant-numeric: tabular-nums; }
.cell-detail { min-width: 200px; word-break: break-word; line-height: 1.5; }

.gate-chip {
  display: inline-block; padding: 2px 8px; border-radius: var(--radius-full);
  background: var(--border-light); color: var(--text-2);
  font-size: 11px; font-weight: 500; white-space: nowrap;
}
.action-chip {
  display: inline-block; padding: 2px 8px; border-radius: var(--radius-full);
  background: var(--warning-subtle); color: var(--warning);
  font-size: 11px; font-weight: 600; white-space: nowrap;
}
/* 零容忍：强调色标红 */
.action-chip.zero { background: var(--accent-subtle); color: var(--accent); }
.row-blacklist td { background: var(--accent-subtle); }
.row-blacklist:hover td { background: var(--accent-subtle); }

.restriction-card { margin-bottom: 16px; }
.btn-refresh {
  padding: 4px 10px; border-radius: var(--radius-xs);
  border: 1px solid var(--border); background: var(--surface);
  color: var(--text); font-size: 12px; cursor: pointer;
}
.btn-refresh:disabled { opacity: 0.5; cursor: default; }
.error-line { margin-bottom: 10px; color: var(--danger); font-size: 12px; }
.user-id { font-variant-numeric: tabular-nums; font-weight: 600; }
.user-name { margin-left: 8px; color: var(--text-2); font-size: 12px; }
.status-chip {
  display: inline-block; padding: 2px 8px; margin-right: 4px;
  border-radius: var(--radius-full); font-size: 11px; font-weight: 600;
  white-space: nowrap;
}
.status-chip.danger { background: var(--danger-subtle); color: var(--danger); }
.status-chip.warn { background: var(--warning-subtle); color: var(--warning); }
.mono { font-variant-numeric: tabular-nums; color: var(--text-2); font-size: 12px; }
.muted { color: var(--text-3); }
.btn-release {
  padding: 3px 10px; border: 1px solid var(--border);
  border-radius: var(--radius-xs); background: var(--surface);
  color: var(--text); font-size: 12px; cursor: pointer;
}
.btn-release:hover { color: var(--danger); border-color: var(--danger); }
.btn-release:disabled { opacity: 0.5; cursor: default; }

.empty { text-align: center; padding: 40px; color: var(--text-3); font-size: 13px; }
</style>
