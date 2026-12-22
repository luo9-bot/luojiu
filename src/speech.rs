//! OpenAI 兼容语音转文字服务。
//!
//! NapCat 文件读取、受限后台队列、转写与主循环回填都在本模块串起来。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use serde_json::Value;
use tracing::{debug, warn};

use crate::config;
use crate::util::MutexExt;

mod provider;
use provider::{SpeechError, safe_filename, transcribe_audio_bytes};

const SPEECH_QUEUE_CAPACITY: usize = 32;
const SPEECH_RESULT_CAPACITY: usize = SPEECH_QUEUE_CAPACITY + 2;
const SPEECH_WORKERS: usize = 2;
const MAX_PENDING_PER_CONVERSATION: usize = 2;
const NAPCAT_RECORD_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TRANSCRIPT_CHARS: usize = 1_000;
const MAX_RECORD_REFERENCE_CHARS: usize = 2_048;

type SpeechKey = (u64, u64, i64);
type ConversationKey = (u64, u64);

enum IncomingMessage {
    Group {
        group_id: u64,
        user_id: u64,
        message_id: i64,
        nickname: Option<String>,
        card: Option<String>,
        message: String,
        arrived_at_ms: u64,
    },
    Private {
        user_id: u64,
        message_id: i64,
        nickname: Option<String>,
        card: Option<String>,
        message: String,
        arrived_at_ms: u64,
    },
}

impl IncomingMessage {
    fn body(&self) -> &str {
        match self {
            Self::Group { message, .. } | Self::Private { message, .. } => message,
        }
    }

    fn conversation_key(&self) -> ConversationKey {
        match self {
            Self::Group {
                group_id, user_id, ..
            } => (*group_id, *user_id),
            Self::Private { user_id, .. } => (0, *user_id),
        }
    }

    fn speech_key(&self) -> SpeechKey {
        match self {
            Self::Group {
                group_id,
                user_id,
                message_id,
                ..
            } => (*group_id, *user_id, *message_id),
            Self::Private {
                user_id,
                message_id,
                ..
            } => (0, *user_id, *message_id),
        }
    }

    fn message_ref(&self) -> crate::recall::MessageRef {
        let (group_id, _, message_id) = self.speech_key();
        crate::recall::MessageRef::group(group_id, message_id)
    }

    fn user_id(&self) -> u64 {
        match self {
            Self::Group { user_id, .. } | Self::Private { user_id, .. } => *user_id,
        }
    }

    fn with_transcripts(self, transcripts: &[Option<String>]) -> Self {
        let body = replace_record_segments(self.body(), transcripts);
        match self {
            Self::Group {
                group_id,
                user_id,
                message_id,
                nickname,
                card,
                arrived_at_ms,
                ..
            } => Self::Group {
                group_id,
                user_id,
                message_id,
                nickname,
                card,
                message: body,
                arrived_at_ms,
            },
            Self::Private {
                user_id,
                message_id,
                nickname,
                card,
                arrived_at_ms,
                ..
            } => Self::Private {
                user_id,
                message_id,
                nickname,
                card,
                message: body,
                arrived_at_ms,
            },
        }
    }

    fn dispatch(self) {
        match self {
            Self::Group {
                group_id,
                user_id,
                message_id,
                nickname,
                card,
                message,
                arrived_at_ms,
            } => crate::conversation::handle_group_msg(
                group_id,
                user_id,
                message_id,
                nickname.as_deref(),
                card.as_deref(),
                &message,
                arrived_at_ms,
            ),
            Self::Private {
                user_id,
                message_id,
                nickname,
                card,
                message,
                arrived_at_ms,
            } => crate::conversation::handle_private_msg(
                user_id,
                message_id,
                nickname.as_deref(),
                card.as_deref(),
                &message,
                arrived_at_ms,
            ),
        }
    }
}

struct SpeechJob {
    message: IncomingMessage,
    files: Vec<Option<String>>,
}

struct SpeechCompletion {
    message: IncomingMessage,
    transcripts: Vec<Option<String>>,
}

struct SpeechRuntime {
    jobs: SyncSender<SpeechJob>,
    completions: Mutex<Receiver<SpeechCompletion>>,
}

