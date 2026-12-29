<template>
  <div>
    <div v-if="configError" class="config-error-banner">
      <span class="error-icon">!</span>
      <div class="error-body">
        <strong>配置解析异常</strong>
        <span>{{ configError }}</span>
      </div>
      <button class="btn btn-ghost btn-sm" @click="load">刷新</button>
    </div>
    <div v-if="pendingRestart.length" class="config-error-banner">
      <span class="error-icon">!</span>
      <div class="error-body">
        <strong>部分配置尚未完全生效</strong>
        <span v-for="item in pendingRestart" :key="item.field">{{ item.field }}：{{ item.reason }}</span>
      </div>
    </div>
    <div v-if="pendingFileChanges" class="config-error-banner">
      <span class="error-icon">!</span>
      <div class="error-body">
        <strong>检测到磁盘配置尚未应用</strong>
        <span>当前页面展示的是运行时生效值。若你在外部编辑了 config.yaml，请从文件重新载入。</span>
      </div>
      <button class="btn btn-primary btn-sm" @click="reloadConfig">从文件重新载入</button>
    </div>
    <div v-if="applyNotice" class="apply-notice">{{ applyNotice }}</div>
    <div class="config-layout">
      <div class="config-nav card">
        <div class="config-search">
          <input v-model="searchQuery" class="glass-input" placeholder="搜索配置项 / 路径" aria-label="搜索配置项" @keydown.esc="searchQuery = ''" />
          <button v-if="searchQuery" class="search-clear" type="button" title="清空搜索" @click="searchQuery = ''">×</button>
        </div>
        <div class="nav-summary">
          {{ searchQuery.trim() ? `匹配 ${matchedFieldCount} 项 / 共 ${totalFieldCount} 项` : `共 ${sections.length} 个分区 · ${totalFieldCount} 项配置` }}
        </div>
        <div class="nav-section" v-for="sec in visibleSections" :key="sec.id">
          <div class="nav-item"
            :class="{ active: activeSection === sec.id }"
            @click="activeSection = sec.id">
            <span class="nav-dot" :style="{ background: sec.color }"></span>
            <span class="nav-label">{{ sec.label }}</span>
            <span class="nav-count">{{ sectionMatchCount(sec) }}</span>
          </div>
        </div>
        <div v-if="!visibleSections.length" class="nav-empty">没有匹配的配置项</div>
      </div>

      <div class="config-content">
        <div class="card" v-if="config">
          <div class="card-header">
            <div class="card-title-wrap">
              <h3><span class="sec-dot" :style="{ background: currentSection.color }"></span> {{ currentSection.label }}</h3>
              <span class="field-count">{{ displayFields.length }} / {{ currentSection.fields.length }} 项</span>
            </div>
            <div class="header-actions">
              <button v-if="searchQuery.trim()" class="btn btn-ghost btn-sm" @click="searchQuery = ''">清空搜索</button>
              <button class="btn btn-ghost btn-sm" @click="openEdit">编辑</button>
            </div>
          </div>
          <div class="field-list">
            <div v-for="f in displayFields" :key="f.key" class="field-item">
              <div class="field-label" :title="f.key">{{ f.label }}</div>
              <div class="field-value">
                <template v-if="f.type === 'bool'">
                  <span class="toggle-dot" :class="{ on: getVal(f) }"></span>
                  <span>{{ getVal(f) ? '是' : '否' }}</span>
                </template>
                <template v-else-if="f.type === 'array'">
                  <span class="array-chips">
                    <span v-for="(item, i) in (getVal(f) || [])" :key="i" class="chip-sm">{{ item }}</span>
                    <span v-if="!(getVal(f) || []).length" class="text-muted">空</span>
                  </span>
                </template>
                <template v-else-if="f.type === 'json'">
                  <span class="mono">{{ JSON.stringify(getVal(f)) }}</span>
                </template>
                <template v-else>
                  <span class="mono">{{ getVal(f) ?? '-' }}</span>
                </template>
              </div>
            </div>
            <div v-if="!displayFields.length" class="empty">当前分区没有匹配「{{ searchQuery.trim() }}」的配置项</div>
          </div>
        </div>
        <div class="card" v-else>
          <div class="empty">加载配置中...</div>
        </div>

        <div class="card notice-card">
          <svg viewBox="0 0 20 20" fill="none" width="16" height="16"><path d="M10 2l7 3v5c0 4-3 7-7 8-4-1-7-4-7-8V5l7-3z" stroke="currentColor" stroke-width="1.5"/><path d="M9 9h2v5H9zM9 6h2v2H9z" fill="currentColor"/></svg>
          <span>保存后会立即应用可热更新项；需要重启的配置会单独列出。</span>
          <button class="btn btn-ghost btn-sm" @click="reloadConfig" style="margin-left:auto;flex-shrink:0">从文件重新载入</button>
        </div>
      </div>
    </div>

    <div v-if="showEdit" class="modal-overlay" @click.self="closeEdit()">
      <div class="card modal" role="dialog" aria-modal="true">
        <div class="modal-head">
          <h3>编辑 {{ currentSection.label }}</h3>
          <span class="edit-count">{{ currentSection.fields.length }} 项配置</span>
        </div>
        <div v-if="editError" class="modal-error">{{ editError }}</div>
        <div class="edit-fields">
          <div v-for="f in currentSection.fields" :key="f.key" class="edit-field">
            <label>
              <span>{{ f.label }}</span>
              <span class="field-key">{{ f.key }}</span>
            </label>
            <input v-if="f.type === 'string' || f.type === 'number' || f.type === 'text'"
                   :type="f.type === 'number' ? 'number' : 'text'"
                   v-model="editForm[f.key]" class="glass-input" />
            <textarea v-else-if="f.type === 'json'"
                      v-model="editForm[f.key]" class="glass-input json-input" spellcheck="false"></textarea>
            <select v-else-if="f.type === 'bool'" v-model="editForm[f.key]" class="glass-select">
              <option :value="true">是</option>
              <option :value="false">否</option>
            </select>
            <select v-else-if="f.type === 'select'" v-model="editForm[f.key]" class="glass-select">
              <option v-for="option in f.options" :key="option" :value="option">{{ option }}</option>
            </select>
            <input v-else-if="f.type === 'array'"
                   v-model="editForm[f.key]" class="glass-input" placeholder="逗号分隔多个值" />
          </div>
        </div>
        <div class="modal-actions">
          <span v-if="editDirty" class="dirty-hint">有未保存的修改</span>
          <button class="btn btn-ghost" type="button" :disabled="!editDirty || editBusy" @click="resetEdit">还原</button>
          <button class="btn btn-ghost" type="button" :disabled="editBusy" @click="closeEdit()">取消</button>
          <button class="btn btn-primary" type="button" :disabled="!editDirty || editBusy" @click="saveConfig">{{ editBusy ? '保存中…' : '保存' }}</button>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, reactive, computed, watch, onMounted, onUnmounted } from 'vue'
