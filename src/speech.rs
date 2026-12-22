//! OpenAI-compatible speech-to-text provider.
//!
//! This module deliberately accepts bounded audio bytes instead of fetching QQ
//! media itself. NapCat media resolution and the bounded audio worker belong to
//! the conversation pipeline; keeping transport here makes the provider testable.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::config;

static BOUNDARY_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub(crate) enum SpeechError {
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

/// 将音频字节提交到 OpenAI-compatible `/audio/transcriptions`。
///
/// 调用方必须在专用工作线程中执行；此函数会进行同步网络 I/O。
pub(crate) fn transcribe_audio_bytes(
    audio: &[u8],
    filename: &str,
) -> Result<String, SpeechError> {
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
        cfg.timeout_secs,
    )
}

fn request_transcription(
    audio: &[u8],
    filename: &str,
    base_url: &str,
    api_key: &str,
    model: &str,
    timeout_secs: u64,
) -> Result<String, SpeechError> {
    let boundary = format!(
        "luojiu-audio-{}-{}",
        std::process::id(),
        BOUNDARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let body = multipart_body(&boundary, model, audio, filename);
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
        .read_to_string()
        .map_err(|error| SpeechError::Http(error.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(SpeechError::Http(format!(
            "HTTP {status}: {}",
            truncate_error(&response_body)
        )));
    }

    parse_transcript(&response_body)
}

fn parse_transcript(response_body: &str) -> Result<String, SpeechError> {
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

fn multipart_body(boundary: &str, model: &str, audio: &[u8], filename: &str) -> Vec<u8> {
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

/// Filename is metadata only: strip path separators, control characters and quotes.
fn safe_filename(filename: &str) -> String {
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

fn audio_mime_type(filename: &str) -> &'static str {
    match filename.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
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

#[cfg(test)]
mod tests {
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
        assert_eq!(safe_filename("../../voice\r\nX-Evil: yes.mp3"), "voiceX-Evilyes.mp3");
        assert_eq!(safe_filename(""), "speech.bin");
    }

    #[test]
    fn audio_mime_type_is_selected_from_safe_extension() {
        assert_eq!(audio_mime_type("sample.ogg"), "audio/ogg");
        assert_eq!(audio_mime_type("sample.unknown"), "application/octet-stream");
    }

    #[test]
    fn provider_sends_bearer_multipart_and_parses_response() {
        use std::io::Read;

        let server = tiny_http::Server::http("127.0.0.1:0").expect("local server binds");
        let address = server.server_addr().to_ip().expect("IP address").to_string();
        let join = std::thread::spawn(move || {
            let mut request = server.recv().expect("request arrives");
            let authorization = request.headers().iter()
                .find(|header| header.field.equiv("Authorization"))
                .map(|header| header.value.as_str().to_string())
                .unwrap_or_default();
            let content_type = request.headers().iter()
                .find(|header| header.field.equiv("Content-Type"))
                .map(|header| header.value.as_str().to_string())
                .unwrap_or_default();
            let mut body = Vec::new();
            request.as_reader().read_to_end(&mut body).expect("read request body");
            let response = tiny_http::Response::from_string(r#"{"text":"recognized words"}"#);
            request.respond(response).expect("respond");
            (authorization, content_type, body)
        });

        let transcript = request_transcription(
            b"fake-audio",
            "voice.ogg",
            &format!("http://{address}/v1"),
            "test-key",
            "whisper-test",
            5,
        ).expect("transcription succeeds");
        assert_eq!(transcript, "recognized words");
        let (authorization, content_type, body) = join.join().expect("server thread finishes");
        assert_eq!(authorization, "Bearer test-key");
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("whisper-test"));
        assert!(body.contains("filename=\\"voice.ogg\\""));
        assert!(body.contains("fake-audio"));
    }

    #[test]
    fn transcript_parser_accepts_standard_text_and_compatible_alias() {
        assert_eq!(parse_transcript(r#"{"text":"  hello  "}"#).unwrap(), "hello");
        assert_eq!(parse_transcript(r#"{"transcription":"你好"}"#).unwrap(), "你好");
        assert!(matches!(
            parse_transcript(r#"{"text":"  "}"#),
            Err(SpeechError::NoTranscript)
        ));
        assert!(matches!(
            parse_transcript("not-json"),
            Err(SpeechError::InvalidResponse(_))
        ));
    }
}