#[derive(Default)]
struct PendingSpeech {
    by_conversation: HashMap<ConversationKey, usize>,
    messages: HashSet<SpeechKey>,
    cancelled: HashSet<SpeechKey>,
}

static RUNTIME: OnceLock<SpeechRuntime> = OnceLock::new();
static PENDING: OnceLock<Mutex<PendingSpeech>> = OnceLock::new();

/// 初始化有界的语音转写队列。
pub(crate) fn init() {
    let (job_tx, job_rx) = mpsc::sync_channel(SPEECH_QUEUE_CAPACITY);
    let (completion_tx, completion_rx) = mpsc::sync_channel(SPEECH_RESULT_CAPACITY);
    if RUNTIME
        .set(SpeechRuntime {
            jobs: job_tx,
            completions: Mutex::new(completion_rx),
        })
        .is_err()
    {
        return;
    }

    let receiver = Arc::new(Mutex::new(job_rx));
    for _ in 0..SPEECH_WORKERS {
        let receiver = Arc::clone(&receiver);
        let completion_tx = completion_tx.clone();
        crate::logging::spawn(move || speech_worker(receiver, completion_tx));
    }
}

/// 群聊语音先进入后台转写；未启用、无可读语音或队列繁忙时返回 false，由原消息路径接手。
pub(crate) fn handoff_group(
    group_id: u64,
    user_id: u64,
    message_id: i64,
    nickname: Option<&str>,
    card: Option<&str>,
    message: &str,
    arrived_at_ms: u64,
) -> bool {
    let Some(files) = prepare_handoff(group_id, user_id, message) else {
        return false;
    };
    enqueue(
        IncomingMessage::Group {
            group_id,
            user_id,
            message_id,
            nickname: nickname.map(str::to_owned),
            card: card.map(str::to_owned),
            message: message.to_owned(),
            arrived_at_ms,
        },
        files,
    )
}

/// 私聊语音先进入后台转写；未启用、无可读语音或队列繁忙时返回 false，由原消息路径接手。
pub(crate) fn handoff_private(
    user_id: u64,
    message_id: i64,
    nickname: Option<&str>,
    card: Option<&str>,
    message: &str,
    arrived_at_ms: u64,
) -> bool {
    let Some(files) = prepare_handoff(0, user_id, message) else {
        return false;
    };
    enqueue(
        IncomingMessage::Private {
            user_id,
            message_id,
            nickname: nickname.map(str::to_owned),
            card: card.map(str::to_owned),
            message: message.to_owned(),
            arrived_at_ms,
        },
        files,
    )
}

fn prepare_handoff(group_id: u64, user_id: u64, message: &str) -> Option<Vec<Option<String>>> {
    let cfg = config::get();
    if !cfg.speech.enabled()
        || (cfg.self_qq > 0 && cfg.self_qq == user_id)
        || message.trim().starts_with("[自动回复]")
    {
        return None;
    }
    if !message.contains("[CQ:record") {
        return None;
    }
    let files = record_files(message);
    if !files.iter().any(Option::is_some) {
        return None;
    }
    if group_id > 0 {
        if !crate::gate_read(|gate| gate.is_group_active(group_id) && !gate.is_blacklisted(user_id))
        {
            return None;
        }
    } else {
        if !crate::gate_read(|gate| gate.is_private_active(user_id)) {
            return None;
        }
        let cfg = config::get();
        if !crate::is_admin(user_id)
            && ((!cfg.whitelist.is_empty() && !cfg.whitelist.contains(&user_id))
                || crate::gate_read(|gate| gate.is_blacklisted(user_id)))
        {
            return None;
        }
    }
    Some(files)
}

