<template>
  <div>
    <div class="stat-grid">
      <div class="card" v-for="(count, type) in counts" :key="type">
        <div class="stat-value">{{ count }}</div>
        <div class="stat-label">{{ typeLabel(type) }}</div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <h3>备份详情</h3>
        <div class="header-actions">
          <select v-model="selectedType" class="glass-select">
            <option v-for="t in types" :key="t" :value="t">{{ typeLabel(t) }}</option>
          </select>
          <button class="btn btn-primary btn-sm" @click="createBackup">＋ 创建</button>
          <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
        </div>
      </div>
      <p v-if="hint" class="hint">{{ hint }}</p>
      <p v-if="error" class="error">{{ error }}</p>
      <p v-if="notice" class="notice">{{ notice }}</p>
      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!items.length" class="empty">暂无该类型备份</div>
      <div v-else class="card-list">
        <div v-for="(b, i) in items" :key="i" class="list-item">
          <span class="mono">{{ b.filename }}</span>
          <span class="list-time">{{ fmtSize(b.size) }}</span>
          <div class="list-actions">
            <button
              v-if="b.restorable"
              class="btn btn-ghost btn-xs"
              :disabled="busy"
              @click="restore(b.filename)"
            >
              恢复
            </button>
            <button class="btn btn-ghost btn-xs" style="color:var(--danger)" :disabled="busy" @click="del(b.filename)">
              删除
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, watch, onMounted } from 'vue'
import { api } from '../api.js'

const labels = { archive: '归档', state_db: '整库快照' }

const types = ref([])
const counts = ref({})
const selectedType = ref('')
const items = ref([])
const hint = ref('')
const loading = ref(false)
const busy = ref(false)
const error = ref('')
const notice = ref('')

function typeLabel(t) {
  return labels[t] || t
}
function fmtSize(s) {
  if (!s) return '-'
  if (s < 1024) return s + 'B'
  if (s < 1024 * 1024) return (s / 1024).toFixed(1) + 'KB'
  return (s / 1024 / 1024).toFixed(1) + 'MB'
}

async function load() {
  error.value = ''
  try {
    const d = await api('/api/backups')
    types.value = d.types || []
    counts.value = d.counts || {}
    if (!selectedType.value && types.value.length) selectedType.value = types.value[0]
    await loadItems()
  } catch (e) {
    loading.value = false
    error.value = '读取备份总览失败：' + (e.message || e)
  }
}

async function loadItems() {
  if (!selectedType.value) return
  loading.value = true
  error.value = ''
  try {
    const d = await api('/api/backups/' + selectedType.value)
    items.value = d.backups || []
    hint.value = d.hint || ''
  } catch (e) {
    items.value = []
    hint.value = ''
    error.value = '读取备份列表失败：' + (e.message || e)
  }
  loading.value = false
}

// 一个动作：清提示 → 请求 → 提示结果 → 刷新列表
async function act(description, run) {
  busy.value = true
  error.value = ''
  notice.value = ''
  try {
    await run()
    notice.value = description + '成功'
    await load()
  } catch (e) {
    error.value = description + '失败：' + (e.message || e)
  }
  busy.value = false
}

function createBackup() {
  act('创建备份', () =>
    api('/api/backups', {
      method: 'POST',
      body: JSON.stringify({ action: 'create', type: selectedType.value }),
    })
  )
}

function restore(filename) {
  if (!confirm('确认恢复 ' + filename + ' ？\n整库快照会把状态库回滚到该时刻。')) return
  act('恢复', () =>
    api('/api/backups', {
      method: 'POST',
      body: JSON.stringify({ action: 'restore', type: selectedType.value, filename }),
    })
  )
}

function del(filename) {
  if (!confirm('确认删除 ' + filename + ' ？')) return
  act('删除', () =>
    api('/api/backups', {
      method: 'POST',
      body: JSON.stringify({ action: 'delete', type: selectedType.value, filename }),
    })
  )
}

watch(selectedType, loadItems)

onMounted(() => {
  load()
  window.addEventListener('refresh-all', load)
})
</script>

<style scoped>
.stat-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(140px, 1fr)); gap: 12px; margin-bottom: 16px; }
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.card-header h3 { font-size: 15px; font-weight: 600; }
.header-actions { display: flex; gap: 8px; align-items: center; }
.glass-select { padding: 6px 10px; border-radius: var(--radius-xs); border: 1px solid var(--border); background: var(--surface); color: var(--text); font-size: 12px; outline: none; }
.hint { font-size: 12px; color: var(--text-3); margin-bottom: 10px; }
.error { font-size: 12px; color: var(--danger); margin-bottom: 10px; }
.notice { font-size: 12px; color: var(--primary); margin-bottom: 10px; }
.stat-value { font-size: 24px; font-weight: 700; color: var(--primary); }
.stat-label { font-size: 12px; color: var(--text-2); margin-top: 2px; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; }
.btn:disabled { opacity: 0.5; cursor: not-allowed; }
.btn-primary { background: var(--primary); color: white; }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
.btn-xs { padding: 3px 8px; font-size: 11px; }
.empty { text-align: center; padding: 24px; color: var(--text-3); }
.card-list { display: flex; flex-direction: column; gap: 2px; }
.list-item { display: flex; align-items: center; gap: 8px; padding: 8px; border-radius: var(--radius-xs); }
.list-item:hover { background: var(--surface-hover); }
.mono { font-family: monospace; font-size: 12px; flex: 1; }
.list-time { font-size: 11px; color: var(--text-3); }
.list-actions { display: flex; gap: 4px; }
</style>