import { api, setToken } from '../api.js'

const config = ref(null)
const configError = ref('')
const pendingFileChanges = ref(false)
const pendingRestart = ref([])
const applyNotice = ref('')
const activeSection = ref('general')
const showEdit = ref(false)
const editForm = reactive({})
const editError = ref('')
const editBusy = ref(false)
const editSnapshot = ref('')
const searchQuery = ref('')

const sections = [
  { id: 'general', label: '基础配置', color: 'var(--info)',
    fields: [
      { key: 'api_key', label: 'API 密钥', type: 'string' },
      { key: 'base_url', label: 'API 地址', type: 'string' },
      { key: 'model', label: '模型名称', type: 'string' },
      { key: 'fast_model', label: '快速模型(后台小任务，留空沿用主模型)', type: 'string' },
      { key: 'bot_name', label: 'Bot 名称', type: 'string' },
      { key: 'self_qq', label: 'Bot QQ 号', type: 'number' },
      { key: 'admin_qq', label: '管理员 QQ', type: 'number' },
      { key: 'darling_qq', label: 'Darling QQ', type: 'number' },
      { key: 'prompts', label: '人设文件', type: 'string' },
      { key: 'whitelist', label: '白名单', type: 'array' },
      { key: 'blacklist', label: '默认黑名单（逗号分隔 QQ 号）', type: 'array' },
      { key: 'auto_start_users', label: '自动启动用户', type: 'array' },
      { key: 'auto_start_groups', label: '自动启动群', type: 'array' },
    ]
  },
  { id: 'ai', label: 'AI 参数', color: 'var(--primary)',
    fields: [
      { key: 'ai.frequency_penalty', label: '频率惩罚', type: 'number' },
      { key: 'ai.presence_penalty', label: '存在惩罚', type: 'number' },
      { key: 'ai.temperature', label: '温度', type: 'number' },
      { key: 'ai.top_p', label: 'Top P', type: 'number' },
      { key: 'ai.max_tokens', label: '最大 Tokens', type: 'number' },
      { key: 'ai.request_timeout', label: '请求超时(秒)', type: 'number' },
      { key: 'ai.analysis_max_tokens', label: '分析最大 Tokens', type: 'number' },
      { key: 'ai.analysis_temperature', label: '分析温度', type: 'number' },
    ]
  },
  { id: 'conversation', label: '对话', color: 'var(--success)',
    fields: [
      { key: 'learner.exclude_users', label: '不参与表达学习的 QQ 号', type: 'array' },
      { key: 'conversation.max_history', label: '最大历史轮数', type: 'number' },
      { key: 'conversation.history_token_budget', label: '历史 Token 预算(估算)', type: 'number' },
      { key: 'conversation.quote_after_messages', label: '自动引用兜底阈值(0=不兜底)', type: 'number' },
      { key: 'conversation.batch_timeout_ms', label: '群聊旁观静默窗口(ms)', type: 'number' },
      { key: 'conversation.batch_max_wait_ms', label: '群聊旁观硬上限(ms)', type: 'number' },
      { key: 'conversation.private_batch_timeout_ms', label: '私聊静默窗口(ms)', type: 'number' },
      { key: 'conversation.private_batch_max_wait_ms', label: '私聊硬上限(ms)', type: 'number' },
      { key: 'conversation.called_batch_timeout_ms', label: '被点名静默窗口(ms，0=立刻)', type: 'number' },
      { key: 'conversation.called_batch_max_wait_ms', label: '被点名硬上限(ms，0=立刻)', type: 'number' },
      { key: 'conversation.active_batch_timeout_ms', label: '群聊续聊静默窗口(ms)', type: 'number' },
      { key: 'conversation.active_batch_max_wait_ms', label: '群聊续聊硬上限(ms)', type: 'number' },
      { key: 'conversation.max_typing_delay_ms', label: '最大打字延迟(ms)', type: 'number' },
      { key: 'conversation.reply_follow_up_secs', label: '跟进回复间隔(秒)', type: 'number' },
      { key: 'conversation.action_descriptions', label: '允许动作描述', type: 'bool' },
      { key: 'conversation.voice_max_rounds', label: '表达工具最大轮数', type: 'number' },
      { key: 'conversation.silence_cooldown_secs', label: '沉默后重评间隔(秒)', type: 'number' },
      { key: 'conversation.interruption_enabled', label: '允许概率式中断', type: 'bool' },
      { key: 'conversation.filter_shell_level', label: '滤壳等级(off/standard/strict)', type: 'string' },
    ]
  },
  { id: 'memory', label: '记忆', color: 'var(--accent)',
    fields: [
      { key: 'memory.auto_summarize_threshold', label: '自动摘要阈值', type: 'number' },
      { key: 'memory.working_memory_expire_hours', label: '工作记忆过期(小时)', type: 'number' },
      { key: 'memory.forgetting_enabled', label: '启用自然遗忘', type: 'bool' },
      { key: 'memory.forgetting_half_life_days', label: '遗忘半衰期(天)', type: 'number' },
      { key: 'memory.forgetting_time_weight', label: '时间衰减权重', type: 'number' },
      { key: 'memory.forgetting_similarity_weight', label: '相似度权重', type: 'number' },
      { key: 'memory.forgetting_reinforcement_gain', label: '检索强化增益', type: 'number' },
    ]
  },
  { id: 'emotion', label: '情绪', color: 'var(--warning)',
    fields: [
      { key: 'emotion.decay_delay_secs', label: '衰减延迟(秒)', type: 'number' },
      { key: 'emotion.affinity_threshold', label: '好感阈值', type: 'number' },
    ]
  },
  { id: 'proactive', label: '主动对话', color: 'var(--danger)',
    fields: [
      { key: 'proactive.quiet_start', label: '免打扰开始(时)', type: 'number' },
      { key: 'proactive.quiet_end', label: '免打扰结束(时)', type: 'number' },
      { key: 'proactive.check_interval', label: '检查间隔(秒)', type: 'number' },
    ]
  },
  { id: 'vision', label: '识图', color: 'var(--info)',
    fields: [
      { key: 'vision.use_main_api', label: '使用主 API 地址和密钥', type: 'bool' },
      { key: 'vision.api_format', label: 'API 格式', type: 'select', options: ['auto', 'chat_completions', 'responses'] },
      { key: 'vision.api_key', label: '独立 API 密钥', type: 'string' },
      { key: 'vision.base_url', label: 'API 地址', type: 'string' },
      { key: 'vision.model', label: '模型', type: 'string' },
      { key: 'vision.detail', label: '图片细节', type: 'select', options: ['auto', 'low', 'high', 'original'] },
      { key: 'vision.max_image_bytes', label: '图片大小上限(字节)', type: 'number' },
      { key: 'vision.max_tokens', label: '最大 Tokens', type: 'number' },
      { key: 'vision.memory_images', label: '图片描述写入记忆', type: 'bool' },
    ]
  },
  { id: 'speech', label: 'ASR 提供器', color: 'var(--info)',
    fields: [
      { key: 'speech.enabled', label: '启用 ASR', type: 'bool' },
      { key: 'speech.api_key', label: 'ASR API 密钥', type: 'string' },
      { key: 'speech.base_url', label: 'ASR API 地址', type: 'string' },
      { key: 'speech.model', label: 'ASR 模型', type: 'string' },
      { key: 'speech.timeout_secs', label: '请求超时(秒)', type: 'number' },
      { key: 'speech.max_audio_bytes', label: '音频大小上限(字节)', type: 'number' },
    ]
  },
  { id: 'search', label: '联网搜索', color: 'var(--info)',
    fields: [
      { key: 'search.enabled', label: '启用搜索工具', type: 'bool' },
      { key: 'search.api_url', label: '搜索代理地址', type: 'string' },
      { key: 'search.api_key', label: '搜索 API 密钥', type: 'string' },
    ]
  },
  { id: 'world', label: '真实世界', color: 'var(--success)',
    fields: [
      { key: 'world.enabled', label: '巡视直播间', type: 'bool' },
      { key: 'world.poll_interval_secs', label: '巡视间隔(秒)', type: 'number' },
      { key: 'world.watch_glance_secs', label: '看直播一眼间隔(秒,0=不记)', type: 'number' },
      { key: 'world.announce_group', label: '开播通知群号(0=不外发)', type: 'number' },
      { key: 'world.share_live_card', label: '开播自动分享直播卡片', type: 'bool' },
      { key: 'world.live_rooms', label: '关注的直播间(JSON)', type: 'json' },
    ]
  },
  { id: 'reminder', label: '提醒', color: 'var(--warning)',
    fields: [
      { key: 'reminder.enabled', label: '启用「提醒我」', type: 'bool' },
      { key: 'reminder.max_pending', label: '每会话最多提醒条数', type: 'number' },
      { key: 'reminder.min_lead_minutes', label: '最少提前(分钟)', type: 'number' },
      { key: 'reminder.min_gap_minutes', label: '两条提醒最小间隔(分钟)', type: 'number' },
      { key: 'reminder.daily_limit', label: '每会话每日上限', type: 'number' },
      { key: 'reminder.max_chars', label: '内容字数上限', type: 'number' },
    ]
  },
  { id: 'embedding', label: '向量嵌入', color: 'var(--success)',
    fields: [
      { key: 'embedding.api_key', label: 'API 密钥', type: 'string' },
      { key: 'embedding.base_url', label: 'API 地址', type: 'string' },
      { key: 'embedding.model', label: '模型', type: 'string' },
    ]
  },
  { id: 'style', label: '回复风格', color: 'var(--accent)',
    fields: [
      { key: 'style.omit_subject', label: '省略主语', type: 'bool' },
      { key: 'style.punctuation_style', label: '标点风格', type: 'string' },
      { key: 'style.max_reply_chars', label: '最大回复字数', type: 'number' },
    ]
  },
  { id: 'anti_injection', label: '防注入', color: 'var(--danger)',
    fields: [
      { key: 'anti_injection.input.sensitive_action', label: '敏感内容处理', type: 'string' },
      { key: 'anti_injection.output.action', label: '输出处理', type: 'string' },
      { key: 'anti_injection.behavior.rate_limit', label: '速率限制', type: 'bool' },
      { key: 'anti_injection.behavior.max_messages_per_minute', label: '每分钟上限', type: 'number' },
      { key: 'anti_injection.behavior.max_messages_per_hour', label: '每小时上限', type: 'number' },
      { key: 'anti_injection.behavior.reputation_threshold', label: '信誉阈值', type: 'number' },
      { key: 'anti_injection.behavior.auto_ban', label: '自动封禁', type: 'bool' },
      { key: 'anti_injection.behavior.auto_ban_threshold', label: '封禁触发次数', type: 'number' },
      { key: 'anti_injection.detection_whitelist', label: '检测白名单(不封禁)', type: 'array' },
    ]
  },
  { id: 'quota', label: '配额', color: 'var(--success)',
    fields: [
      { key: 'quota.enabled', label: '启用', type: 'bool' },
      { key: 'quota.segment_minutes', label: '配额段长度(分)', type: 'number' },
      { key: 'quota.segments', label: '分时段回复上限(JSON)', type: 'json' },
    ]
  },
  { id: 'humanity', label: '人性化', color: 'var(--accent)',
    fields: [
      { key: 'humanity.social_battery_enabled', label: '社交电量', type: 'bool' },
      { key: 'humanity.battery_capacity', label: '电池容量', type: 'number' },
      { key: 'humanity.battery_drain_rate', label: '消耗速率', type: 'number' },
      { key: 'humanity.battery_recharge_rate', label: '恢复速率', type: 'number' },
      { key: 'humanity.burnout_threshold', label: '倦怠阈值', type: 'number' },
      { key: 'humanity.burnout_recovery_mult', label: '倦怠恢复倍率', type: 'number' },
      { key: 'humanity.speak_gate', label: '开口门限(越低越爱插话)', type: 'number' },
      { key: 'humanity.cognitive_biases_enabled', label: '认知偏差', type: 'bool' },
      { key: 'humanity.cognitive_biases.confirmation_bias', label: '确认偏误', type: 'number' },
      { key: 'humanity.cognitive_biases.mood_congruence', label: '情绪一致性偏差', type: 'number' },
      { key: 'humanity.cognitive_biases.anchoring_strength', label: '锚定效应强度', type: 'number' },
      { key: 'humanity.cognitive_biases.availability_heuristic', label: '可得性启发', type: 'number' },
      { key: 'humanity.attention_enabled', label: '注意力模型', type: 'bool' },
      { key: 'humanity.attention_drift_enabled', label: '注意力漂移', type: 'bool' },
      { key: 'humanity.attention_drift.drift_level', label: '漂移档位', type: 'text' },
      { key: 'humanity.attention_drift.anchor_policy', label: '回钩策略', type: 'text' },
      { key: 'humanity.attention_drift.reaction_style', label: '短反应风格', type: 'text' },
      { key: 'humanity.response_timing_enabled', label: '变速回复', type: 'bool' },
      { key: 'humanity.base_typing_speed', label: '基础打字速度', type: 'number' },
      { key: 'humanity.unpredictability_enabled', label: '不可预测性', type: 'bool' },
      { key: 'humanity.whim_probability', label: '心血来潮概率', type: 'number' },
      { key: 'humanity.opinion_drift_rate', label: '观点漂移率', type: 'number' },
      { key: 'humanity.association_jump_probability', label: '联想跳跃概率', type: 'number' },
      { key: 'humanity.forgetting_rate', label: '自然遗忘率', type: 'number' },
      { key: 'humanity.circadian_enabled', label: '昼夜节律', type: 'bool' },
      { key: 'humanity.circadian_amplitude', label: '节律振幅', type: 'number' },
      { key: 'humanity.circadian_phase_offset', label: '节律相位偏移', type: 'number' },
      { key: 'humanity.wish_enabled', label: '愿望系统', type: 'bool' },
      { key: 'humanity.foraging_enabled', label: '信息觅食', type: 'bool' },
      { key: 'humanity.flashback_probability', label: '闪回概率', type: 'number' },
      { key: 'humanity.flashback_impact_threshold', label: '闪回情绪影响阈值', type: 'number' },
    ]
  },
  { id: 'sticker', label: '表情包', color: 'var(--accent)',
    fields: [
      { key: 'sticker.steal_emoji', label: '自动收集表情', type: 'bool' },
      { key: 'sticker.max_reg_num', label: '最大注册数', type: 'number' },
      { key: 'sticker.do_replace', label: '自动替换', type: 'bool' },
    ]
  },
  { id: 'messages', label: '系统提示消息', color: 'var(--text-2)',
    fields: [
      { key: 'messages.start.success', label: '启动成功提示', type: 'string' },
      { key: 'messages.start.redo', label: '重复启动提示', type: 'string' },
      { key: 'messages.stop.success', label: '停止成功提示', type: 'string' },
      { key: 'messages.stop.redo', label: '重复停止提示', type: 'string' },
      { key: 'messages.forget.success', label: '遗忘成功提示', type: 'string' },
      { key: 'messages.forget.fail', label: '遗忘失败提示', type: 'string' },
      { key: 'messages.restart.success', label: '重启成功提示', type: 'string' },
      { key: 'messages.restart.redo', label: '重复重启提示', type: 'string' },
    ]
  },
  { id: 'log', label: '日志', color: 'var(--text-2)',
    fields: [
      { key: 'log.enabled', label: '日志文件输出', type: 'bool' },
      { key: 'log.level', label: '日志级别', type: 'string' },
      { key: 'log.retention_days', label: '日志保留天数(0=不清理)', type: 'number' },
    ]
  },
  { id: 'notice', label: '通知', color: 'var(--text-2)',
    fields: [
      { key: 'notice.ambient_events', label: '群里动静也进感官', type: 'bool' },
      { key: 'notice.poke_back', label: '被戳就戳回去', type: 'bool' },
      { key: 'notice.poke_back_cooldown_secs', label: '回戳冷却(秒)', type: 'number' },
    ]
  },
  { id: 'admin', label: '管理', color: 'var(--text-2)',
    fields: [
      { key: 'admin.token', label: '管理 Token', type: 'string' },
      { key: 'admin.bind', label: '监听地址', type: 'string' },
      { key: 'admin.port', label: '管理端口', type: 'number' },
    ]
  },
]