fn enqueue(message: IncomingMessage, files: Vec<Option<String>>) -> bool {
    let Some(runtime) = RUNTIME.get() else {
        return false;
    };

    let conversation = message.conversation_key();
    {
        let pending = PENDING
            .get_or_init(|| Mutex::new(PendingSpeech::default()))
            .lock_recover();
        if pending
            .by_conversation
            .get(&conversation)
            .copied()
            .unwrap_or_default()
            >= MAX_PENDING_PER_CONVERSATION
        {
            warn!(
                user_id = message.user_id(),
                "speech: 同一会话的转写任务已满，暂按语音消息处理"
            );
            return false;
        }
    }
    let job = SpeechJob { message, files };
    let key = job.message.speech_key();
    let message_ref = job.message.message_ref();
    let owner = job.message.user_id();
    let no_quotes = |_: i64| None::<crate::conversation::perception::QuotedMessage>;
    let placeholder = crate::conversation::perception::brief(job.message.body(), &no_quotes);
    match runtime.jobs.try_send(job) {
        Ok(()) => {
            let mut pending = PENDING
                .get_or_init(|| Mutex::new(PendingSpeech::default()))
                .lock_recover();
            *pending.by_conversation.entry(conversation).or_default() += 1;
            if key.2 != 0 {
                pending.messages.insert(key);
            }
            drop(pending);
            crate::recall::note(message_ref, owner, 0, &placeholder);
            true
        }
        Err(TrySendError::Full(job)) => {
            warn!(
                user_id = job.message.user_id(),
                "speech: 转写队列已满，暂按语音消息处理"
            );
            false
        }
        Err(TrySendError::Disconnected(job)) => {
            warn!(
                user_id = job.message.user_id(),
                "speech: 转写队列已停止，暂按语音消息处理"
            );
            false
        }
    }
}

/// 待转写期间暂停该会话的批次；仍允许其它会话继续处理。
pub(crate) fn is_pending(group_id: u64, user_id: u64) -> bool {
    PENDING
        .get_or_init(|| Mutex::new(PendingSpeech::default()))
        .lock_recover()
        .by_conversation
        .contains_key(&(group_id, user_id))
}

/// 撤回通知到达时取消尚未回填的语音消息。
pub(crate) fn cancel_recalled(recalled: &crate::recall::Recalled) {
    let key = (
        recalled.message.group_id,
        recalled.owner,
        recalled.message.message_id,
    );
    let mut pending = PENDING
        .get_or_init(|| Mutex::new(PendingSpeech::default()))
        .lock_recover();
    if pending.messages.contains(&key) {
        pending.cancelled.insert(key);
    }
}

/// 主循环每拍最多回填一条，保持所有会话状态仍由主循环线程写入。
pub(crate) fn drain_ready() {
    let Some(runtime) = RUNTIME.get() else {
        return;
    };
    let completion = match runtime.completions.lock_recover().try_recv() {
        Ok(completion) => completion,
        Err(TryRecvError::Empty | TryRecvError::Disconnected) => return,
    };
    let key = completion.message.speech_key();
    let conversation = completion.message.conversation_key();
    let _release = PendingRelease { key, conversation };
    if is_cancelled(key) {
        debug!(
            user_id = key.1,
            message_id = key.2,
            "speech: 已撤回的语音转写结果已丢弃"
        );
        return;
    }
    completion
        .message
        .with_transcripts(&completion.transcripts)
        .dispatch();
}

struct PendingRelease {
    key: SpeechKey,
    conversation: ConversationKey,
}

impl Drop for PendingRelease {
    fn drop(&mut self) {
        let mut pending = PENDING
            .get_or_init(|| Mutex::new(PendingSpeech::default()))
            .lock_recover();
        pending.messages.remove(&self.key);
        pending.cancelled.remove(&self.key);
        if let Some(count) = pending.by_conversation.get_mut(&self.conversation) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                pending.by_conversation.remove(&self.conversation);
            }
        }
    }
}

fn is_cancelled(key: SpeechKey) -> bool {
    let tracked = {
        let pending = PENDING
            .get_or_init(|| Mutex::new(PendingSpeech::default()))
            .lock_recover();
        if pending.cancelled.contains(&key) {
            return true;
        }
        pending.messages.contains(&key)
    };
    tracked
        && key.2 != 0
        && crate::recall::quoted(crate::recall::MessageRef::group(key.0, key.2)).is_none()
}

