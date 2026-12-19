<template>
  <div class="analytics-page">
    <div v-if="errorMsg" class="error-banner">{{ errorMsg }}</div>

    <div class="stat-grid">
      <div v-for="s in summaryCards" :key="s.label" class="card stat-card">
        <div class="stat-top">
          <span class="stat-kicker">{{ s.kicker }}</span>
          <span class="stat-glow" :style="{ background: s.color }"></span>
        </div>
        <div class="stat-value" :style="{ color: s.color }">{{ s.value }}</div>
        <div class="stat-label">{{ s.label }}</div>
        <div class="stat-sub">{{ s.sub }}</div>
      </div>
    </div>

    <div class="chart-grid">
      <div class="card chart-card">
        <div class="card-header">
          <h3>Token 构成</h3>
          <span class="card-hint">Prompt / Completion</span>
        </div>
        <div class="donut-layout">
          <div class="donut-wrap">
            <svg viewBox="0 0 180 180" width="180" height="180" role="img" aria-label="Token 构成">
              <circle cx="90" cy="90" r="64" fill="none" stroke="var(--surface)" stroke-width="18"/>
              <circle v-if="promptTokens > 0" cx="90" cy="90" r="64" fill="none" stroke="var(--primary)" stroke-width="18"
                :stroke-dasharray="promptArc" stroke-linecap="butt" transform="rotate(-90 90 90)" class="donut-arc"/>
              <circle v-if="completionTokens > 0" cx="90" cy="90" r="64" fill="none" stroke="var(--info)" stroke-width="18"
                :stroke-dasharray="completionArc" :stroke-dashoffset="completionOffset" stroke-linecap="butt"
                transform="rotate(-90 90 90)" class="donut-arc"/>
              <text x="90" y="85" text-anchor="middle" fill="var(--text)" font-size="21" font-weight="700">{{ fmtNum(totalTokens) }}</text>
              <text x="90" y="105" text-anchor="middle" fill="var(--text-2)" font-size="10">总 Tokens</text>
            </svg>
          </div>
          <div class="legend">
            <div class="legend-row">
              <span class="dot" style="background:var(--primary)"></span>
              <span class="legend-label">Prompt</span>
              <strong class="legend-value">{{ fmtNum(promptTokens) }}</strong>
              <span class="legend-pct">{{ promptPct }}%</span>
            </div>
            <div class="legend-row">
              <span class="dot" style="background:var(--info)"></span>
              <span class="legend-label">Completion</span>
              <strong class="legend-value">{{ fmtNum(completionTokens) }}</strong>
              <span class="legend-pct">{{ completionPct }}%</span>
            </div>
            <div class="legend-divider"></div>
            <div class="legend-foot">
              <span>缓存命中率</span>
              <strong>{{ stats.cache_hit_ratio || '0%' }}</strong>
            </div>
          </div>
        </div>
      </div>

      <div class="card chart-card">
        <div class="card-header">
          <h3>处理类型</h3>
          <span class="card-hint">图片 / 文本</span>
        </div>
        <div class="donut-layout">
          <div class="donut-wrap">
            <svg viewBox="0 0 180 180" width="180" height="180" role="img" aria-label="图片与文本处理 Token 占比">
              <circle cx="90" cy="90" r="64" fill="none" stroke="var(--surface)" stroke-width="18"/>
              <circle v-if="imageTokens > 0" cx="90" cy="90" r="64" fill="none" stroke="var(--warning)" stroke-width="18"
                :stroke-dasharray="imageArc" stroke-linecap="butt" transform="rotate(-90 90 90)" class="donut-arc"/>
              <circle v-if="textTokens > 0" cx="90" cy="90" r="64" fill="none" stroke="var(--success)" stroke-width="18"
                :stroke-dasharray="textArc" :stroke-dashoffset="textOffset" stroke-linecap="butt"
                transform="rotate(-90 90 90)" class="donut-arc"/>
              <text x="90" y="85" text-anchor="middle" fill="var(--text)" font-size="21" font-weight="700">{{ imagePct }}%</text>
              <text x="90" y="105" text-anchor="middle" fill="var(--text-2)" font-size="10">图片处理占比</text>
            </svg>
          </div>
          <div class="legend">
            <div class="legend-row">
              <span class="dot" style="background:var(--warning)"></span>
              <span class="legend-label">图片处理</span>
              <strong class="legend-value">{{ fmtNum(imageTokens) }}</strong>
              <span class="legend-pct">{{ imagePct }}%</span>
            </div>
            <div class="legend-sub">{{ imageSlice.calls || 0 }} 次调用 · 含图片输入与视觉 API</div>
            <div class="legend-row">
              <span class="dot" style="background:var(--success)"></span>
              <span class="legend-label">文本处理</span>
              <strong class="legend-value">{{ fmtNum(textTokens) }}</strong>
              <span class="legend-pct">{{ textPct }}%</span>
            </div>
            <div class="legend-sub">{{ textSlice.calls || 0 }} 次调用 · 纯文字请求</div>
          </div>
        </div>
      </div>
    </div>

    <div class="card daily-card">
      <div class="card-header daily-header">
        <div>
          <h3>每日 Token 消耗</h3>
          <span class="card-hint">近 30 天 · 合计 {{ fmtNum(dailyTotalTokens) }} Tokens</span>
        </div>
        <div class="daily-pill">日均 {{ fmtNum(Math.round(dailyTotalTokens / 30)) }}</div>
      </div>
      <div v-if="hasDailyTokens" class="daily-chart">
        <div class="daily-scale">
          <span v-for="tick in dailyTicks" :key="tick">{{ fmtNum(tick) }}</span>
        </div>
        <div class="daily-plot">
          <div class="daily-grid-lines">
            <span v-for="tick in 5" :key="tick"></span>
          </div>
          <div class="daily-bars">
            <div v-for="(d, i) in daily" :key="d.date" class="daily-col" :title="dailyTooltip(d)">
              <div class="daily-bar-track">
                <div class="daily-bar" :style="{ height: dailyBarHeight(d.total_tokens) }"></div>
              </div>
              <span class="daily-label">{{ (i % 5 === 0 || i === daily.length - 1) ? d.date.slice(5) : '' }}</span>
            </div>
          </div>
        </div>
      </div>
      <div v-else class="empty">近 30 天暂无调用数据</div>
    </div>

    <div class="card">
      <div class="card-header">
        <h3>按 API / 模型统计</h3>
        <span class="card-hint">只统计调用与 Tokens，不折算金额</span>
      </div>
      <div v-if="!byModel.length" class="empty">暂无模型统计</div>
      <div v-else class="model-list">
        <div v-for="m in byModel" :key="m.model || 'unknown'" class="model-row">
          <div class="model-head">
            <span class="model-name">{{ m.model || '未知模型' }}</span>
            <span class="model-count">{{ m.calls }} 次 · 平均 {{ fmtNum(m.avg_total) }} Tokens</span>
          </div>
          <div class="model-bar-wrap">
            <div class="model-bar" :style="{ width: barWidth(m.total_tokens, maxModelTokens) }"></div>
          </div>
          <div class="model-meta">
            <span>{{ fmtNum(m.total_tokens) }} Tokens</span>
            <span class="muted">Prompt {{ fmtNum(m.prompt_tokens) }} · Completion {{ fmtNum(m.completion_tokens) }}</span>
            <span class="muted">缓存 {{ cacheRate(m) }}</span>
          </div>
        </div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <h3>按 Prompt 类型统计</h3>
        <div class="prompt-tools">
          <div class="prompt-legend">
            <span><i class="legend-dot prompt"></i>Prompt</span>
            <span><i class="legend-dot completion"></i>Completion</span>
          </div>
          <select v-model="sortKey" class="glass-select">
            <option value="total_tokens">按总 Tokens</option>
            <option value="calls">按调用次数</option>
            <option value="avg_total">按平均 Tokens</option>
          </select>
        </div>
      </div>
      <div v-if="!sortedPrompts.length" class="empty">暂无数据</div>
      <div v-else>
        <div v-for="p in sortedPrompts" :key="p.name" class="prompt-row">
          <div class="pr-top">
            <div class="pr-name">{{ promptLabel(p.name) }}</div>
            <div class="pr-stats">
              <span><label>调用</label><b>{{ p.calls }}</b></span>
              <span><label>Tokens</label><b>{{ fmtNum(p.total_tokens) }}</b></span>
              <span><label>平均</label><b>{{ fmtNum(p.avg_total) }}</b></span>
              <span><label>缓存</label><b>{{ cacheRate(p) }}</b></span>
            </div>
          </div>
          <div class="pr-bar-wrap">
            <div class="pr-bar-total" :style="{ width: barWidth(p.total_tokens, maxToken) }">
              <div class="pr-bar-part prompt" :style="{ width: share(p.prompt_tokens, p.total_tokens) }"></div>
              <div class="pr-bar-part completion" :style="{ width: share(p.completion_tokens, p.total_tokens) }"></div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <div class="card">
      <div class="card-header">
        <h3>最近调用</h3>
        <span class="card-hint">最新 50 条</span>
      </div>
      <div v-if="!recent.length" class="empty">暂无记录</div>
      <div v-else class="table-wrap">
        <table>
          <thead><tr><th>时间</th><th>Prompt</th><th>模型</th><th>处理</th><th>Prompt</th><th>Completion</th><th>总 Tokens</th><th>缓存命中</th><th>未命中</th></tr></thead>
          <tbody>
            <tr v-for="(r, i) in recent" :key="i">
              <td class="mono">{{ fmtTime(r.time) }}</td>
              <td><span class="tag">{{ r.prompt }}</span></td>
              <td class="mono model-cell">{{ r.model?.split('/')?.pop() || r.model }}</td>
              <td><span class="type-chip" :class="r.has_image ? 'image' : 'text'">{{ r.has_image ? '图片' : '文本' }}</span></td>
              <td class="mono">{{ r.prompt_tokens }}</td>
              <td class="mono">{{ r.completion_tokens }}</td>
              <td class="mono strong">{{ r.total_tokens }}</td>
              <td class="mono hit">{{ r.cache_hit || '-' }}</td>
              <td class="mono miss">{{ r.cache_miss || '-' }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted } from 'vue'