const currentSection = computed(() => {
  return sections.find(s => s.id === activeSection.value) || sections[0]
})

const normalizedQuery = computed(() => searchQuery.value.trim().toLowerCase())
const totalFieldCount = computed(() => sections.reduce((n, sec) => n + sec.fields.length, 0))

function sectionMatches(sec) {
  const q = normalizedQuery.value
  if (!q) return false
  return sec.label.toLowerCase().includes(q) || sec.id.toLowerCase().includes(q)
}

function fieldMatches(f, sec) {
  const q = normalizedQuery.value
  if (!q) return true
  if (sectionMatches(sec)) return true
  return f.label.toLowerCase().includes(q) || f.key.toLowerCase().includes(q)
}

function matchedFields(sec) {
  return sec.fields.filter(f => fieldMatches(f, sec))
}

const visibleSections = computed(() => {
  if (!normalizedQuery.value) return sections
  return sections.filter(sec => matchedFields(sec).length > 0)
})

const matchedFieldCount = computed(() => {
  if (!normalizedQuery.value) return totalFieldCount.value
  return visibleSections.value.reduce((n, sec) => n + matchedFields(sec).length, 0)
})

function sectionMatchCount(sec) {
  return normalizedQuery.value ? matchedFields(sec).length : sec.fields.length
}

