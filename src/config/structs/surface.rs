//! 视觉 / Embedding / 风格 / 文案 / 日志 / 后台配置
//!
//! 这一层是"对外露面"的旋钮：配错只会让某个功能不可用，不影响她的对话管线。

use super::defaults::*;
use super::*;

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

/// OpenAI 兼容语音转文字服务配置，默认关闭。
#[derive(Debug, Deserialize, Serialize, Clone)]
pub(crate) struct SpeechConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_speech_base_url")]
    pub base_url: String,
    #[serde(default = "default_speech_model")]
    pub model: String,
    #[serde(default = "default_speech_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_speech_max_audio_bytes")]
    pub max_audio_bytes: usize,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            base_url: default_speech_base_url(),
            model: default_speech_model(),
            timeout_secs: default_speech_timeout(),
            max_audio_bytes: default_speech_max_audio_bytes(),
        }
    }
}

impl SpeechConfig {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled && !self.api_key.trim().is_empty()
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

#[derive(Debug, Deserialize, Serialize, Clone)]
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

impl Default for Messages {
    fn default() -> Self {
        Self {
            start: StartStopMsg::default(),
            stop: StartStopMsg {
                success: "对话已停止。".into(),
                redo: "对话未开启，无需停止。".into(),
            },
            forget: ForgetMsg::default(),
            restart: StartStopMsg {
                success: "对话已重启。".into(),
                redo: "没有找到对话记录。".into(),
            },
        }
    }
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
    /// 监听地址：默认对局域网开放，只给本机用就填 127.0.0.1
    #[serde(default = "default_admin_bind")]
    pub bind: String,
    #[serde(default = "default_admin_port")]
    pub port: u16,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            bind: default_admin_bind(),
            port: 17000,
        }
    }
}