use serde::{Deserialize, Serialize};

// ── 顶层配置 ────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct Config {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_bot_name")]
    pub bot_name: String,
    #[serde(default = "default_prompts")]
    pub prompts: String,
    #[serde(default)]
    pub self_qq: u64,
    #[serde(default)]
    pub admin_qq: u64,
    /// 认定的人的 QQ 号（对这个人会有特殊的情感反应）
    #[serde(default)]
    pub darling_qq: u64,
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub conversation: ConversationConfig,
    #[serde(default)]
    pub memory: MemoryConfig,
    #[serde(default)]
    pub emotion: EmotionConfig,
    #[serde(default)]
    pub proactive: ProactiveConfig,
    #[serde(default)]
    pub style: StyleConfig,
    #[serde(default)]
    pub vision: VisionConfig,
    /// 联网搜索（默认关闭）：她的行动而非系统的自动补丁；
    /// 结果只作转述感官、永不进入她的记忆（方案书：搜索给她知识，不给她记忆）
    #[serde(default)]
    pub search: SearchConfig,
    /// 提醒：用户委托的一次性到点提醒（`提醒我:`）
    #[serde(default)]
    pub reminder: ReminderConfig,
    /// NapCat 通知：她感觉得到发生在她身上的事（目前是戳一戳）
    #[serde(default)]
    pub notice: NoticeConfig,
    #[serde(default)]
    pub embedding: EmbeddingConfig,
    #[serde(default)]
    pub messages: Messages,
    #[serde(default)]
    pub log: LogConfig,
    #[serde(default)]
    pub admin: AdminConfig,
    #[serde(default)]
    pub anti_injection: AntiInjectionConfig,
    #[serde(default)]
    pub quota: QuotaConfig,
    #[serde(default)]
    pub sticker: StickerConfig,
    /// 白名单：只允许这些用户使用私聊（为空则不限制）
    #[serde(default)]
    pub whitelist: Vec<u64>,
    /// 黑名单：禁止这些用户使用私聊（为空则不限制）
    #[serde(default)]
    pub blacklist: Vec<u64>,
    /// 默认开启私聊的用户列表（无需手动发送"开启对话"）
    #[serde(default)]
    pub auto_start_users: Vec<u64>,
    /// 默认开启群聊的群号列表（无需管理员手动发送"开启对话"）
    #[serde(default)]
    pub auto_start_groups: Vec<u64>,
    /// 人类化行为配置
    #[serde(default)]
    pub humanity: HumanityConfig,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct AiConfig {
    #[serde(default = "default_frequency_penalty")]
    pub frequency_penalty: f64,
    #[serde(default = "default_presence_penalty")]
    pub presence_penalty: f64,
    #[serde(default = "default_temperature")]
    pub temperature: f64,
    #[serde(default = "default_top_p")]
    pub top_p: f64,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_request_timeout")]
    pub request_timeout: u64,
    #[serde(default = "default_analysis_max_tokens")]
    pub analysis_max_tokens: u32,
    #[serde(default = "default_analysis_temperature")]
    pub analysis_temperature: f64,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            frequency_penalty: default_frequency_penalty(),
            presence_penalty: default_presence_penalty(),
            temperature: default_temperature(),
            top_p: default_top_p(),
            max_tokens: default_max_tokens(),
            request_timeout: default_request_timeout(),
            analysis_max_tokens: default_analysis_max_tokens(),
            analysis_temperature: default_analysis_temperature(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct ConversationConfig {
    #[serde(default = "default_max_history")]
    pub max_history: usize,
    /// 聚合静默窗口 (毫秒)：一个对话流安静这么久，就算"这段话说完了"，
    /// 整批一起交给她看一次，而不是每条消息各回一句
    #[serde(default = "default_batch_timeout")]
    pub batch_timeout_ms: u64,
    /// 聚合硬上限 (毫秒)：最老的一条等了这么久，哪怕还在刷屏也要先看一眼，
    /// 否则热闹的群里她会被一直拖着不开口
    #[serde(default = "default_batch_max_wait")]
    pub batch_max_wait_ms: u64,
    #[serde(default = "default_max_typing_delay")]
    pub max_typing_delay_ms: u64,
    #[serde(default = "default_reply_follow_up_secs")]
    pub reply_follow_up_secs: u64,
    /// 是否允许括号内的动作/表情描述，如"（笑了笑）"，默认 true
    #[serde(default = "default_action_descriptions")]
    pub action_descriptions: bool,
    /// 对同一用户的回复冷却时间 (秒)，防止连续回复刷屏，默认 15
    /// 群聊表达循环的最大轮数（工具调用轮次），默认 3
    #[serde(default = "default_voice_max_rounds")]
    pub voice_max_rounds: u32,
    /// 群聊沉默冷却 (秒)：她刚决定不说话后的重新评估间隔，默认 90
    #[serde(default = "default_silence_cooldown_secs")]
    pub silence_cooldown_secs: u64,
    /// 概率式中断：生成完、开口前若涌进大量新消息，按概率把到嘴边的话咽回去
    #[serde(default = "default_true")]
    pub interruption_enabled: bool,
    /// 滤壳分级：off（仅保留既有防注入）/ standard（记忆与内心入流前校验）/
    /// strict（同 standard，且任何命中一律拒收并隔离），默认 standard
    #[serde(default = "default_filter_shell_level")]
    pub filter_shell_level: String,
}

impl Default for ConversationConfig {
    fn default() -> Self {
        Self {
            max_history: default_max_history(),
            batch_timeout_ms: default_batch_timeout(),
            batch_max_wait_ms: default_batch_max_wait(),
            max_typing_delay_ms: default_max_typing_delay(),
            reply_follow_up_secs: default_reply_follow_up_secs(),
            action_descriptions: default_action_descriptions(),
            voice_max_rounds: default_voice_max_rounds(),
            silence_cooldown_secs: default_silence_cooldown_secs(),
            interruption_enabled: true,
            filter_shell_level: default_filter_shell_level(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct MemoryConfig {
    #[serde(default = "default_auto_summarize_threshold")]
    pub auto_summarize_threshold: usize,
    #[serde(default = "default_working_memory_expire_hours")]
    pub working_memory_expire_hours: u64,
    // 无状态遗忘曲线：遗忘是查询时的纯函数，检索即强化
    #[serde(default = "default_true")]
    pub forgetting_enabled: bool,
    #[serde(default = "default_forgetting_half_life_days")]
    pub forgetting_half_life_days: f64,
    #[serde(default = "default_forgetting_time_weight")]
    pub forgetting_time_weight: f64,
    #[serde(default = "default_forgetting_similarity_weight")]
    pub forgetting_similarity_weight: f64,
    #[serde(default = "default_forgetting_reinforcement_gain")]
    pub forgetting_reinforcement_gain: f64,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            auto_summarize_threshold: default_auto_summarize_threshold(),
            working_memory_expire_hours: default_working_memory_expire_hours(),
            forgetting_enabled: true,
            forgetting_half_life_days: default_forgetting_half_life_days(),
            forgetting_time_weight: default_forgetting_time_weight(),
            forgetting_similarity_weight: default_forgetting_similarity_weight(),
            forgetting_reinforcement_gain: default_forgetting_reinforcement_gain(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct EmotionConfig {
    #[serde(default = "default_decay_delay")]
    pub decay_delay_secs: u64,
    #[serde(default = "default_affinity_threshold")]
    pub affinity_threshold: f32,
}

impl Default for EmotionConfig {
    fn default() -> Self {
        Self {
            decay_delay_secs: default_decay_delay(),
            affinity_threshold: default_affinity_threshold(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct ProactiveConfig {
    #[serde(default = "default_quiet_start")]
    pub quiet_start: u32,
    #[serde(default = "default_quiet_end")]
    pub quiet_end: u32,
    #[serde(default = "default_check_interval")]
    pub check_interval: u64,
}

impl Default for ProactiveConfig {
    fn default() -> Self {
        Self {
            quiet_start: default_quiet_start(),
            quiet_end: default_quiet_end(),
            check_interval: default_check_interval(),
        }
    }
}

/// 联网搜索配置
///
/// 协议约定：POST `{"query": "..."}` 到 `api_url`（Bearer `api_key`），
/// 期望响应 `{"results": [{"title": "...", "snippet": "..."}]}`——
/// 任何能适配该形状的自建代理/搜索服务都可用。
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub(crate) struct SearchConfig {
    /// 是否开启 search_web 工具（默认关闭）
    #[serde(default)]
    pub enabled: bool,
    /// 搜索代理端点
    #[serde(default)]
    pub api_url: String,
    #[serde(default)]
    pub api_key: String,
}

/// 提醒配置
///
/// 提醒是用户的委托，不是她的行为：关掉等于这个命令不存在
/// （"提醒我…"回到普通对话，而不是得到一句功能说明）。
#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct ReminderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 每个会话最多攒几条未到点的提醒
    #[serde(default = "default_reminder_max_pending")]
    pub max_pending: usize,
    /// 最早提前多少分钟：「现在就提醒我」「每秒提醒我」在这里被拒
    #[serde(default = "default_reminder_min_lead")]
    pub min_lead_minutes: u64,
    /// 同一会话两条提醒至少隔多少分钟：防止把提醒刷成消息流
    #[serde(default = "default_reminder_min_gap")]
    pub min_gap_minutes: u64,
    /// 每个会话每天最多新建几条（跨零点按东八区）
    #[serde(default = "default_reminder_daily_limit")]
    pub daily_limit: u32,
    /// 单条内容字数上限：超长的多半不是提醒
    #[serde(default = "default_reminder_max_chars")]
    pub max_chars: usize,
}

impl Default for ReminderConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_pending: default_reminder_max_pending(),
            min_lead_minutes: default_reminder_min_lead(),
            min_gap_minutes: default_reminder_min_gap(),
            daily_limit: default_reminder_daily_limit(),
            max_chars: default_reminder_max_chars(),
        }
    }
}

/// NapCat 通知配置
///
/// 通知是"发生在她身上的事"，不是业务：戳一戳进她的感官，
/// 回戳是她的动作，因此可以单独关掉而不影响感觉。
#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct NoticeConfig {
    /// 被戳时戳回去（关掉只留下"被戳了"的感官）
    #[serde(default = "default_true")]
    pub poke_back: bool,
    /// 同一会话两次回戳的最小间隔（秒）：防止互相戳成刷屏
    #[serde(default = "default_poke_back_cooldown")]
    pub poke_back_cooldown_secs: u64,
}

fn default_poke_back_cooldown() -> u64 {
    30
}

impl Default for NoticeConfig {
    fn default() -> Self {
        Self {
            poke_back: default_true(),
            poke_back_cooldown_secs: default_poke_back_cooldown(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct VisionConfig {
    /// 使用主 API 的地址和密钥；默认关闭以兼容原来空密钥即禁用的配置。
    #[serde(default)]
    pub use_main_api: bool,
    /// 请求格式；auto 对 DeepSeek 使用 Chat Completions，其他地址沿用 Responses。
    #[serde(default)]
    pub api_format: VisionApiFormat,
    /// 图片细节级别。
    #[serde(default)]
    pub detail: VisionDetail,
    /// 单张内联图片上限；DeepSeek 最大 32 MiB。
    #[serde(default = "default_vision_max_image_bytes")]
    pub max_image_bytes: usize,
    /// 独立识图 API key，use_main_api=false 且为空则禁用识图功能。
    #[serde(default)]
    pub api_key: String,
    /// API base URL
    #[serde(default = "default_vision_base_url")]
    pub base_url: String,
    /// 识图模型
    #[serde(default = "default_vision_model")]
    pub model: String,
    /// 最大回复 token 数
    #[serde(default = "default_vision_max_tokens")]
    pub max_tokens: u32,
    /// 多模态统一记忆：把图片描述沉淀为文本记忆，与文字同一向量空间
    #[serde(default = "default_true")]
    pub memory_images: bool,
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self {
            use_main_api: false,
            api_format: VisionApiFormat::Auto,
            detail: VisionDetail::Auto,
            max_image_bytes: default_vision_max_image_bytes(),
            api_key: String::new(),
            base_url: default_vision_base_url(),
            model: default_vision_model(),
            max_tokens: default_vision_max_tokens(),
            memory_images: true,
        }
    }
}

impl VisionConfig {
    pub(crate) fn enabled(&self) -> bool {
        self.use_main_api || !self.api_key.trim().is_empty()
    }
}

#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VisionApiFormat {
    #[default]
    Auto,
    ChatCompletions,
    Responses,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VisionDetail {
    #[default]
    Auto,
    Low,
    High,
    Original,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct EmbeddingConfig {
    /// Embedding API key，为空则禁用 embedding
    #[serde(default)]
    pub api_key: String,
    /// API base URL
    #[serde(default = "default_embedding_base_url")]
    pub base_url: String,
    /// Embedding 模型
    #[serde(default = "default_embedding_model")]
    pub model: String,
}

impl Default for EmbeddingConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: default_embedding_base_url(),
            model: default_embedding_model(),
        }
    }
}

impl EmbeddingConfig {
    pub(crate) fn enabled(&self) -> bool {
        !self.api_key.is_empty()
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct StyleConfig {
    /// 单条回复最大字数，默认 30
    #[serde(default = "default_max_reply_chars")]
    pub max_reply_chars: usize,
    /// 是否省略主语 ("我觉得无聊" → "无聊")，默认 true
    #[serde(default = "default_true")]
    pub omit_subject: bool,
    /// 标点风格: "casual"(不加句号，用换行分隔) | "formal"(正常标点)，默认 "casual"
    #[serde(default = "default_punctuation_style")]
    pub punctuation_style: String,
}

impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            max_reply_chars: default_max_reply_chars(),
            omit_subject: true,
            punctuation_style: default_punctuation_style(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub(crate) struct Messages {
    #[serde(default)]
    pub start: StartStopMsg,
    #[serde(default)]
    pub stop: StartStopMsg,
    #[serde(default)]
    pub forget: ForgetMsg,
    #[serde(default)]
    pub restart: StartStopMsg,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct StartStopMsg {
    #[serde(default = "default_msg_ok")]
    pub success: String,
    #[serde(default = "default_msg_already")]
    pub redo: String,
}

impl Default for StartStopMsg {
    fn default() -> Self {
        Self {
            success: default_msg_ok(),
            redo: default_msg_already(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct ForgetMsg {
    #[serde(default = "default_forget_success")]
    pub success: String,
    #[serde(default = "default_forget_fail")]
    pub fail: String,
}

impl Default for ForgetMsg {
    fn default() -> Self {
        Self {
            success: default_forget_success(),
            fail: default_forget_fail(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct LogConfig {
    /// 是否启用日志文件输出，默认 true
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 日志级别: "debug" | "info" | "warn" | "error"，默认 "info"
    #[serde(default = "default_log_level")]
    pub level: String,
    /// 滚动日志保留天数：超过这个天数没有写入的 `ai_chat.log.*` 会在周期维护里被删除；
    /// 0 表示不自动清理（保留全部历史）
    #[serde(default = "default_log_retention_days")]
    pub retention_days: u32,
}

fn default_log_retention_days() -> u32 {
    14
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            level: default_log_level(),
            retention_days: default_log_retention_days(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct AdminConfig {
    #[serde(default)]
    pub token: String,
    #[serde(default = "default_admin_port")]
    pub port: u16,
}

fn default_admin_port() -> u16 {
    17000
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            port: 17000,
        }
    }
}

// ── 防注入配置 ────────────────────────────────────────────────────
// 注意：防注入系统始终开启，不可关闭

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub(crate) struct AntiInjectionConfig {
    /// 输入层配置
    #[serde(default)]
    pub input: InputFilterConfig,
    /// 输出层配置
    #[serde(default)]
    pub output: OutputFilterConfig,
    /// 行为层配置
    #[serde(default)]
    pub behavior: BehaviorConfig,
    /// 检测白名单：这些用户仍会进行防注入检测，但不会被封禁（记录违规但不执行 Ban/SilentBan）
    #[serde(default)]
    pub detection_whitelist: Vec<u64>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct InputFilterConfig {
    /// 敏感内容处理方式: "replace" | "block"
    /// 最低等级为 "replace"，可配置为 "block"
    #[serde(default = "default_sensitive_action")]
    pub sensitive_action: String,
}

impl Default for InputFilterConfig {
    fn default() -> Self {
        Self {
            sensitive_action: "block".to_string(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct OutputFilterConfig {
    /// 检测到问题时的处理: "replace" | "block"
    /// 最低等级为 "replace"，可配置为 "block"
    #[serde(default = "default_output_action")]
    pub action: String,
}

impl Default for OutputFilterConfig {
    fn default() -> Self {
        Self {
            action: "block".to_string(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct BehaviorConfig {
    /// 是否启用频率限制
    #[serde(default = "default_true")]
    pub rate_limit: bool,
    /// 每分钟最大消息数
    #[serde(default = "default_max_messages_per_minute")]
    pub max_messages_per_minute: u32,
    /// 每小时最大消息数
    #[serde(default = "default_max_messages_per_hour")]
    pub max_messages_per_hour: u32,
    /// 信誉分数阈值 (低于此值则限制)
    #[serde(default = "default_reputation_threshold")]
    pub reputation_threshold: f32,
    /// 是否启用自动封禁（仍要求多次高严重度证据）
    #[serde(default = "default_true")]
    pub auto_ban: bool,
    /// 自动封禁阈值（总违规次数；同时要求至少 3 次高严重度）
    #[serde(default = "default_auto_ban_threshold")]
    pub auto_ban_threshold: u32,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        Self {
            rate_limit: true,
            max_messages_per_minute: 20,
            max_messages_per_hour: 200,
            reputation_threshold: 0.3,
            auto_ban: true,
            auto_ban_threshold: 10,
        }
    }
}

// ── 配额配置 ────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Clone, Serialize)]
pub(crate) struct QuotaConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_segment_minutes")]
    pub segment_minutes: u32,
    #[serde(default = "default_quota_segments")]
    pub segments: Vec<QuotaSegment>,
}

#[derive(Debug, Deserialize, Clone, Serialize)]
pub(crate) struct QuotaSegment {
    pub start_hour: u32,
    pub end_hour: u32,
    pub max_replies: u32,
}

impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            segment_minutes: default_segment_minutes(),
            segments: default_quota_segments(),
        }
    }
}

// ── 人类化行为配置 ──────────────────────────────────────────────

/// 注意力漂移：发散到什么程度、要不要回到正题、短反应怎么开头
///
/// 三个字段都是**档位名**，合法值见 `defaults/attention_drift.prompt`；
/// 写错了不会报错，会回落到默认档位（prompt 缺失应当表现为"这一层
/// 没有内容"，不该让整条回复路径消失）。
#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct AttentionDriftConfig {
    /// 漂移档位：subtle / active / scattered / wild
    #[serde(default = "default_drift_level")]
    pub drift_level: String,
    /// 回钩策略：strict / balanced / loose
    #[serde(default = "default_anchor_policy")]
    pub anchor_policy: String,
    /// 短反应风格：reserved / natural / lively
    #[serde(default = "default_reaction_style")]
    pub reaction_style: String,
}

impl Default for AttentionDriftConfig {
    fn default() -> Self {
        Self {
            drift_level: default_drift_level(),
            anchor_policy: default_anchor_policy(),
            reaction_style: default_reaction_style(),
        }
    }
}

fn default_drift_level() -> String {
    "active".into()
}
fn default_anchor_policy() -> String {
    "balanced".into()
}
fn default_reaction_style() -> String {
    "natural".into()
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct HumanityConfig {
    // 社交电量
    #[serde(default = "default_true")]
    pub social_battery_enabled: bool,
    #[serde(default = "default_battery_capacity")]
    pub battery_capacity: f32,
    #[serde(default = "default_battery_drain_rate")]
    pub battery_drain_rate: f32,
    #[serde(default = "default_battery_recharge_rate")]
    pub battery_recharge_rate: f32,
    #[serde(default = "default_burnout_threshold")]
    pub burnout_threshold: f32,
    #[serde(default = "default_burnout_recovery_mult")]
    pub burnout_recovery_mult: f32,

    // 昼夜节律
    #[serde(default = "default_true")]
    pub circadian_enabled: bool,
    #[serde(default = "default_circadian_amplitude")]
    pub circadian_amplitude: f32,
    #[serde(default = "default_circadian_phase_offset")]
    pub circadian_phase_offset: f32,

    // 认知偏差
    #[serde(default = "default_true")]
    pub cognitive_biases_enabled: bool,
    #[serde(default)]
    pub cognitive_biases: CognitiveBiasesConfig,

    // 注意力
    #[serde(default = "default_true")]
    pub attention_enabled: bool,

    // 注意力漂移：人会被新鲜、好笑、反差强或熟悉的东西勾走
    #[serde(default = "default_true")]
    pub attention_drift_enabled: bool,
    #[serde(default)]
    pub attention_drift: AttentionDriftConfig,

    // 变速回复
    #[serde(default = "default_true")]
    pub response_timing_enabled: bool,
    #[serde(default = "default_base_typing_speed")]
    pub base_typing_speed: f32,

    // 不可预测性
    #[serde(default = "default_true")]
    pub unpredictability_enabled: bool,
    #[serde(default = "default_whim_probability")]
    pub whim_probability: f32,
    #[serde(default = "default_opinion_drift_rate")]
    pub opinion_drift_rate: f32,
    #[serde(default = "default_forgetting_rate")]
    pub forgetting_rate: f32,
    #[serde(default = "default_association_jump_probability")]
    pub association_jump_probability: f32,

    // 回复人性扰动（已移除：随机口头禅、感叹号手术、句子截断、错别字注入）
    // 表达的自然感由表达管线本身负责

    // PTSD 式闪回：情绪冲击极强的记忆被眼前字眼勾起时，以小概率突现
    #[serde(default = "default_flashback_probability")]
    pub flashback_probability: f32,
    #[serde(default = "default_flashback_impact_threshold")]
    pub flashback_impact_threshold: f32,

    // 愿望系统：她自己想要什么（目标 + 想法，睡前整理时自主生成）
    #[serde(default = "default_true")]
    pub wish_enabled: bool,

    // 信息觅食：群消息全量入流，但"坐下来细看"是回神时她自己的动作
    #[serde(default = "default_true")]
    pub foraging_enabled: bool,

    /// 开口门限：批次"开口势"低于它就不叫醒她（@/叫名字/危机不受此限）
    ///
    /// 默认值由 2026-09-16~18 的真实分数分布标定（见 mind/social.rs）。
    /// 调高 → 更安静、更省调用；调低 → 更容易插话。
    #[serde(default = "default_speak_gate")]
    pub speak_gate: f32,
}

impl Default for HumanityConfig {
    fn default() -> Self {
        Self {
            social_battery_enabled: true,
            battery_capacity: default_battery_capacity(),
            battery_drain_rate: default_battery_drain_rate(),
            battery_recharge_rate: default_battery_recharge_rate(),
            burnout_threshold: default_burnout_threshold(),
            burnout_recovery_mult: default_burnout_recovery_mult(),
            circadian_enabled: true,
            circadian_amplitude: default_circadian_amplitude(),
            circadian_phase_offset: default_circadian_phase_offset(),
            cognitive_biases_enabled: true,
            cognitive_biases: CognitiveBiasesConfig::default(),
            attention_enabled: true,
            attention_drift_enabled: true,
            attention_drift: AttentionDriftConfig::default(),
            response_timing_enabled: true,
            base_typing_speed: default_base_typing_speed(),
            unpredictability_enabled: true,
            whim_probability: default_whim_probability(),
            opinion_drift_rate: default_opinion_drift_rate(),
            forgetting_rate: default_forgetting_rate(),
            association_jump_probability: default_association_jump_probability(),
            flashback_probability: default_flashback_probability(),
            flashback_impact_threshold: default_flashback_impact_threshold(),
            wish_enabled: true,
            foraging_enabled: true,
            speak_gate: default_speak_gate(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct CognitiveBiasesConfig {
    #[serde(default = "default_confirmation_bias")]
    pub confirmation_bias: f32,
    #[serde(default = "default_mood_congruence")]
    pub mood_congruence: f32,
    #[serde(default = "default_anchoring_strength")]
    pub anchoring_strength: f32,
    #[serde(default = "default_availability_heuristic")]
    pub availability_heuristic: f32,
}

impl Default for CognitiveBiasesConfig {
    fn default() -> Self {
        Self {
            confirmation_bias: default_confirmation_bias(),
            mood_congruence: default_mood_congruence(),
            anchoring_strength: default_anchoring_strength(),
            availability_heuristic: default_availability_heuristic(),
        }
    }
}

// ── 默认值 ──────────────────────────────────────────────────────

pub(super) fn default_prompts() -> String {
    "default.txt".into()
}
pub(super) fn default_bot_name() -> String {
    "洛玖".into()
}
fn default_frequency_penalty() -> f64 {
    2.0
}
fn default_presence_penalty() -> f64 {
    1.0
}
fn default_temperature() -> f64 {
    1.3
}
fn default_top_p() -> f64 {
    0.1
}
fn default_max_tokens() -> u32 {
    4096
}
fn default_request_timeout() -> u64 {
    60
}
fn default_analysis_max_tokens() -> u32 {
    10000
}
fn default_analysis_temperature() -> f64 {
    0.3
}
fn default_max_history() -> usize {
    10
}
fn default_batch_timeout() -> u64 {
    3500
}
fn default_batch_max_wait() -> u64 {
    15000
}
fn default_max_typing_delay() -> u64 {
    4000
}
fn default_reply_follow_up_secs() -> u64 {
    300
}
fn default_action_descriptions() -> bool {
    false
}
fn default_voice_max_rounds() -> u32 {
    3
}
fn default_silence_cooldown_secs() -> u64 {
    90
}
fn default_filter_shell_level() -> String {
    "standard".into()
}
fn default_segment_minutes() -> u32 {
    5
}
fn default_quota_segments() -> Vec<QuotaSegment> {
    vec![
        QuotaSegment {
            start_hour: 0,
            end_hour: 6,
            max_replies: 5,
        },
        QuotaSegment {
            start_hour: 6,
            end_hour: 8,
            max_replies: 20,
        },
        QuotaSegment {
            start_hour: 8,
            end_hour: 10,
            max_replies: 30,
        },
        QuotaSegment {
            start_hour: 10,
            end_hour: 14,
            max_replies: 50,
        },
        QuotaSegment {
            start_hour: 14,
            end_hour: 16,
            max_replies: 10,
        },
        QuotaSegment {
            start_hour: 16,
            end_hour: 20,
            max_replies: 20,
        },
        QuotaSegment {
            start_hour: 20,
            end_hour: 24,
            max_replies: 10,
        },
    ]
}
fn default_log_level() -> String {
    "info".into()
}
fn default_auto_summarize_threshold() -> usize {
    10
}
fn default_working_memory_expire_hours() -> u64 {
    6
}
fn default_forgetting_half_life_days() -> f64 {
    14.0
}
fn default_forgetting_time_weight() -> f64 {
    0.2
}
fn default_forgetting_similarity_weight() -> f64 {
    1.2
}
fn default_forgetting_reinforcement_gain() -> f64 {
    0.5
}
fn default_flashback_probability() -> f32 {
    0.05
}
fn default_flashback_impact_threshold() -> f32 {
    6.0
}
fn default_decay_delay() -> u64 {
    60
}
fn default_affinity_threshold() -> f32 {
    3.0
}
fn default_true() -> bool {
    true
}
fn default_reminder_max_pending() -> usize {
    5
}
fn default_reminder_min_lead() -> u64 {
    1
}
fn default_reminder_min_gap() -> u64 {
    10
}
fn default_reminder_daily_limit() -> u32 {
    20
}
fn default_reminder_max_chars() -> usize {
    200
}
fn default_quiet_start() -> u32 {
    23
}
fn default_quiet_end() -> u32 {
    7
}
fn default_check_interval() -> u64 {
    60
}
fn default_max_reply_chars() -> usize {
    30
}
fn default_punctuation_style() -> String {
    "casual".into()
}
fn default_vision_base_url() -> String {
    "https://api.deepseek.com".into()
}
fn default_vision_model() -> String {
    "deepseek-flash".into()
}
fn default_vision_max_image_bytes() -> usize {
    10 * 1024 * 1024
}
fn default_vision_max_tokens() -> u32 {
    256
}
fn default_embedding_base_url() -> String {
    "https://ark.cn-beijing.volces.com/api/v3".into()
}
fn default_embedding_model() -> String {
    "doubao-embedding-vision-251215".into()
}
fn default_msg_ok() -> String {
    "好的".into()
}
fn default_msg_already() -> String {
    "已经开启啦".into()
}
fn default_forget_success() -> String {
    "已遗忘对话记录".into()
}
fn default_forget_fail() -> String {
    "没有找到对话记录".into()
}
fn default_sensitive_action() -> String {
    "block".into()
}
fn default_output_action() -> String {
    "block".into()
}
fn default_max_messages_per_minute() -> u32 {
    20
}
fn default_max_messages_per_hour() -> u32 {
    200
}
fn default_reputation_threshold() -> f32 {
    0.3
}
fn default_auto_ban_threshold() -> u32 {
    10
}
fn default_steal_emoji() -> bool {
    true
}
fn default_max_reg_num() -> usize {
    64
}
fn default_do_replace() -> bool {
    true
}
fn default_battery_capacity() -> f32 {
    100.0
}
fn default_battery_drain_rate() -> f32 {
    2.0
}
fn default_battery_recharge_rate() -> f32 {
    0.5
}
fn default_burnout_threshold() -> f32 {
    5.0
}
fn default_burnout_recovery_mult() -> f32 {
    0.5
}
fn default_circadian_amplitude() -> f32 {
    0.3
}
fn default_circadian_phase_offset() -> f32 {
    0.0
}
fn default_confirmation_bias() -> f32 {
    0.3
}
fn default_mood_congruence() -> f32 {
    0.5
}
fn default_anchoring_strength() -> f32 {
    0.3
}
fn default_availability_heuristic() -> f32 {
    0.4
}
fn default_base_typing_speed() -> f32 {
    5.0
}
fn default_whim_probability() -> f32 {
    0.03
}
fn default_opinion_drift_rate() -> f32 {
    0.01
}
fn default_forgetting_rate() -> f32 {
    0.005
}
fn default_association_jump_probability() -> f32 {
    0.05
}
/// 开口门限默认值——与 `mind::social::DEFAULT_SPEAK_GATE` 同源
fn default_speak_gate() -> f32 {
    crate::mind::social::DEFAULT_SPEAK_GATE
}

/// 表情包配置
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct StickerConfig {
    /// 是否开启自动收集表情包（steal_emoji）
    #[serde(default = "default_steal_emoji")]
    pub steal_emoji: bool,
    /// 非内置表情包最大注册数量
    #[serde(default = "default_max_reg_num")]
    pub max_reg_num: usize,
    /// 超过最大数量时是否自动替换（淘汰最不常用的）
    #[serde(default = "default_do_replace")]
    pub do_replace: bool,
}

impl Default for StickerConfig {
    fn default() -> Self {
        Self {
            steal_emoji: default_steal_emoji(),
            max_reg_num: default_max_reg_num(),
            do_replace: default_do_replace(),
        }
    }
}
