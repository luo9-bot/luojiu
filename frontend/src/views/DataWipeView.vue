<template>
  <div>
    <div class="card">
      <div class="card-header">
        <h3>全量清理旧数据</h3>
        <button class="btn btn-ghost btn-sm" @click="load">↻ 刷新</button>
      </div>
      <p v-if="error" class="error">{{ error }}</p>
      <p v-if="notice" class="notice">{{ notice }}</p>
      <p class="hint">
        清理会把数据目录下除保留项外的所有旧数据移入 <code>old/日期_全量清理/</code>，不会直接删除。
        保留项：<code>config.yaml</code>、<code>prompts/</code>（人设与提示词）。
        清理在插件<strong>下次启动时</strong>自动执行；当前运行中的内存状态需要重启后才会清零。
        归档内写有 <code>操作记录.json</code>（日期、操作、选项与移动清单）；回滚时手工把归档内容移回数据目录。
      </p>
      <p class="hint">数据目录：<code>{{ dataDir || '-' }}</code></p>
      <label class="check-line">
        <input type="checkbox" v-model="keepStickers" />
        保留表情包（stickers.json / sticker / ne_sticker）
      </label>
      <div v-if="pending" class="pending-box">
        <div>
          已登记清理，等待插件重启执行；本次选项：
          <strong>{{ pending.keep_stickers ? '保留表情包' : '表情包一并归档' }}</strong>
        </div>
        <div class="actions">
          <button class="btn btn-ghost btn-sm" :disabled="busy" @click="schedule">更新选项</button>
          <button class="btn btn-ghost btn-sm" :disabled="busy" @click="cancel">取消清理安排</button>
        </div>
      </div>
      <div v-else class="actions">
        <button class="btn btn-danger btn-sm" :disabled="busy" @click="schedule">安排全量清理</button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, onMounted, onUnmounted } from 'vue'
import { api } from '../api.js'

const pending = ref(null)
const dataDir = ref('')
const keepStickers = ref(true)
const busy = ref(false)
const error = ref('')
const notice = ref('')

async function load() {
  error.value = ''
  try {
    const d = await api('/api/data-wipe')
    dataDir.value = d.data_dir || ''
    pending.value = d.pending || null
    if (d.pending) keepStickers.value = !!d.pending.keep_stickers
  } catch (e) {
    error.value = '读取清理状态失败：' + (e.message || e)
  }
}

async function schedule() {
  const tip = keepStickers.value ? '保留表情包' : '表情包也一并移入 old 归档'
  if (!confirm('确认安排全量清理？\n插件下次启动时会自动执行：config.yaml 与 prompts/ 人设保留，' + tip + '，其余旧数据移入 old 目录。')) return
  busy.value = true
  error.value = ''
  notice.value = ''
  try {
    await api('/api/data-wipe', { method: 'POST', body: JSON.stringify({ keep_stickers: keepStickers.value }) })
    notice.value = '已登记清理，插件下次启动时执行'
    await load()
  } catch (e) {
    error.value = '登记清理失败：' + (e.message || e)
  }
  busy.value = false
}

async function cancel() {
  if (!confirm('确认取消待执行的清理安排？')) return
  busy.value = true
  error.value = ''
  notice.value = ''
  try {
    await api('/api/data-wipe', { method: 'DELETE' })
    notice.value = '已取消清理安排'
    await load()
  } catch (e) {
    error.value = '取消清理失败：' + (e.message || e)
  }
  busy.value = false
}

onMounted(() => {
  load()
  window.addEventListener('refresh-all', load)
})
onUnmounted(() => window.removeEventListener('refresh-all', load))
</script>

<style scoped>
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.card-header h3 { font-size: 15px; font-weight: 600; }
.hint { font-size: 12px; color: var(--text-3); margin-bottom: 10px; line-height: 1.6; }
.error { font-size: 12px; color: var(--danger); margin-bottom: 10px; }
.notice { font-size: 12px; color: var(--primary); margin-bottom: 10px; }
.check-line { display: flex; align-items: center; gap: 8px; font-size: 13px; margin-bottom: 12px; }
.pending-box { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; padding: 10px; border: 1px solid var(--primary); border-radius: var(--radius-xs); margin-bottom: 10px; font-size: 13px; }
.actions { display: flex; gap: 8px; margin-bottom: 10px; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; }
.btn:disabled { opacity: 0.5; cursor: not-allowed; }
.btn-danger { background: var(--danger); color: white; }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
</style>