fn speech_worker(
    receiver: Arc<Mutex<Receiver<SpeechJob>>>,
    completion_tx: SyncSender<SpeechCompletion>,
) {
    while crate::shutdown::is_running() {
        let next = receiver
            .lock_recover()
            .recv_timeout(Duration::from_millis(50));
        let job = match next {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let key = job.message.speech_key();
        let transcripts = if is_cancelled(key) {
            vec![None; job.files.len()]
        } else {
            job.files
                .iter()
                .map(|file| {
                    file.as_deref()
                        .and_then(|file| transcribe_record(file, job.message.user_id()))
                })
                .collect()
        };
        if completion_tx
            .send(SpeechCompletion {
                message: job.message,
                transcripts,
            })
            .is_err()
        {
            return;
        }
    }
}

fn record_files(message: &str) -> Vec<Option<String>> {
    luo9_sdk::segment::from_cq(message)
        .into_iter()
        .filter(|segment| segment.kind == "record")
        .map(|segment| {
            segment
                .data
                .get("file")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|file| {
                    !file.is_empty()
                        && file.chars().count() <= MAX_RECORD_REFERENCE_CHARS
                        && !file.chars().any(char::is_control)
                })
                .map(str::to_owned)
        })
        .collect()
}

fn replace_record_segments(message: &str, transcripts: &[Option<String>]) -> String {
    let mut record_index = 0;
    luo9_sdk::segment::from_cq(message)
        .into_iter()
        .map(|segment| {
            if segment.kind != "record" {
                return segment.to_cq();
            }
            let transcript = transcripts.get(record_index).and_then(Option::as_ref);
            record_index += 1;
            match transcript {
                Some(text) => luo9_sdk::segment::text(format!("[语音转写] {text}")).to_cq(),
                None => segment.to_cq(),
            }
        })
        .collect()
}

fn transcribe_record(file: &str, user_id: u64) -> Option<String> {
    let data = match luo9_sdk::napcat::ApiClient::new(NAPCAT_RECORD_TIMEOUT).get_record(file, "mp3")
    {
        Ok(data) => data,
        Err(_) => {
            warn!(user_id, "speech: NapCat 获取语音失败，保留语音占位");
            return None;
        }
    };
    let limit = config::get().speech.max_audio_bytes;
    let (audio, filename) = match record_bytes(&data, limit) {
        Ok(audio) => audio,
        Err(error) => {
            warn!(
                user_id,
                error_kind = speech_error_kind(&error),
                "speech: 读取语音失败，保留语音占位"
            );
            return None;
        }
    };
    let transcript = match transcribe_audio_bytes(&audio, &filename) {
        Ok(transcript) => transcript,
        Err(error) => {
            warn!(
                user_id,
                error_kind = speech_error_kind(&error),
                "speech: ASR 转写失败，保留语音占位"
            );
            return None;
        }
    };
    let collapsed = transcript.split_whitespace().collect::<Vec<_>>().join(" ");
    let transcript = crate::util::truncate_with_ellipsis(&collapsed, MAX_TRANSCRIPT_CHARS);
    if transcript.is_empty() {
        return None;
    }
    if !crate::anti_injection::check_memory_entry(&transcript).passed {
        crate::mind::security::log_event(user_id, "speech_transcription", "rejected", &transcript);
        warn!(user_id, "speech: 转写文本未通过防注入检查，保留语音占位");
        return None;
    }
    Some(transcript)
}

fn speech_error_kind(error: &SpeechError) -> &'static str {
    match error {
        SpeechError::Disabled => "未启用",
        SpeechError::TooLarge { .. } => "超过音频大小上限",
        SpeechError::EmptyAudio => "音频为空",
        SpeechError::Http(_) => "服务请求失败",
        SpeechError::InvalidResponse(_) => "服务响应格式错误",
        SpeechError::NoTranscript => "没有转写文本",
    }
}

fn record_bytes(data: &Value, max_bytes: usize) -> Result<(Vec<u8>, String), SpeechError> {
    let file = data.get("file").and_then(Value::as_str).unwrap_or("");
    let filename = resource_filename(file);
    if let Some(encoded) = data.get("base64").and_then(Value::as_str) {
        return decode_audio(encoded, &filename, max_bytes);
    }
    if file.starts_with("base64://") {
        return decode_audio(file, &filename, max_bytes);
    }
    if is_http_url(file) {
        return download_audio(file, filename, max_bytes);
    }
    if let Some(path) = local_file_path(file)
        && path.is_file()
    {
        return read_audio_file(&path, max_bytes);
    }

    if let Some(url) = data.get("url").and_then(Value::as_str) {
        if url.starts_with("base64://") {
            return decode_audio(url, "voice.mp3", max_bytes);
        }
        if is_http_url(url) {
            return download_audio(url, resource_filename(url), max_bytes);
        }
        if let Some(path) = local_file_path(url)
            && path.is_file()
        {
            return read_audio_file(&path, max_bytes);
        }
    }

    Err(SpeechError::Http("NapCat 没有返回可读取的语音文件".into()))
}