const displayFields = computed(() => {
  const sec = currentSection.value
  if (!sec) return []
  return normalizedQuery.value ? matchedFields(sec) : sec.fields
})

watch(searchQuery, () => {
  if (!normalizedQuery.value) return
  if (!visibleSections.value.some(sec => sec.id === activeSection.value)) {
    activeSection.value = visibleSections.value[0]?.id || activeSection.value
  }
})

function getVal(f) {
  if (!config.value) return null
  const parts = f.key.split('.')
  let v = config.value
  for (const p of parts) {
    if (v == null || typeof v !== 'object') return null
    v = v[p]
  }
  return v
}

function buildEditSnapshot() {
  return JSON.stringify(currentSection.value.fields.map(f => [f.key, editForm[f.key] ?? null]))
}

const editDirty = computed(() => showEdit.value && buildEditSnapshot() !== editSnapshot.value)

function populateEdit() {
  for (const key of Object.keys(editForm)) {
    delete editForm[key]
  }
  for (const f of currentSection.value.fields) {
    const v = getVal(f)
    if (v == null) continue
    editForm[f.key] = f.type === 'array' ? (Array.isArray(v) ? v.join(', ') : String(v))
      : f.type === 'json' ? JSON.stringify(v, null, 2) : v
  }
  editSnapshot.value = buildEditSnapshot()
  editError.value = ''
}

