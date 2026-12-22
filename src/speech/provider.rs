//! OpenAI 兼容的 ASR HTTP 提供器。

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::config;

static BOUNDARY_SEQUENCE: AtomicU64 = AtomicU64::new(1);
const SPEECH_RESPONSE_MAX_BYTES: u64 = 262_144;
const MAX_PROVIDER_TIMEOUT_SECS: u64 = 60;
#[derive(Debug)]
pub(super) enum SpeechError {
    Disabled,
    TooLarge { actual: usize, limit: usize },
    EmptyAudio,
    Http(String),
    InvalidResponse(String),
    NoTranscript,
}

impl std::fmt::Display for SpeechError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled => write!(f, "ASR 未启用或 API 密钥为空"),
            Self::TooLarge { actual, limit } => {
                write!(f, "音频大小 {actual} 字节超过上限 {limit} 字节")
            }
            Self::EmptyAudio => write!(f, "音频内容为空"),
            Self::Http(message) => write!(f, "ASR HTTP 请求失败：{message}"),
            Self::InvalidResponse(message) => write!(f, "ASR 响应无效：{message}"),
            Self::NoTranscript => write!(f, "ASR 响应中没有转写文本"),
        }
    }
}

impl std::error::Error for SpeechError {}

/// 将音频字节提交到 OpenAI 兼容的 `/audio/transcriptions` 接口。
///
/// 调用方必须在专用工作线程中执行；此函数会进行同步网络 I/O。
pub(super) fn transcribe_audio_bytes(audio: &[u8], filename: &str) -> Result<String, SpeechError> {
    let cfg = config::get().speech;
    if !cfg.enabled() {
        return Err(SpeechError::Disabled);
    }
    if audio.is_empty() {
        return Err(SpeechError::EmptyAudio);
    }
    if audio.len() > cfg.max_audio_bytes {
        return Err(SpeechError::TooLarge {
            actual: audio.len(),
            limit: cfg.max_audio_bytes,
        });
    }

    request_transcription(
        audio,
        filename,
        &cfg.base_url,
        &cfg.api_key,
        &cfg.model,
        cfg.timeout_secs.clamp(1, MAX_PROVIDER_TIMEOUT_SECS),
    )
}

pub(super) fn request_transcription(
    audio: &[u8],
    filename: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    timeout_secs: u64,
) -> Result<String, SpeechError> {
    let model = safe_model(model);
    if model.is_empty() {
        return Err(SpeechError::Http("ASR 模型名无效".into()));
    }
    let boundary = format!(
        "luojiu-audio-{}-{}",
        std::process::id(),
        BOUNDARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let body = multipart_body(&boundary, &model, audio, filename);
    let url = format!("{}/audio/transcriptions", base_url.trim_end_matches('/'));
    let agent = crate::util::agent(crate::util::AgentSpec::reading_error_body(
        timeout_secs.max(1),
    ));

    let mut response = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {api_key}"))
        .header(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body)
        .map_err(|error| SpeechError::Http(error.to_string()))?;
    let status = response.status().as_u16();
    let response_body = response
        .body_mut()
        .with_config()
        .limit(SPEECH_RESPONSE_MAX_BYTES)
        .read_to_vec()
        .map_err(|error| SpeechError::Http(error.to_string()))?;
    let response_body = String::from_utf8_lossy(&response_body);
    if !(200..300).contains(&status) {
        return Err(SpeechError::Http(format!(
            "HTTP {status}: {}",
            truncate_error(&response_body)
        )));
    }

    parse_transcript(&response_body)
}

pub(super) fn parse_transcript(response_body: &str) -> Result<String, SpeechError> {
    let value: Value = serde_json::from_str(response_body)
        .map_err(|error| SpeechError::InvalidResponse(error.to_string()))?;
    let transcript = value
        .get("text")
        .or_else(|| value.get("transcription"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if transcript.is_empty() {
        return Err(SpeechError::NoTranscript);
    }
    Ok(transcript.to_owned())
}

pub(super) fn multipart_body(boundary: &str, model: &str, audio: &[u8], filename: &str) -> Vec<u8> {
    let safe_name = safe_filename(filename);
    let mime = audio_mime_type(&safe_name);
    let mut body = Vec::with_capacity(audio.len() + model.len() + 512);
    append_field(&mut body, boundary, "model", model);
    body.extend_from_slice(format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe_name}\"\r\nContent-Type: {mime}\r\n\r\n"
    ).as_bytes());
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

fn append_field(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .as_bytes(),
    );
}

pub(super) fn safe_model(model: &str) -> String {
    model
        .trim()
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '/')
        })
        .take(100)
        .collect()
}

/// 文件名只作元数据；去除路径分隔符、控制字符与引号。
pub(super) fn safe_filename(filename: &str) -> String {
    let leaf = filename.rsplit(['/', '\\']).next().unwrap_or_default();
    let safe: String = leaf
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .take(80)
        .collect();
    if safe.is_empty() {
        "speech.bin".to_string()
    } else {
        safe
    }
}

pub(super) fn audio_mime_type(filename: &str) -> &'static str {
    match filename
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "webm" => "audio/webm",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

fn truncate_error(body: &str) -> String {
    crate::util::truncate_with_ellipsis(body, 512)
}
