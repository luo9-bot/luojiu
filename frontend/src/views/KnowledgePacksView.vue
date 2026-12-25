<template>
  <div class="knowledge-page">
    <div v-if="error" class="error-banner">{{ error }}</div>
    <div v-if="notice" class="notice-banner">{{ notice }}</div>

    <div class="stat-grid">
      <div class="card stat-card" v-for="s in summary" :key="s.key">
        <div class="stat-value">{{ s.value }}</div>
        <div class="stat-label">{{ s.label }}</div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <div>
          <h3>已安装知识包</h3>
          <span class="hint">存放在 data/plugin_ai_chat/knowledge_packs/；导入或删除后下一轮对话立即使用新列表</span>
        </div>
        <div class="header-actions">
          <label class="btn btn-primary btn-sm file-btn" :class="{ disabled: busy }">
            {{ busy ? '处理中…' : '导入 JSON / Bundle' }}
            <input type="file" accept=".json,application/json" :disabled="busy" @change="onImport" />
          </label>
          <button class="btn btn-ghost btn-sm" :disabled="loading" @click="load">↻ 刷新</button>
        </div>
      </div>

      <div v-if="loading" class="empty">加载中...</div>
      <div v-else-if="!packs.length" class="empty">还没有知识包。导入一份 JSON 或 bundle 后，她在相关对话里就能引用。</div>
      <div v-else class="pack-list">
        <article v-for="p in packs" :key="p.id + '@' + p.version" class="pack-card">
          <div class="pack-head">
            <div class="pack-title-wrap">
              <div class="pack-title">{{ p.title || p.id }}</div>
              <div class="pack-id mono">{{ p.id }}@{{ p.version }}</div>
            </div>
            <div class="pack-actions">
              <span class="visibility-chip" :class="visibilityKind(p.visibility)">{{ visibilityLabel(p.visibility) }}</span>
              <button class="btn btn-ghost btn-sm" @click="exportPack(p)">导出</button>
              <button class="btn btn-danger btn-sm" :disabled="busy" @click="removePack(p)">删除</button>
            </div>
          </div>
          <div class="pack-meta">
            <span>{{ p.documents?.length || 0 }} 篇文档</span>
            <span>{{ paragraphCount(p) }} 个段落</span>
            <span>schema v{{ p.schema_version }}</span>
          </div>
          <details class="pack-details">
            <summary>查看文档与段落</summary>
            <div v-for="d in p.documents || []" :key="d.id" class="doc-block">
              <div class="doc-title">{{ d.title }} <span class="mono doc-id">{{ d.id }}</span></div>
              <ol class="paragraph-list">
                <li v-for="(para, index) in d.paragraphs || []" :key="index">{{ para }}</li>
              </ol>
            </div>
          </details>
        </article>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <div>
          <h3>检索测试</h3>
          <span class="hint">按用户/群可见性复现她在对话里看到的知识包片段与来源定位</span>
        </div>
      </div>
      <div class="search-form">
        <input v-model="search.query" class="glass-input" placeholder="查询词，例如 机房 开放时间" @keydown.enter="runSearch" />
        <input v-model="search.userId" class="glass-input" type="number" min="0" placeholder="用户 QQ（必填）" />
        <input v-model="search.groupId" class="glass-input" type="number" min="0" placeholder="群号（可选）" />
        <input v-model="search.versions" class="glass-input" placeholder="版本过滤：id@version，逗号分隔（可选）" />
        <select v-model.number="search.topK" class="glass-select">
          <option v-for="k in [1, 3, 5, 10, 20]" :key="k" :value="k">top {{ k }}</option>
        </select>
        <button class="btn btn-primary btn-sm" :disabled="searching" @click="runSearch">{{ searching ? '检索中…' : '检索' }}</button>
      </div>
      <div v-if="searchError" class="inline-error">{{ searchError }}</div>
      <div v-else-if="searched && !results.length" class="empty">没有命中；确认该查询词对应的包对这个用户/群可见。</div>
      <div v-if="results.length" class="result-list">
        <div v-for="(r, i) in results" :key="i" class="result-item">
          <div class="result-source">
            <span class="source-chip">{{ r.source_id }}@{{ r.pack_version }}</span>
            <span class="mono">{{ r.document_id }}#{{ (r.paragraph_index || 0) + 1 }}</span>
            <span class="score">score {{ Number(r.score || 0).toFixed(4) }}</span>
          </div>
          <div class="result-content">{{ r.content }}</div>
          <div v-if="r.previous_paragraph" class="result-neighbor">[前文] {{ r.previous_paragraph }}</div>
          <div v-if="r.next_paragraph" class="result-neighbor">[后文] {{ r.next_paragraph }}</div>
        </div>
      </div>
    </div>

    <div class="card hint-card">
      <p>知识包是只读的外部资料，不是用户个人记忆：她在回答里引用时会标注 <code>[来源: pack_id@version / document_id#段落序号]</code>，资料内容本身不会写进用户记忆。</p>
      <p>可见性 <code>{"kind":"public"}</code> 对所有会话生效；<code>{"kind":"user","user_id":QQ}</code> 只对该用户私聊/群聊生效；<code>{"kind":"group","group_id":群号}</code> 只对该群生效。</p>
      <p>导入格式支持普通知识包 JSON（含 <code>schema_version</code>、<code>id</code>、<code>version</code>、<code>title</code>、<code>visibility</code>、<code>documents</code>）或带 <code>manifest</code> + <code>payload</code> 的 bundle；bundle 会校验 SHA-256 与清单一致。</p>
    </div>
  </div>
</template>

<script setup>
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue'
import { api } from '../api.js'

const packs = ref([])
const loading = ref(false)
const busy = ref(false)
const error = ref('')
const notice = ref('')
const search = reactive({ query: '', userId: '', groupId: '', versions: '', topK: 5 })
const searching = ref(false)
const searched = ref(false)
const searchError = ref('')
const results = ref([])
let noticeTimer = null

function paragraphCount(pack) {
  return (pack.documents || []).reduce((n, doc) => n + (doc.paragraphs?.length || 0), 0)
}
const summary = computed(() => {
  const publicCount = packs.value.filter(p => p.visibility?.kind === 'public').length
  const documents = packs.value.reduce((n, p) => n + (p.documents?.length || 0), 0)
  const paragraphs = packs.value.reduce((n, p) => n + paragraphCount(p), 0)
  return [
    { key: 'packs', label: '知识包', value: packs.value.length },
    { key: 'public', label: '公开包', value: publicCount },
    { key: 'scoped', label: '限定会话包', value: packs.value.length - publicCount },
    { key: 'documents', label: '文档', value: documents },
    { key: 'paragraphs', label: '段落', value: paragraphs },
  ]
})

function visibilityKind(v) { return v?.kind || 'public' }
function visibilityLabel(v) {
  if (v?.kind === 'user') return '用户 ' + v.user_id
  if (v?.kind === 'group') return '群 ' + v.group_id
  return '公开'
}
function flash(message) {
  notice.value = message
  if (noticeTimer) clearTimeout(noticeTimer)
  noticeTimer = setTimeout(() => { notice.value = '' }, 4000)
}

async function load() {
  loading.value = true
  error.value = ''
  try {
    const data = await api('/api/knowledge-packs')
    packs.value = data.packs || []
  } catch (e) {
    error.value = e.message || '读取知识包失败'
  } finally {
    loading.value = false
  }
}

async function onImport(event) {
  const file = event.target.files?.[0]
  event.target.value = ''
  if (!file) return
  busy.value = true
  error.value = ''
  try {
    const data = await api('/api/knowledge-packs', { method: 'POST', body: await file.text() })
    flash(`已导入 ${data.id}@${data.version}`)
    await load()
  } catch (e) {
    error.value = e.message || '导入知识包失败'
  } finally {
    busy.value = false
  }
}

async function exportPack(pack) {
  error.value = ''
  try {
    const bundle = await api('/api/knowledge-packs/' + pack.id + '/' + pack.version + '/export')
    const blob = new Blob([JSON.stringify(bundle, null, 2)], { type: 'application/json;charset=utf-8' })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = pack.id + '@' + pack.version + '.knowledge-bundle.json'
    document.body.appendChild(link)
    link.click()
    link.remove()
    URL.revokeObjectURL(url)
    flash(`已导出 ${pack.id}@${pack.version}`)
  } catch (e) {
    error.value = e.message || '导出知识包失败'
  }
}

async function removePack(pack) {
  if (!confirm(`删除知识包 ${pack.id}@${pack.version}「${pack.title}」？删除后对话不再检索它。`)) return
  busy.value = true
  error.value = ''
  try {
    await api('/api/knowledge-packs/' + pack.id + '/' + pack.version, { method: 'DELETE' })
    flash(`已删除 ${pack.id}@${pack.version}`)
    await load()
  } catch (e) {
    error.value = e.message || '删除知识包失败'
  } finally {
    busy.value = false
  }
}

async function runSearch() {
  searchError.value = ''
  const query = search.query.trim()
  const userId = Number(search.userId)
  if (!query) { searchError.value = '请填写查询词'; return }
  if (!Number.isSafeInteger(userId) || userId <= 0) { searchError.value = '用户 QQ 必须为正整数'; return }
  const groupId = search.groupId === '' ? 0 : Number(search.groupId)
  if (!Number.isSafeInteger(groupId) || groupId < 0) { searchError.value = '群号必须为非负整数'; return }
  const versions = search.versions.split(',').map(s => s.trim()).filter(Boolean)
  const body = { query, user_id: userId, group_id: groupId, top_k: search.topK }
  if (versions.length) body.versions = versions
  searching.value = true
  searched.value = false
  results.value = []
  try {
    const data = await api('/api/knowledge-packs/search', { method: 'POST', body: JSON.stringify(body) })
    results.value = data.results || []
    searched.value = true
  } catch (e) {
    searchError.value = e.message || '检索失败'
  } finally {
    searching.value = false
  }
}

onMounted(() => { load(); window.addEventListener('refresh-all', load) })
onUnmounted(() => {
  window.removeEventListener('refresh-all', load)
  if (noticeTimer) clearTimeout(noticeTimer)
})
</script>

<style scoped>
.knowledge-page { max-width: 1280px; margin: 0 auto; }
.error-banner, .notice-banner { padding: 10px 14px; border-radius: var(--radius-sm); margin-bottom: 12px; font-size: 13px; }
.error-banner { color: var(--danger); background: var(--danger-subtle); }
.notice-banner { color: var(--success); background: var(--success-subtle); }
.stat-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(130px, 1fr)); gap: 12px; margin-bottom: 16px; }
.stat-value { font-size: 24px; font-weight: 700; color: var(--primary); }
.stat-label { font-size: 12px; color: var(--text-2); margin-top: 4px; }
.card-header { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-bottom: 12px; }
.card-header h3 { margin: 0 0 4px; font-size: 15px; }
.hint { font-size: 12px; color: var(--text-3); }
.header-actions, .pack-actions, .pack-meta, .result-source { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
.file-btn { position: relative; overflow: hidden; cursor: pointer; }
.file-btn.disabled { opacity: 0.6; pointer-events: none; }
.file-btn input { position: absolute; inset: 0; opacity: 0; cursor: pointer; }
.pack-list { display: flex; flex-direction: column; gap: 10px; }
.pack-card { border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 12px 14px; background: var(--surface); }
.pack-head { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; flex-wrap: wrap; }
.pack-title { font-size: 15px; font-weight: 600; }
.pack-id { font-size: 12px; color: var(--text-3); margin-top: 2px; }
.visibility-chip { font-size: 11px; padding: 2px 9px; border-radius: var(--radius-full); border: 1px solid var(--border); color: var(--text-2); }
.visibility-chip.user { color: var(--info); border-color: var(--info); }
.visibility-chip.group { color: var(--warning); border-color: var(--warning); }
.pack-meta { margin-top: 8px; font-size: 12px; color: var(--text-3); }
.pack-details { margin-top: 10px; }
.pack-details summary { cursor: pointer; font-size: 12px; color: var(--primary); }
.doc-block { margin-top: 10px; padding: 10px 12px; border-radius: var(--radius-xs); background: var(--chip-solid); }
.doc-title { font-size: 13px; font-weight: 600; margin-bottom: 6px; }
.doc-id { font-size: 11px; color: var(--text-3); font-weight: 400; margin-left: 6px; }
.paragraph-list { margin: 0; padding-left: 20px; font-size: 12px; color: var(--text-2); line-height: 1.7; }
.search-form { display: grid; grid-template-columns: minmax(180px, 2fr) repeat(3, minmax(120px, 1fr)) 90px auto; gap: 8px; align-items: center; }
.inline-error { margin-top: 10px; color: var(--danger); font-size: 13px; }
.result-list { display: flex; flex-direction: column; gap: 8px; margin-top: 12px; }
.result-item { border: 1px solid var(--border-light); border-radius: var(--radius-xs); padding: 10px 12px; background: var(--surface); }
.source-chip { font-size: 11px; padding: 2px 8px; border-radius: var(--radius-full); background: var(--primary-subtle); color: var(--primary); }
.score { font-size: 11px; color: var(--text-3); }
.result-content { margin-top: 6px; font-size: 13px; line-height: 1.7; white-space: pre-wrap; word-break: break-word; }
.result-neighbor { margin-top: 4px; font-size: 11px; color: var(--text-3); white-space: pre-wrap; word-break: break-word; }
.hint-card { font-size: 12px; color: var(--text-2); line-height: 1.7; }
.hint-card p { margin: 6px 0; }
.hint-card code { font-size: 11px; padding: 1px 4px; border-radius: 4px; background: var(--surface-solid); }
.empty { text-align: center; padding: 22px; color: var(--text-3); font-size: 13px; }
@media (max-width: 900px) { .search-form { grid-template-columns: 1fr 1fr; } }
@media (max-width: 560px) { .search-form { grid-template-columns: 1fr; } .pack-head { flex-direction: column; } }
</style>