import { api } from '../api.js'

const stats = ref({})
const sortKey = ref('total_tokens')
const loading = ref(false)
const errorMsg = ref('')
const CIRC = 2 * Math.PI * 64
const EMPTY_SLICE = { calls: 0, prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 }

const PROMPT_LABELS = {
  voice: 'Voice · 对话表达',
  chat: 'Chat · 单轮对话',
  analyze: 'Analyze · 轻量分析',
  self_review: 'Self Review · 发言审阅',
  self_review_rewrite: 'Self Review · 审阅重写',
  vision_describe: 'Vision · 图片描述',
  sticker_describe: 'Sticker · 表情包描述',
  sticker_filter: 'Sticker · 表情包过滤',
  sticker_select: 'Sticker · 表情包选择',
  embedding: 'Embedding · 向量化',
  memory_extract: 'Memory · 记忆提取',
  memory_review: 'Memory · 记忆审查',
  memory_summarize: 'Memory · 对话摘要',
  query_person_info: 'Person · 人物信息',
  task_progress: 'Task · 任务进展',
  crisis_ai_detect: 'Crisis · 危机确认',
  daily_plan: 'Plan · 日计划',
  weekly_plan: 'Plan · 周计划',
  monthly_plan: 'Plan · 月计划',
  learn_style: 'Style · 风格学习',
  attention_drift: 'Attention · 注意力',
  history_attention: 'Attention · 历史注意力',
  reply_effect_judge: 'Effect · 回复评估',
}

