use super::*;

#[test]
fn identical_content_needs_no_write() {
    let decision = sync_existing("当前\n", Some("当前\n"), "当前\n", &[]);
    assert!(!decision.write);
    assert_eq!(decision.content, "当前\n");
    assert_eq!(decision.baseline, "当前\n");
}

#[test]
fn untouched_prompt_is_upgraded() {
    let decision = sync_existing("旧版\n", Some("旧版\n"), "新版\n", &[]);
    assert!(decision.write);
    assert_eq!(decision.content, "新版\n");
    assert_eq!(decision.baseline, "新版\n");
}

#[test]
fn first_sync_upgrades_untouched_legacy_without_baseline() {
    let decision = sync_existing("旧版\n", None, "新版\n", &["旧版\n"]);
    assert!(decision.write);
    assert_eq!(decision.content, "新版\n");
    assert_eq!(decision.baseline, "新版\n");
}

#[test]
fn first_sync_preserves_modified_prompt_without_baseline() {
    let decision = sync_existing("我的修改\n", None, "新版\n", &["旧版\n"]);
    assert!(!decision.write);
    assert_eq!(decision.content, "我的修改\n");
    assert_eq!(decision.baseline, "新版\n");
}

#[test]
fn locally_modified_prompt_is_kept_when_builtin_unchanged() {
    let decision = sync_existing("我的修改\n", Some("旧版\n"), "旧版\n", &[]);
    assert!(!decision.write);
    assert_eq!(decision.content, "我的修改\n");
    assert_eq!(decision.baseline, "旧版\n");
}

#[test]
fn line_ending_only_difference_is_treated_as_untouched() {
    let decision = sync_existing("a\r\nb\r\n", Some("a\nb\n"), "new\n", &[]);
    assert!(decision.write);
    assert_eq!(decision.content, "new\n");
}

#[test]
fn local_edits_are_kept_while_clean_upstream_changes_are_merged() {
    let decision = sync_existing(
        "a\nLOCAL\nc\nd\n",
        Some("a\nb\nc\nd\n"),
        "a\nb\nc\nd\nnew\n",
        &[],
    );
    assert!(decision.write);
    assert_eq!(decision.content, "a\nLOCAL\nc\nd\nnew\n");
    assert_eq!(decision.applied, 1);
    assert_eq!(decision.skipped, 0);
    assert_eq!(decision.baseline, "a\nb\nc\nd\nnew\n");
}

#[test]
fn conflicting_local_edits_win_and_other_updates_apply() {
    let decision = sync_existing(
        "a\nLOCAL\nc\nd\n",
        Some("a\nb\nc\nd\n"),
        "a\nNEW\nc\nD\n",
        &[],
    );
    assert!(decision.write);
    assert_eq!(decision.content, "a\nLOCAL\nc\nD\n");
    assert_eq!(decision.applied, 1);
    assert_eq!(decision.skipped, 1);
}

#[test]
fn upstream_deletion_applies_to_untouched_region() {
    let merged = merge_builtin_changes("a\nb\nc\ncustom\n", "a\nb\nc\n", "a\nc\n");
    assert_eq!(merged.content, "a\nc\ncustom\n");
    assert_eq!(merged.applied, 1);
    assert_eq!(merged.skipped, 0);
}

#[test]
fn upstream_append_is_skipped_when_local_appended_same_place() {
    let merged = merge_builtin_changes("a\nb\nmine\n", "a\nb\n", "a\nb\nplugin\n");
    assert_eq!(merged.content, "a\nb\nmine\n");
    assert_eq!(merged.applied, 0);
    assert_eq!(merged.skipped, 1);
}

#[test]
fn local_inserted_section_survives_unrelated_upstream_change() {
    let merged = merge_builtin_changes("a\nMY\nb\nc\n", "a\nb\nc\n", "a\nb\nC\n");
    assert_eq!(merged.content, "a\nMY\nb\nC\n");
    assert_eq!(merged.applied, 1);
    assert_eq!(merged.skipped, 0);
}

#[test]
fn empty_local_file_does_not_panic_on_upstream_append() {
    let merged = merge_builtin_changes("", "a\n", "a\nnew\n");
    assert_eq!(merged.content, "");
    assert_eq!(merged.applied, 0);
    assert_eq!(merged.skipped, 1);
}

