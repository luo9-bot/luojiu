use super::*;
fn settings(format: VisionApiFormat) -> VisionSettings {
    let vision = VisionConfig {
        api_key: "sk-test".into(),
        api_format: format,
        ..Default::default()
    };
    resolve_settings(
        &vision,
        "https://api.deepseek.com",
        "sk-main",
        "deepseek-flash",
    )
}
#[test]
fn native_deepseek_uses_current_model_and_chat_image_blocks() {
    let settings = settings(VisionApiFormat::Auto);
    assert_eq!(settings.model, "deepseek-flash");
    assert_eq!(
        endpoint(&settings),
        "https://api.deepseek.com/chat/completions"
    );
    let body = request_body(
        &settings,
        &["data:image/png;base64,abc".into()],
        "描述图片",
        256,
    );
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("input").is_none());
}
#[test]
fn main_credentials_and_legacy_responses_are_both_supported() {
    let mut vision = VisionConfig {
        use_main_api: true,
        ..Default::default()
    };
    assert!(vision.enabled());
    let settings = resolve_settings(
        &vision,
        "https://api.deepseek.com/v1/",
        "sk-main",
        "deepseek-chat",
    );
    assert_eq!(settings.api_key, "sk-main");
    assert_eq!(
        endpoint(&settings),
        "https://api.deepseek.com/v1/chat/completions"
    );
    vision.use_main_api = false;
    vision.api_key = "sk-independent".into();
    vision.base_url = "https://ark.cn-beijing.volces.com/api/v3".into();
    let settings = resolve_settings(&vision, "unused", "sk-main", "model");
    assert_eq!(settings.api_format, VisionApiFormat::Responses);
    let body = request_body(
        &settings,
        &["https://example.test/a.png".into()],
        "描述",
        64,
    );
    assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
    assert!(body.get("thinking").is_none());
}
#[test]
fn explicit_responses_and_empty_model_fallback_work() {
    let mut settings = settings(VisionApiFormat::Responses);
    settings.base_url = "https://api.deepseek.com/responses/".into();
    assert_eq!(endpoint(&settings), "https://api.deepseek.com/responses");
    let vision = VisionConfig {
        model: " \t ".into(),
        ..Default::default()
    };
    assert_eq!(
        resolve_settings(&vision, "", "", "deepseek-flash").model,
        "deepseek-flash"
    );
    let body = request_body(&settings, &["file-api-existing".into()], "描述", 64);
    assert_eq!(
        body["input"][0]["content"][1]["file_id"],
        "file-api-existing"
    );
    assert!(body["input"][0]["content"][1].get("image_url").is_none());
    settings.api_format = VisionApiFormat::ChatCompletions;
    let body = request_body(&settings, &["file-api-existing".into()], "描述", 64);
    assert_eq!(body["messages"][0]["content"][1]["type"], "file");
}
#[test]
fn response_text_is_complete_and_ignores_reasoning() {
    assert_eq!(extract_vlm_text(r#"{"output":[{"type":"reasoning","content":[{"text":"隐藏推理"}]},{"content":[{"text":"第一段"},{"text":"第二段"}]}]}"#).as_deref(), Some("第一段\n第二段"));
    assert_eq!(
        extract_vlm_text(
            r#"{"choices":[{"message":{"reasoning_content":"推理","content":"猫"}}]}"#
        )
        .as_deref(),
        Some("猫")
    );
    assert_eq!(
        extract_vlm_text(r#"{"output":[],"choices":[{"message":{"content":"回退"}}]}"#)
            .as_deref(),
        Some("回退")
    );
    for body in ["", "junk", "{}", r#"{"output_text":" "}"#] {
        assert!(extract_vlm_text(body).is_none());
    }
}
#[test]
fn cq_images_decode_parameters_and_keep_file_only_resources() {
    assert_eq!(
        extract_image_urls(
            "看[CQ:image,file=hash,url=https://example.test/a&#44;b?x=1&amp;y=2][CQ:image,file=file://abc]"
        ),
        vec!["https://example.test/a,b?x=1&y=2", "file://abc"]
    );
    assert_eq!(strip_image_cq("看[CQ:image,file=hash]图"), "看图");
    assert_eq!(
        strip_image_cq("看[CQ:image,file=hash"),
        "看[CQ:image,file=hash"
    );
}
#[test]
fn images_use_actual_format_and_enforce_size() {
    let png = b"\x89PNG\r\n\x1a\nmorebytes";
    let url = image_data_url(png, 32).unwrap();
    assert!(url.starts_with("data:image/png;base64,"));
    assert!(image_data_url(png, 2).is_err());
    assert!(image_data_url(b"not an image", 100).is_err());
    assert!(decode_image(&STANDARD.encode(png), 2).is_err());
    assert!(!is_deepseek("https://api.deepseek.com.evil.test"));
}
#[test]
fn chat_and_responses_requests_work_over_http_and_return_provider_errors() {
    for format in [VisionApiFormat::ChatCompletions, VisionApiFormat::Responses] {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let mut settings = settings(format);
        settings.base_url = format!("http://{}", server.server_addr());
        let handler =
            std::thread::spawn(move || {
                for failed in [false, true] {
                    let mut request = server.recv().unwrap();
                    let expected = if format == VisionApiFormat::ChatCompletions {
                        "/chat/completions"
                    } else {
                        "/responses"
                    };
                    assert_eq!(request.url(), expected);
                    assert!(
                        request
                            .headers()
                            .iter()
                            .any(|h| h.field.equiv("Authorization")
                                && h.value.as_str() == "Bearer sk-test")
                    );
                    let mut raw = String::new();
                    request.as_reader().read_to_string(&mut raw).unwrap();
                    let value: Value = serde_json::from_str(&raw).unwrap();
                    if format == VisionApiFormat::ChatCompletions {
                        assert_eq!(
                            value["messages"][0]["content"][1]["image_url"]["url"],
                            "data:image/png;base64,abc"
                        );
                    } else {
                        assert_eq!(
                            value["input"][0]["content"][1]["image_url"],
                            "data:image/png;base64,abc"
                        );
                    }
                    let body = if failed {
                        r#"{"error":{"message":"model does not support images"}}"#
                    } else if format == VisionApiFormat::ChatCompletions {
                        r#"{"choices":[{"message":{"content":"图片描述"}}]}"#
                    } else {
                        r#"{"output":[{"content":[{"text":"图片描述"}]}]}"#
                    };
                    request
                        .respond(
                            tiny_http::Response::from_string(body)
                                .with_status_code(if failed { 400 } else { 200 }),
                        )
                        .unwrap();
                }
            });
        let agent = crate::util::agent(crate::util::AgentSpec::reading_error_body(5));
        let images = vec!["data:image/png;base64,abc".to_owned()];
        assert_eq!(
            send_vlm(&settings, &images, "描述", 100, "test_vision", &agent).unwrap(),
            "图片描述"
        );
        assert!(matches!(
            send_vlm(&settings, &images, "描述", 100, "test_vision", &agent),
            Err(VlmError::Provider(_))
        ));
        handler.join().unwrap();
    }
}