function openEdit() {
  populateEdit()
  editBusy.value = false
  showEdit.value = true
}

function resetEdit() {
  populateEdit()
}

function closeEdit() {
  if (editBusy.value) return
  if (editDirty.value && !window.confirm('有尚未保存的修改，确定放弃吗？')) return
  showEdit.value = false
  editError.value = ''
}

async function load() {
  configError.value = ''
  try { config.value = await api('/api/config') } catch (e) { configError.value = e.message }
  try {
    const s = await api('/api/config/status')
    if (!configError.value) configError.value = s.ok ? '' : (s.error || '未知错误')
    pendingFileChanges.value = Boolean(s.pending_file_changes)
    pendingRestart.value = Array.isArray(s.restart_required) ? s.restart_required : []
  } catch { pendingFileChanges.value = false }
}

async function saveConfig() {
  if (editBusy.value) return
  editError.value = ''
  const patch = {}
  for (const f of currentSection.value.fields) {
    if (editForm[f.key] === undefined) continue
    if (f.type === 'number' && editForm[f.key] === '') continue
    const parts = f.key.split('.')
    let current = patch
    for (let i = 0; i < parts.length; i++) {
      if (i === parts.length - 1) {
        if (f.type === 'number') {
          const num = Number(editForm[f.key])
          if (!Number.isFinite(num)) { editError.value = '请填写数字：' + f.label; return }
          current[parts[i]] = num
        }
        else if (f.type === 'bool') current[parts[i]] = editForm[f.key] === true || editForm[f.key] === 'true'
        else if (f.type === 'array') {
          // 列表字段都是 QQ 号/群号：后端按数字解析，不能原样提交字符串
          const ids = String(editForm[f.key] ?? '').split(/[,，]/).map(s => s.trim()).filter(Boolean)
          if (ids.some(id => !/^\d+$/.test(id))) { editError.value = '只能填写数字号码：' + f.label; return }
          current[parts[i]] = ids.map(Number)
        }
        else if (f.type === 'json') {
          try { current[parts[i]] = JSON.parse(editForm[f.key]) }
          catch { editError.value = 'JSON 格式错误：' + f.label; return }
        } else current[parts[i]] = editForm[f.key]
      } else {
        current[parts[i]] = current[parts[i]] || {}
        current = current[parts[i]]
      }
    }
  }
  editBusy.value = true
  try {
    const result = await api('/api/config', { method: 'PUT', body: JSON.stringify(patch) })
    if (result.reauth_required && Object.prototype.hasOwnProperty.call(editForm, 'admin.token')) {
      setToken(String(editForm['admin.token'] ?? ''))
    }
    showEdit.value = false
    const restart = result.restart_required || []
    applyNotice.value = restart.length
      ? '已保存并热应用可即时生效的设置。以下项目需重启插件/管理服务：' + restart.map(x => x.field + '（' + x.reason + '）').join('；')
      : '已保存并应用到运行时。'
    await load()
  } catch (e) {
    editError.value = '保存或应用失败：' + e.message
  } finally {
    editBusy.value = false
  }
}

