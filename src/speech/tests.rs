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