#[test]
fn ensure_defaults_syncs_missing_files_and_cleans_obsolete_untouched_prompt() {
    let root = std::env::temp_dir().join(format!("ai_chat_prompt_sync_{}", std::process::id()));
    if root.exists() {
        let _ = std::fs::remove_dir_all(&root);
    }
    let prompts = root.join("prompts");
    std::fs::create_dir_all(&prompts).expect("创建临时 prompt 目录");

    let mut templates = std::collections::HashMap::new();
    PromptManager::ensure_defaults(&root, &prompts, &mut templates);
    for (name, current, _) in defaults() {
        let path = prompts.join(format!("{name}.prompt"));
        assert_eq!(
            std::fs::read_to_string(&path).expect("读取已同步模板"),
            current
        );
        assert_eq!(templates.get(name).map(String::as_str), Some(current));
    }
    let manifest_path = root.join("prompt_sync.json");
    let mut manifest: std::collections::HashMap<String, String> =
        crate::util::load_at(&manifest_path, "prompt_sync_test");
    assert_eq!(manifest.len(), defaults().len());

    let custom = "本地改过的 voice 模板\n";
    std::fs::write(prompts.join("voice.prompt"), custom).expect("写入本地修改");
    let mut templates_after_custom = std::collections::HashMap::new();
    PromptManager::ensure_defaults(&root, &prompts, &mut templates_after_custom);
    assert_eq!(
        std::fs::read_to_string(prompts.join("voice.prompt")).expect("读取本地修改"),
        custom
    );
    assert_eq!(
        templates_after_custom.get("voice").map(String::as_str),
        Some(custom)
    );

    std::fs::write(prompts.join("obsolete.prompt"), "旧内置\n").expect("写入旧模板");
    manifest.insert("obsolete".to_string(), "旧内置\n".to_string());
    crate::util::save_at(&manifest_path, "prompt_sync_test", &manifest);
    let mut templates_after_cleanup = std::collections::HashMap::new();
    PromptManager::ensure_defaults(&root, &prompts, &mut templates_after_cleanup);
    assert!(!prompts.join("obsolete.prompt").exists());
    let cleaned: std::collections::HashMap<String, String> =
        crate::util::load_at(&manifest_path, "prompt_sync_test");
    assert!(!cleaned.contains_key("obsolete"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn voice_history_keeps_the_pre_hand_feel_draft() {
    let (_, current, history) = defaults()
        .into_iter()
        .find(|(name, _, _)| *name == "voice")
        .expect("voice 模板应当存在");
    assert!(
        history.contains(&PREV_VOICE_BEFORE_HAND_FEEL),
        "接话手感之前的 voice.prompt 必须留在历史表里"
    );
    assert_ne!(PREV_VOICE_BEFORE_HAND_FEEL, current);
}

#[test]
fn bubble_pacing_history_keeps_previous_prompts() {
    let check = |name: &str, old: &str| {
        let (_, current, history) = defaults()
            .into_iter()
            .find(|(n, _, _)| *n == name)
            .expect("模板应当存在");
        assert!(history.contains(&old), "模板 {name} 缺少气泡整形前的历史版本");
        assert_ne!(old, current);
    };
    check("core_rules", PREV_CORE_RULES_BEFORE_BUBBLE_PACING);
    check("voice", PREV_VOICE_BEFORE_BUBBLE_PACING);
    check("self_review", PREV_SELF_REVIEW_BEFORE_BUBBLE_PACING);
    check("self_review", PREV_SELF_REVIEW_BEFORE_REBUTTAL_LIMIT);
    check("self_review", PREV_SELF_REVIEW_BEFORE_REBUTTAL_FLOAT);
    check("core_rules", PREV_CORE_RULES_BEFORE_SPLIT_BUBBLES);
    check("voice", PREV_VOICE_BEFORE_SPLIT_BUBBLES);
    check("self_review", PREV_SELF_REVIEW_BEFORE_SPLIT_BUBBLES);
}

#[test]
fn every_builtin_template_has_a_name_and_content() {
    for (name, current, previous) in defaults() {
        assert!(!name.is_empty());
        assert!(!current.is_empty(), "模板 {name} 内容为空");
        for old in previous {
            assert_ne!(old, current, "模板 {name} 的历史版本与当前版本相同");
        }
    }
}