async function reloadConfig() {
  try {
    const r = await api('/api/config/reload', { method: 'POST' })
    if (r.reauth_required) {
      window.dispatchEvent(new CustomEvent('auth-expired'))
      return
    }
    const restart = r.restart_required || []
    applyNotice.value = restart.length
      ? (r.message || '配置文件已重新载入') + '；需重启/专用操作的项目：' + restart.map(x => x.field + '（' + x.reason + '）').join('；')
      : (r.message || '配置文件已重新载入并应用')
    await load()
  } catch (e) { alert('重载失败: ' + e.message) }
}

function onKeydown(event) {
  if (event.key === 'Escape' && showEdit.value) closeEdit()
}

onMounted(() => {
  load()
  window.addEventListener('refresh-all', load)
  window.addEventListener('keydown', onKeydown)
})
onUnmounted(() => {
  window.removeEventListener('refresh-all', load)
  window.removeEventListener('keydown', onKeydown)
})
</script>

<style scoped>
.config-layout { display: flex; gap: 20px; align-items: flex-start; }
.config-nav { position: sticky; top: 0; max-height: calc(100vh - 112px); overflow-y: auto; }
.config-search { position: relative; margin-bottom: 8px; }
.config-search .glass-input { width: 100%; padding-right: 28px; }
.search-clear { position: absolute; right: 8px; top: 50%; transform: translateY(-50%); width: 20px; height: 20px; border: none; border-radius: 50%; background: var(--surface-hover); color: var(--text-2); cursor: pointer; line-height: 1; font-size: 14px; }
.search-clear:hover { color: var(--primary); }
.nav-summary { font-size: 11px; color: var(--text-3); padding: 0 6px 6px; border-bottom: 1px solid var(--border); margin-bottom: 6px; }
.nav-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.nav-count { flex-shrink: 0; min-width: 18px; padding: 0 5px; border-radius: var(--radius-full); background: var(--border-light); color: var(--text-3); font-size: 10px; text-align: center; font-variant-numeric: tabular-nums; }
.nav-item.active .nav-count { background: rgba(255, 255, 255, 0.22); color: white; }
.nav-empty { padding: 12px 8px; font-size: 12px; color: var(--text-3); text-align: center; }
.apply-notice { padding: 11px 14px; border: 1px solid var(--border); border-radius: var(--radius-sm); color: var(--text-2); background: var(--surface); font-size: 12px; line-height: 1.6; }
.json-input { min-height: 130px; resize: vertical; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; white-space: pre; }
.nav-section { margin-bottom: 2px; }
.nav-item { display: flex; align-items: center; gap: 8px; padding: 7px 10px; border-radius: var(--radius-xs); font-size: 12px; font-weight: 500; cursor: pointer; transition: var(--transition); color: var(--text-2); }
.nav-item:hover { background: var(--surface-hover); color: var(--text); }
.nav-item.active { background: var(--primary); color: white; }
.nav-dot { width: 6px; height: 6px; border-radius: 50%; flex-shrink: 0; }
.config-content { flex: 1; min-width: 0; }
.card-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; margin-bottom: 16px; }
.card-title-wrap { display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap; }
.card-header h3 { font-size: 15px; font-weight: 600; display: flex; align-items: center; gap: 8px; }
.field-count { font-size: 11px; color: var(--text-3); }
.header-actions { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.sec-dot { width: 10px; height: 10px; border-radius: 50%; flex-shrink: 0; }
.field-list { display: flex; flex-direction: column; }
.field-item { display: flex; align-items: center; padding: 8px 0; border-bottom: 1px solid var(--border); font-size: 13px; }
.field-item:last-child { border-bottom: none; }
.field-label { width: 150px; color: var(--text-2); font-weight: 500; flex-shrink: 0; }
.field-value { flex: 1; display: flex; align-items: center; gap: 6px; }
.mono { font-family: monospace; font-size: 12px; color: var(--text); }
.text-muted { color: var(--text-3); }
.toggle-dot { width: 8px; height: 8px; border-radius: 50%; background: var(--text-3); flex-shrink: 0; }
.toggle-dot.on { background: var(--success); }
.array-chips { display: flex; flex-wrap: wrap; gap: 4px; }
.chip-sm { font-size: 11px; padding: 2px 8px; background: var(--surface-hover); border-radius: 4px; color: var(--text-2); }
.notice-card { display: flex; align-items: center; gap: 10px; font-size: 12px; color: var(--text-2); line-height: 1.5; }
.btn { padding: 8px 14px; border: none; border-radius: var(--radius-xs); font-size: 13px; font-weight: 500; cursor: pointer; transition: var(--transition); }
.btn-primary { background: var(--primary); color: white; }
.btn-ghost { background: var(--surface); color: var(--text); border: 1px solid var(--border); }
.btn-sm { padding: 4px 10px; font-size: 12px; }
.btn:disabled { opacity: 0.5; cursor: not-allowed; }
.empty { text-align: center; padding: 32px; color: var(--text-3); }
.modal-overlay { position: fixed; inset: 0; background: rgba(0,0,0,0.5); z-index: 200; display: flex; align-items: center; justify-content: center; }
.modal { width: 480px; max-width: calc(100vw - 32px); max-height: 85vh; overflow-y: auto; padding: 24px; }
.modal-head { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; margin-bottom: 16px; }
.modal-head h3 { font-size: 15px; font-weight: 600; }
.edit-count { font-size: 11px; color: var(--text-3); }
.modal-error { margin-bottom: 12px; padding: 9px 12px; border-radius: var(--radius-xs); background: var(--danger-subtle); border: 1px solid var(--danger); color: var(--danger); font-size: 12px; line-height: 1.5; }
.edit-fields { display: flex; flex-direction: column; gap: 12px; }
.edit-field { display: flex; flex-direction: column; gap: 4px; }
.edit-field label { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; font-size: 12px; font-weight: 600; color: var(--text-2); }
.field-key { font-size: 10px; font-weight: 400; color: var(--text-3); font-family: var(--font-mono); }
.edit-field .glass-input, .edit-field .glass-select { width: 100%; }
.modal-actions { display: flex; align-items: center; justify-content: flex-end; gap: 8px; flex-wrap: wrap; margin-top: 16px; }
.dirty-hint { margin-right: auto; font-size: 11px; color: var(--warning); }

.config-error-banner {
  display: flex; align-items: center; gap: 12px;
  padding: 12px 16px; margin-bottom: 16px;
  background: var(--danger-subtle); border: 1px solid var(--danger); border-radius: var(--radius-sm);
  font-size: 13px; color: var(--danger);
}
.error-icon {
  flex-shrink: 0; width: 22px; height: 22px; border-radius: 50%;
  background: var(--danger); color: white; font-weight: 700; font-size: 14px;
  display: flex; align-items: center; justify-content: center;
}
.error-body { flex: 1; display: flex; flex-direction: column; gap: 2px; }
.error-body strong { font-size: 13px; }
.error-body span { font-size: 12px; opacity: 0.8; word-break: break-all; }

@media (max-width: 768px) {
  .config-layout { flex-direction: column; }
  .config-nav { width: 100%; position: static; max-height: none; overflow: visible; padding: 10px; }
  .nav-section { display: inline; }
  .nav-section .nav-item { display: inline-flex; margin: 2px; }
  .field-label { width: 100px; font-size: 12px; }
  .modal { width: 95vw; max-width: 480px; }
}
</style>