function promptLabel(name) {
  return PROMPT_LABELS[name] || name || '未知'
}
function fmtNum(n) {
  if (n == null || Number.isNaN(Number(n))) return '-'
  const value = Number(n)
  if (value >= 1000000000) return (value / 1000000000).toFixed(2) + 'B'
  if (value >= 1000000) return (value / 1000000).toFixed(1) + 'M'
  if (value >= 1000) return (value / 1000).toFixed(1) + 'K'
  return String(Math.round(value))
}
function fmtTime(ts) {
  if (!ts) return '-'
  return new Date(ts * 1000).toLocaleString('zh-CN')
}
function cacheRate(p) {
  const hit = p?.cache_hit || 0
  const miss = p?.cache_miss || 0
  const total = hit + miss
  if (total <= 0) return '-'
  return (hit / total * 100).toFixed(1) + '%'
}
function percent(value, total) {
  if (!total || !value) return 0
  return Math.round((value / total) * 1000) / 10
}
function share(value, total) {
  if (!total || !value) return '0%'
  return ((value / total) * 100).toFixed(2) + '%'
}
function barWidth(value, max) {
  if (!max || !value) return '0%'
  return Math.max((value / max) * 100, 2.5) + '%'
}
function arcDash(value, total) {
  const ratio = total > 0 ? Math.max(0, Math.min(1, value / total)) : 0
  const length = CIRC * ratio
  return length.toFixed(3) + ' ' + Math.max(CIRC - length, 0).toFixed(3)
}

