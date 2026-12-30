//! 配置默认值：一个字段一个函数，只给 serde 的 `default = "..."` 用
//!
//! 单独成文件，是因为它们是结构体的**附属品**：几百行 `fn default_xxx()` 夹在
//! 结构体中间时，想知道"配置长什么样"要先翻过一座常量山。
//!
//! 名字原样保留——serde 的 `default = "..."` 按名字解析，改名等于改线上的配置格式。

use super::*;

pub(super) fn default_frequency_penalty() -> f64 {
    2.0
}
pub(super) fn default_presence_penalty() -> f64 {
    1.0
}
pub(super) fn default_temperature() -> f64 {
    1.3
}
pub(super) fn default_top_p() -> f64 {
    0.1
}
pub(super) fn default_max_tokens() -> u32 {
    4096
}
pub(super) fn default_request_timeout() -> u64 {
    60
}
pub(super) fn default_analysis_max_tokens() -> u32 {
    10000
}
pub(super) fn default_analysis_temperature() -> f64 {
    0.3
}
pub(super) fn default_history_token_budget() -> usize {
    3000
}
pub(super) fn default_quote_after_messages() -> u32 {
    3
}
pub(super) fn default_max_history() -> usize {
    10
}
pub(super) fn default_batch_timeout() -> u64 {
    3500
}
pub(super) fn default_batch_max_wait() -> u64 {
    15000
}
pub(super) fn default_private_batch_timeout() -> u64 {
    1500
}
pub(super) fn default_private_batch_max_wait() -> u64 {
    8000
}
pub(super) fn default_called_batch_timeout() -> u64 {
    0
}
pub(super) fn default_called_batch_max_wait() -> u64 {
    0
}
pub(super) fn default_active_batch_timeout() -> u64 {
    2500
}
pub(super) fn default_active_batch_max_wait() -> u64 {
    12000
}
pub(super) fn default_max_typing_delay() -> u64 {
    4000
}
pub(super) fn default_reply_follow_up_secs() -> u64 {
    300
}
pub(super) fn default_action_descriptions() -> bool {
    false
}
pub(super) fn default_voice_max_rounds() -> u32 {
    3
}
pub(super) fn default_silence_cooldown_secs() -> u64 {
    90
}
pub(super) fn default_filter_shell_level() -> String {
    "standard".into()
}
pub(super) fn default_segment_minutes() -> u32 {
    5
}
pub(super) fn default_quota_segments() -> Vec<QuotaSegment> {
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
pub(super) fn default_log_level() -> String {
    "info".into()
}
pub(super) fn default_auto_summarize_threshold() -> usize {
    10
}
pub(super) fn default_working_memory_expire_hours() -> u64 {
    6
}
pub(super) fn default_forgetting_half_life_days() -> f64 {
    14.0
}
pub(super) fn default_forgetting_time_weight() -> f64 {
    0.2
}
pub(super) fn default_forgetting_similarity_weight() -> f64 {
    1.2
}
pub(super) fn default_forgetting_reinforcement_gain() -> f64 {
    0.5
}
pub(super) fn default_flashback_probability() -> f32 {
    0.05
}
pub(super) fn default_flashback_impact_threshold() -> f32 {
    6.0
}
pub(super) fn default_decay_delay() -> u64 {
    60
}
pub(super) fn default_affinity_threshold() -> f32 {
    3.0
}
pub(super) fn default_true() -> bool {
    true
}
pub(super) fn default_reminder_max_pending() -> usize {
    5
}
pub(super) fn default_reminder_min_lead() -> u64 {
    1
}
pub(super) fn default_reminder_min_gap() -> u64 {
    10
}
pub(super) fn default_reminder_daily_limit() -> u32 {
    20
}
pub(super) fn default_reminder_max_chars() -> usize {
    200
}
pub(super) fn default_quiet_start() -> u32 {
    23
}
pub(super) fn default_quiet_end() -> u32 {
    7
}
pub(super) fn default_check_interval() -> u64 {
    60
}
pub(super) fn default_private_proactive_interval() -> u64 {
    7200
}
pub(super) fn default_max_reply_chars() -> usize {
    30
}
pub(super) fn default_punctuation_style() -> String {
    "casual".into()
}
pub(super) fn default_vision_base_url() -> String {
    "https://api.deepseek.com".into()
}
pub(super) fn default_vision_model() -> String {
    "deepseek-flash".into()
}
pub(super) fn default_vision_max_image_bytes() -> usize {
    10 * 1024 * 1024
}
pub(super) fn default_vision_max_tokens() -> u32 {
    256
}
pub(super) fn default_embedding_base_url() -> String {
    "https://ark.cn-beijing.volces.com/api/v3".into()
}
pub(super) fn default_embedding_model() -> String {
    "doubao-embedding-vision-251215".into()
}
pub(super) fn default_msg_ok() -> String {
    "对话已开启，你可以开始聊天了。".into()
}
pub(super) fn default_msg_already() -> String {
    "对话已开启，无需重复操作。".into()
}
pub(super) fn default_forget_success() -> String {
    "已遗忘对话记录。".into()
}
pub(super) fn default_forget_fail() -> String {
    "没有找到对话记录。".into()
}
pub(super) fn default_sensitive_action() -> String {
    "block".into()
}
pub(super) fn default_output_action() -> String {
    "block".into()
}
pub(super) fn default_max_messages_per_minute() -> u32 {
    20
}
pub(super) fn default_max_messages_per_hour() -> u32 {
    200
}
pub(super) fn default_reputation_threshold() -> f32 {
    0.3
}
pub(super) fn default_auto_ban_threshold() -> u32 {
    10
}
pub(super) fn default_steal_emoji() -> bool {
    true
}
pub(super) fn default_max_reg_num() -> usize {
    64
}
pub(super) fn default_do_replace() -> bool {
    true
}
pub(super) fn default_battery_capacity() -> f32 {
    100.0
}
pub(super) fn default_battery_drain_rate() -> f32 {
    2.0
}
pub(super) fn default_battery_recharge_rate() -> f32 {
    0.5
}
pub(super) fn default_burnout_threshold() -> f32 {
    5.0
}
pub(super) fn default_burnout_recovery_mult() -> f32 {
    0.5
}
pub(super) fn default_circadian_amplitude() -> f32 {
    0.3
}
pub(super) fn default_circadian_phase_offset() -> f32 {
    0.0
}
pub(super) fn default_confirmation_bias() -> f32 {
    0.3
}
pub(super) fn default_mood_congruence() -> f32 {
    0.5
}
pub(super) fn default_anchoring_strength() -> f32 {
    0.3
}
pub(super) fn default_availability_heuristic() -> f32 {
    0.4
}
pub(super) fn default_base_typing_speed() -> f32 {
    5.0
}
pub(super) fn default_whim_probability() -> f32 {
    0.03
}
pub(super) fn default_opinion_drift_rate() -> f32 {
    0.01
}
pub(super) fn default_forgetting_rate() -> f32 {
    0.005
}
pub(super) fn default_association_jump_probability() -> f32 {
    0.05
}
/// 开口门限默认值——与 `mind::social::DEFAULT_SPEAK_GATE` 同源
pub(super) fn default_speak_gate() -> f32 {
    crate::mind::social::DEFAULT_SPEAK_GATE
}
pub(super) fn default_speech_base_url() -> String {
    "https://api.openai.com/v1".into()
}
pub(super) fn default_speech_model() -> String {
    "whisper-1".into()
}
pub(super) fn default_speech_timeout() -> u64 {
    45
}
pub(super) fn default_speech_max_audio_bytes() -> usize {
    20 * 1024 * 1024
}
pub(super) fn default_world_poll_interval() -> u64 {
    60
}
pub(super) fn default_world_watch_glance_secs() -> u64 {
    600
}
pub(super) fn default_poke_back_cooldown() -> u64 {
    30
}
pub(super) fn default_drift_level() -> String {
    "active".into()
}
pub(super) fn default_anchor_policy() -> String {
    "balanced".into()
}
pub(super) fn default_reaction_style() -> String {
    "natural".into()
}
pub(super) fn default_prompts() -> String {
    "default.txt".into()
}
pub(super) fn default_bot_name() -> String {
    "洛玖".into()
}
pub(super) fn default_log_retention_days() -> u32 {
    14
}
pub(super) fn default_admin_bind() -> String {
    "0.0.0.0".into()
}
pub(super) fn default_admin_port() -> u16 {
    17000
}