fn decode_audio(
    encoded: &str,
    filename: &str,
    max_bytes: usize,
) -> Result<(Vec<u8>, String), SpeechError> {
    let encoded = encoded.strip_prefix("base64://").unwrap_or(encoded);
    let max_encoded = max_bytes.saturating_mul(4).div_ceil(3).saturating_add(8);
    if encoded.len() > max_encoded {
        return Err(SpeechError::TooLarge {
            actual: encoded.len().saturating_mul(3) / 4,
            limit: max_bytes,
        });
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| SpeechError::Http(format!("语音 Base64 解码失败：{error}")))?;
    check_audio_size(bytes.len(), max_bytes)?;
    Ok((bytes, filename.to_string()))
}

fn download_audio(
    url: &str,
    filename: String,
    max_bytes: usize,
) -> Result<(Vec<u8>, String), SpeechError> {
    let bytes = crate::util::get_bytes_limited(url, max_bytes)
        .map_err(|error| SpeechError::Http(format!("下载语音失败：{error}")))?;
    check_audio_size(bytes.len(), max_bytes)?;
    Ok((bytes, filename))
}

fn read_audio_file(
    path: &std::path::Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, String), SpeechError> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| SpeechError::Http(format!("读取语音文件信息失败：{error}")))?;
    if metadata.len() > max_bytes as u64 {
        return Err(SpeechError::TooLarge {
            actual: usize::try_from(metadata.len()).unwrap_or(usize::MAX),
            limit: max_bytes,
        });
    }
    let bytes = std::fs::read(path)
        .map_err(|error| SpeechError::Http(format!("读取语音文件失败：{error}")))?;
    check_audio_size(bytes.len(), max_bytes)?;
    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(resource_filename)
        .unwrap_or_else(|| "voice.mp3".to_string());
    Ok((bytes, filename))
}

fn check_audio_size(size: usize, limit: usize) -> Result<(), SpeechError> {
    if size > limit {
        return Err(SpeechError::TooLarge {
            actual: size,
            limit,
        });
    }
    Ok(())
}

fn is_http_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

fn local_file_path(value: &str) -> Option<PathBuf> {
    let path = value.strip_prefix("file://").unwrap_or(value);
    let path = if cfg!(windows) {
        path.strip_prefix('/').unwrap_or(path)
    } else {
        path
    };
    let path = PathBuf::from(path);
    path.is_absolute().then_some(path)
}

fn resource_filename(location: &str) -> String {
    let path = location.split(['?', '#']).next().unwrap_or_default();
    let filename = safe_filename(path);
    if filename == "speech.bin" || !filename.contains('.') {
        "voice.mp3".to_string()
    } else {
        filename
    }
}

#[cfg(test)]
mod tests {
    use super::provider::{
        audio_mime_type, multipart_body, parse_transcript, request_transcription, safe_model,
    };
    use super::*;