const totalTokens = computed(() => stats.value.total_tokens || 0)
const promptTokens = computed(() => stats.value.total_prompt_tokens || 0)
const completionTokens = computed(() => stats.value.total_completion_tokens || 0)
const promptPct = computed(() => percent(promptTokens.value, totalTokens.value))
const completionPct = computed(() => percent(completionTokens.value, totalTokens.value))
const promptArc = computed(() => arcDash(promptTokens.value, totalTokens.value))
const completionArc = computed(() => arcDash(completionTokens.value, totalTokens.value))
const completionOffset = computed(() => {
  if (totalTokens.value <= 0) return 0
  return -(CIRC * (promptTokens.value / totalTokens.value))
})

const imageSlice = computed(() => stats.value.processing?.image || EMPTY_SLICE)
const textSlice = computed(() => stats.value.processing?.text || EMPTY_SLICE)
const imageTokens = computed(() => imageSlice.value.total_tokens || 0)
const textTokens = computed(() => textSlice.value.total_tokens || 0)
const processingTotal = computed(() => imageTokens.value + textTokens.value)
const imagePct = computed(() => percent(imageTokens.value, processingTotal.value))
const textPct = computed(() => percent(textTokens.value, processingTotal.value))
const imageArc = computed(() => arcDash(imageTokens.value, processingTotal.value))
const textArc = computed(() => arcDash(textTokens.value, processingTotal.value))
const textOffset = computed(() => {
  if (processingTotal.value <= 0) return 0
  return -(CIRC * (imageTokens.value / processingTotal.value))
})

const daily = computed(() => stats.value.daily || [])
const dailyTotalTokens = computed(() => daily.value.reduce((sum, d) => sum + (d.total_tokens || 0), 0))
const maxDaily = computed(() => Math.max(...daily.value.map(d => d.total_tokens || 0), 1))
const hasDailyTokens = computed(() => dailyTotalTokens.value > 0)
const dailyTicks = computed(() => [1, 0.75, 0.5, 0.25, 0].map(ratio => Math.round(maxDaily.value * ratio)))
function dailyBarHeight(value) {
  if (!value) return '0%'
  return Math.max((value / maxDaily.value) * 100, 2) + '%'
}
function dailyTooltip(d) {
  return d.date + '\nTokens: ' + fmtNum(d.total_tokens) + '\n调用: ' + d.calls + '\n图片 Tokens: ' + fmtNum(d.image_tokens || 0)
}

const byModel = computed(() => stats.value.by_model || [])
const maxModelTokens = computed(() => Math.max(...byModel.value.map(m => m.total_tokens || 0), 1))
const sortedPrompts = computed(() => {
  const key = sortKey.value
  return [...(stats.value.by_prompt || [])].sort((a, b) => (b[key] || 0) - (a[key] || 0))
})
const maxToken = computed(() => Math.max(...sortedPrompts.value.map(p => p.total_tokens || 0), 1))
const recent = computed(() => stats.value.recent || [])

const summaryCards = computed(() => [
  { kicker: 'CALLS', label: '总调用次数', value: stats.value.total_calls ?? '-', sub: 'API 请求', color: 'var(--primary)' },
  { kicker: 'TOKENS', label: '总 Tokens', value: fmtNum(stats.value.total_tokens), sub: 'Prompt + Completion', color: 'var(--info)' },
  { kicker: 'AVG / CALL', label: '平均每次', value: stats.value.total_calls > 0 ? fmtNum(Math.round(stats.value.total_tokens / stats.value.total_calls)) : '-', sub: 'Tokens/调用', color: 'var(--success)' },
  { kicker: 'CACHE HIT', label: '缓存命中率', value: stats.value.cache_hit_ratio || '0%', sub: '命中缓存 Token 占比', color: 'var(--warning)' },
  { kicker: 'IMAGE', label: '图片处理占比', value: imagePct.value + '%', sub: fmtNum(imageTokens.value) + ' Tokens', color: 'var(--accent)' },
])

async function load() {
  loading.value = true
  errorMsg.value = ''
  try {
    stats.value = await api('/api/analytics') || {}
  } catch (error) {
    errorMsg.value = error.message || '读取 Token 分析数据失败'
  } finally {
    loading.value = false
  }
}

onMounted(() => { load(); window.addEventListener('refresh-all', load) })
</script>