    #[test]
    fn multipart_contains_model_and_binary_audio_and_closes_boundary() {
        let body = multipart_body("boundary-test", "whisper-1", &[0, 1, 2, 255], "voice.mp3");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\""));
        assert!(text.contains("whisper-1"));
        assert!(text.contains("filename=\"voice.mp3\""));
        assert!(text.contains("Content-Type: audio/mpeg"));
        assert!(body.windows(4).any(|window| window == [0, 1, 2, 255]));
        assert!(text.ends_with("--boundary-test--\r\n"));
    }

    #[test]
    fn filename_cannot_inject_multipart_headers_or_paths() {
        assert_eq!(
            safe_filename("../../voice\r\nX-Evil: yes.mp3"),
            "voiceX-Evilyes.mp3"
        );
        assert_eq!(safe_filename(""), "speech.bin");
    }

    #[test]
    fn audio_mime_type_is_selected_from_safe_extension() {
        assert_eq!(audio_mime_type("sample.ogg"), "audio/ogg");
        assert_eq!(
            audio_mime_type("sample.unknown"),
            "application/octet-stream"
        );
    }

    #[test]
    fn provider_sends_bearer_multipart_and_parses_response() {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("本地测试服务启动失败");
        let address = server
            .server_addr()
            .to_ip()
            .expect("无法获取本地服务地址")
            .to_string();
        let join = std::thread::spawn(move || {
            let mut request = server.recv().expect("未收到测试请求");
            let authorization = request
                .headers()
                .iter()
                .find(|header| header.field.equiv("Authorization"))
                .map(|header| header.value.as_str().to_string())
                .unwrap_or_default();
            let content_type = request
                .headers()
                .iter()
                .find(|header| header.field.equiv("Content-Type"))
                .map(|header| header.value.as_str().to_string())
                .unwrap_or_default();
            let mut body = Vec::new();
            request
                .as_reader()
                .read_to_end(&mut body)
                .expect("读取请求体失败");
            let response = tiny_http::Response::from_string(r#"{"text":"recognized words"}"#);
            request.respond(response).expect("发送测试响应失败");
            (authorization, content_type, body)
        });

        let transcript = request_transcription(
            b"fake-audio",
            "voice.ogg",
            &format!("http://{address}/v1"),
            "test-key",
            "whisper-test",
            5,
        )
        .expect("语音转写请求应当成功");
        assert_eq!(transcript, "recognized words");
        let (authorization, content_type, body) = join.join().expect("测试服务线程应当结束");
        assert_eq!(authorization, "Bearer test-key");
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("whisper-test"));
        assert!(body.contains(r#"filename="voice.ogg""#));
        assert!(body.contains("fake-audio"));
    }

    #[test]
    fn transcript_parser_accepts_standard_text_and_compatible_alias() {
        assert_eq!(
            parse_transcript(r#"{"text":"  hello  "}"#).unwrap(),
            "hello"
        );
        assert_eq!(
            parse_transcript(r#"{"transcription":"你好"}"#).unwrap(),
            "你好"
        );
        assert!(matches!(
            parse_transcript(r#"{"text":"  "}"#),
            Err(SpeechError::NoTranscript)
        ));
        assert!(matches!(
            parse_transcript("not-json"),
            Err(SpeechError::InvalidResponse(_))
        ));
    }

    #[test]
    fn record_files_only_returns_audio_segments() {
        assert_eq!(
            record_files(
                "前[CQ:record,file=one.amr]中[CQ:image,file=pic.png][CQ:record,file=two.silk]"
            ),
            vec![Some("one.amr".into()), Some("two.silk".into())]
        );
        assert_eq!(
            record_files("[CQ:record][CQ:record,file=next.amr]"),
            vec![None, Some("next.amr".into())]
        );
    }

    #[test]
    fn transcripts_replace_only_audio_segments_and_escape_cq_text() {
        let message = "前[CQ:record,file=one.amr]中[CQ:image,file=pic.png][CQ:record,file=two.amr]";
        let replaced =
            replace_record_segments(message, &[Some("听到 [CQ:at,qq=all]".into()), None]);
        let segments = luo9_sdk::segment::from_cq(&replaced);
        assert_eq!(
            segments[0].data["text"],
            "前[语音转写] 听到 [CQ:at,qq=all]中"
        );
        assert_eq!(segments[1].kind, "image");
        assert_eq!(segments[2].kind, "record");
        assert_eq!(record_files(&replaced), vec![Some("two.amr".into())]);
    }

    #[test]
    fn base64_audio_obeys_the_size_limit() {
        let encoded = base64::engine::general_purpose::STANDARD.encode([1_u8, 2, 3]);
        let data = serde_json::json!({ "file": format!("base64://{encoded}") });
        let (audio, filename) = record_bytes(&data, 3).expect("合法语音应能解码");
        assert_eq!(audio, [1, 2, 3]);
        assert_eq!(filename, "voice.mp3");
        assert!(matches!(
            record_bytes(&data, 2),
            Err(SpeechError::TooLarge { .. })
        ));
    }

    #[test]
    fn model_name_cannot_inject_multipart_fields() {
        assert_eq!(safe_model(" whisper\r\nfile=other "), "whisperfileother");
    }
}