<style scoped>
.analytics-page { display: flex; flex-direction: column; gap: 16px; }
.error-banner { padding: 10px 14px; border: 1px solid var(--danger); border-radius: var(--radius-sm); background: var(--danger-subtle); color: var(--danger); font-size: 12px; }
.stat-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 16px; }
.stat-card { position: relative; overflow: hidden; padding: 16px 18px; }
.stat-card::after { content: ''; position: absolute; inset: 0 auto 0 0; width: 2px; background: linear-gradient(180deg, var(--primary), transparent); opacity: 0.7; }
.stat-top { display: flex; justify-content: space-between; align-items: center; margin-bottom: 10px; }
.stat-kicker { font-size: 10px; letter-spacing: 0.16em; color: var(--text-3); font-weight: 600; }
.stat-glow { width: 6px; height: 6px; border-radius: 50%; box-shadow: 0 0 12px currentColor; }
.stat-value { font-size: 27px; font-weight: 800; letter-spacing: -0.5px; line-height: 1.1; font-variant-numeric: tabular-nums; }
.stat-label { font-size: 13px; color: var(--text-2); margin-top: 4px; }
.stat-sub { font-size: 11px; color: var(--text-3); margin-top: 2px; }
.chart-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(360px, 1fr)); gap: 16px; }
.card-header { display: flex; align-items: flex-start; justify-content: space-between; gap: 12px; margin-bottom: 16px; }
.card-header h3 { font-size: 15px; font-weight: 600; }
.card-hint { font-size: 11px; color: var(--text-3); }
.glass-select { padding: 7px 11px; border-radius: var(--radius-xs); border: 1px solid var(--border); background: var(--surface); color: var(--text); font-size: 12px; outline: none; }
.donut-layout { display: flex; align-items: center; justify-content: center; gap: 26px; flex-wrap: wrap; min-height: 190px; }
.donut-wrap { width: 180px; height: 180px; filter: drop-shadow(0 0 18px rgba(245, 166, 35, 0.08)); }
.donut-arc { transition: stroke-dasharray 0.8s cubic-bezier(0.22, 1, 0.36, 1), stroke-dashoffset 0.8s cubic-bezier(0.22, 1, 0.36, 1); }
.legend { display: flex; flex-direction: column; gap: 9px; min-width: 195px; }
.legend-row { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--text-2); }
.legend-label { flex: 1; }
.legend-value { color: var(--text); font-size: 12px; font-weight: 600; font-variant-numeric: tabular-nums; }
.legend-pct { width: 48px; text-align: right; color: var(--text-3); font-size: 11px; font-variant-numeric: tabular-nums; }
.legend-sub { margin: -5px 0 3px 16px; font-size: 10px; color: var(--text-3); line-height: 1.4; }
.legend-divider { height: 1px; background: var(--border); margin: 2px 0; }
.legend-foot { display: flex; justify-content: space-between; font-size: 11px; color: var(--text-3); }
.legend-foot strong { color: var(--success); font-weight: 600; }
.dot { width: 8px; height: 8px; border-radius: 50%; flex-shrink: 0; }
.daily-card { padding-bottom: 18px; }
.daily-header { align-items: center; }
.daily-pill { padding: 4px 10px; border-radius: var(--radius-full); background: var(--primary-subtle); color: var(--primary); font-size: 11px; font-variant-numeric: tabular-nums; white-space: nowrap; }
.daily-chart { display: flex; gap: 10px; padding-top: 6px; }
.daily-scale { display: flex; flex-direction: column; justify-content: space-between; height: 190px; padding-bottom: 24px; min-width: 42px; text-align: right; color: var(--text-3); font-size: 10px; font-variant-numeric: tabular-nums; }
.daily-plot { flex: 1; min-width: 0; position: relative; }
.daily-grid-lines { position: absolute; inset: 0 0 24px 0; display: flex; flex-direction: column; justify-content: space-between; pointer-events: none; }
.daily-grid-lines span { height: 0; border-top: 1px dashed rgba(255, 255, 255, 0.07); }
.daily-bars { position: relative; z-index: 1; display: flex; align-items: stretch; gap: 3px; height: 190px; }
.daily-col { flex: 1; min-width: 0; display: flex; flex-direction: column; justify-content: flex-end; }
.daily-bar-track { height: 166px; display: flex; align-items: flex-end; justify-content: center; }
.daily-bar { width: 100%; max-width: 18px; min-height: 2px; border-radius: 4px 4px 1px 1px; background: linear-gradient(180deg, var(--primary), rgba(245, 166, 35, 0.3)); box-shadow: 0 0 12px rgba(245, 166, 35, 0.13); transition: height 0.6s ease, filter 0.2s ease; }
.daily-col:hover .daily-bar { filter: brightness(1.35); }
.daily-label { height: 24px; display: flex; align-items: flex-end; justify-content: center; color: var(--text-3); font-size: 10px; white-space: nowrap; font-variant-numeric: tabular-nums; }
.model-list { display: flex; flex-direction: column; gap: 16px; }
.model-row { padding-bottom: 14px; border-bottom: 1px solid var(--border); }
.model-row:last-child { border-bottom: none; padding-bottom: 0; }
.model-head { display: flex; justify-content: space-between; align-items: baseline; gap: 12px; margin-bottom: 7px; }
.model-name { font-size: 13px; font-weight: 600; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.model-count { font-size: 11px; color: var(--text-2); font-variant-numeric: tabular-nums; white-space: nowrap; }
.model-bar-wrap { height: 8px; background: var(--surface); border-radius: var(--radius-full); overflow: hidden; }
.model-bar { height: 100%; border-radius: var(--radius-full); background: linear-gradient(90deg, var(--primary), var(--warning)); transition: width 0.6s ease; }
.model-meta { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 7px; font-size: 11px; color: var(--text-2); font-variant-numeric: tabular-nums; }
.muted { color: var(--text-3); }
.prompt-tools { display: flex; align-items: center; gap: 14px; flex-wrap: wrap; }
.prompt-legend { display: flex; gap: 10px; font-size: 11px; color: var(--text-3); }
.prompt-legend span { display: flex; align-items: center; gap: 4px; }
.legend-dot { width: 6px; height: 6px; border-radius: 50%; display: inline-block; }
.legend-dot.prompt { background: var(--primary); }
.legend-dot.completion { background: var(--info); }
.prompt-row { padding: 13px 0; border-bottom: 1px solid var(--border); }
.prompt-row:last-child { border-bottom: none; }
.pr-top { display: flex; justify-content: space-between; align-items: center; gap: 16px; margin-bottom: 8px; flex-wrap: wrap; }
.pr-name { font-size: 13px; font-weight: 600; color: var(--text); }
.pr-stats { display: flex; gap: 16px; flex-wrap: wrap; font-size: 11px; }
.pr-stats span { display: flex; align-items: center; gap: 4px; }
.pr-stats label { color: var(--text-3); }
.pr-stats b { color: var(--text-2); font-weight: 600; font-variant-numeric: tabular-nums; }
.pr-bar-wrap { height: 8px; background: rgba(255, 255, 255, 0.03); border-radius: var(--radius-full); overflow: hidden; }
.pr-bar-total { height: 100%; min-width: 2px; display: flex; gap: 2px; border-radius: var(--radius-full); overflow: hidden; transition: width 0.5s ease; }
.pr-bar-part { height: 100%; transition: width 0.5s ease; }
.pr-bar-part.prompt { background: var(--primary); }
.pr-bar-part.completion { background: var(--info); }
.table-wrap { overflow-x: auto; }
table { width: 100%; border-collapse: collapse; font-size: 12px; }
th { text-align: left; padding: 8px 10px; font-weight: 600; font-size: 10px; color: var(--text-3); text-transform: uppercase; border-bottom: 1px solid var(--border); white-space: nowrap; }
td { padding: 7px 10px; border-bottom: 1px solid var(--border); }
tr:hover td { background: var(--surface-hover); }
.mono { font-family: monospace; font-size: 12px; color: var(--text-2); font-variant-numeric: tabular-nums; }
.model-cell { font-size: 11px; max-width: 190px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.strong { font-weight: 600; color: var(--text); }
.hit { color: var(--success); }
.miss { color: var(--danger); }
.tag { font-size: 10px; padding: 2px 6px; border-radius: 4px; background: var(--primary-glow); color: var(--primary); white-space: nowrap; }
.type-chip { display: inline-flex; padding: 2px 7px; border-radius: var(--radius-full); font-size: 10px; font-weight: 600; border: 1px solid transparent; white-space: nowrap; }
.type-chip.image { color: var(--warning); background: var(--warning-subtle); border-color: rgba(210, 167, 84, 0.25); }
.type-chip.text { color: var(--info); background: var(--info-subtle); border-color: rgba(147, 166, 192, 0.22); }
.empty { text-align: center; padding: 32px; color: var(--text-3); }
@media (max-width: 760px) {
  .chart-grid { grid-template-columns: 1fr; }
  .donut-layout { gap: 14px; }
  .legend { min-width: 0; }
  .daily-scale { display: none; }
  .model-head, .pr-top { align-items: flex-start; flex-direction: column; gap: 6px; }
}
</style>
