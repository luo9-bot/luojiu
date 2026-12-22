//! 人物档案系统

pub(crate) mod relationship;
mod store;

pub(crate) use store::*;

use tracing::info;

pub(crate) fn register_person(user_id: u64) {
    if user_id == 0 {
        return;
    }
    let now = crate::util::now_secs();
    let mut is_new = false;
    update_profile(user_id, |p| {
        if p.know_since == 0 {
            is_new = true;
            p.know_since = now;
        }
    });
    if is_new {
        info!(user_id, "person_info: new person");
    }
}

/// 获取用户显示名称（用于 AI 上下文，避免暴露原始 user_id）
///
/// 人物档案（含创作者播种的名字，见 mind::persons）优先——那是她认人的依据；
/// 其次自动学到的 person_name，再次群昵称。
/// 记录 QQ 消息入口提供的昵称/群名片。
///
/// user_id 是稳定身份；nickname/card 都是可变展示属性。AI 的长期认知
/// （person_name / mind::persons）仍然保留，不会被 QQ 昵称覆盖。
pub(crate) fn update_qq_identity(
    user_id: u64,
    group_id: u64,
    nickname: Option<&str>,
    card: Option<&str>,
) {
    if user_id == 0 {
        return;
    }
    let nickname = nickname.map(str::trim).filter(|s| !s.is_empty());
    let card = card.map(str::trim).filter(|s| !s.is_empty());
    if nickname.is_none() && card.is_none() {
        return;
    }

    update_profile(user_id, |profile| {
        if let Some(name) = nickname {
            profile.qq_nickname = name.to_string();
        }
        if group_id > 0
            && let Some(name) = card.or(nickname)
        {
            profile.group_nicknames.insert(group_id, name.to_string());
        }
    });
}

/// 获取用户显示名称（用于 AI 上下文，避免暴露原始 user_id）
pub(crate) fn get_display_name(user_id: u64, group_id: u64) -> Option<String> {
    if let Some(name) = crate::mind::persons::display_name_or_address(user_id) {
        return Some(name);
    }
    let profile = load_profile(user_id)?;
    if !profile.person_name.is_empty() {
        return Some(profile.person_name);
    }
    if group_id > 0
        && let Some(name) = profile.group_nicknames.get(&group_id)
    {
        return Some(name.clone());
    }
    if !profile.qq_nickname.is_empty() {
        return Some(profile.qq_nickname.clone());
    }
    None
}

/// 返回给 AI 的结构化身份信息：稳定 QQ 号 + QQ 昵称/群名片 + AI 认知名。
pub(crate) fn get_identity_label(user_id: u64, group_id: u64) -> Option<String> {
    if user_id == 0 {
        return None;
    }

    let profile = load_profile(user_id);
    let cognitive_name = crate::mind::persons::display_name_or_address(user_id).or_else(|| {
        profile.as_ref().and_then(|p| {
            if p.person_name.is_empty() {
                None
            } else {
                Some(p.person_name.clone())
            }
        })
    });
    let qq_nickname = profile.as_ref().and_then(|p| {
        if p.qq_nickname.is_empty() {
            None
        } else {
            Some(p.qq_nickname.clone())
        }
    });
    let group_name = if group_id > 0 {
        profile
            .as_ref()
            .and_then(|p| p.group_nicknames.get(&group_id).cloned())
    } else {
        None
    };

    let mut parts = vec![format!("QQ:{user_id}")];
    if let Some(name) = qq_nickname {
        parts.push(format!("QQ昵称:{name}"));
    }
    if let Some(name) = group_name {
        parts.push(format!("群名片:{name}"));
    }
    if let Some(name) = cognitive_name {
        parts.push(format!("认知:{name}"));
    }
    Some(format!("[{}]", parts.join("|")))
}

/// 用户这句话有没有明确的自述称呼/名字，值得做一次核对
pub(crate) fn should_check_self_introduction(message: &str) -> bool {
    ["我叫", "我的名字", "叫我", "称呼我"]
        .iter()
        .any(|marker| message.contains(marker))
}

/// 自述称呼必须干净、限长，并且能在用户原话里找到证据
fn parse_self_introduction(user_message: &str, ai_response: &str) -> Option<String> {
    if !should_check_self_introduction(user_message) {
        return None;
    }
    let json_str = crate::ai::extract_json(ai_response)?;
    let parsed: serde_json::Value = serde_json::from_str(&json_str).ok()?;
    let raw = parsed.get("name").and_then(|v| v.as_str())?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let evidence = user_message
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.chars().count() > 16
        || cleaned.chars().any(|ch| {
            !(ch.is_alphanumeric() || ch.is_whitespace() || matches!(ch, '_' | '-' | '·'))
        })
        || !evidence.contains(&cleaned)
    {
        return None;
    }
    Some(cleaned)
}

/// 从用户明确的自述里学会怎么称呼TA：只在触发词出现时才问一次模型，
/// 过去这里对每条回复都发一次请求却把结果丢掉。
pub(crate) fn learn_self_introduction(user_id: u64, user_message: &str) {
    if user_id == 0 || !should_check_self_introduction(user_message) {
        return;
    }
    let prompt = format!(
        "判断用户这句话里有没有明确说出自己的名字或希望你怎么称呼TA。\n\
         只看用户原话，不推测，不要取别人的名字。\n\
         如果有，只返回 JSON：{{\"name\":\"称呼\"}}；没有就返回 {{\"name\":\"\"}}。\n\
         用户原话：{user_message}"
    );
    let Ok(response) = crate::ai::analyze(crate::ai::ModelTier::Fast, "", &prompt) else {
        return;
    };
    let Some(name) = parse_self_introduction(user_message, &response) else {
        return;
    };
    update_profile(user_id, |profile| {
        profile.person_name = name.clone();
    });
    info!(user_id, name = %name, "person_info: 记下了对方自述的称呼");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_self_introductions_trigger_model_check() {
        assert!(should_check_self_introduction("我叫小明"));
        assert!(should_check_self_introduction("你好，我的名字是阿伟"));
        assert!(should_check_self_introduction("你以后叫我豆豆吧"));
        assert!(!should_check_self_introduction("他叫小明"));
        assert!(!should_check_self_introduction("今天天气不错"));
    }

    #[test]
    fn self_introduction_must_be_grounded_and_safe() {
        assert_eq!(
            parse_self_introduction("我叫小明", r#"{"name":"小明"}"#),
            Some("小明".to_string())
        );
        assert_eq!(
            parse_self_introduction("我叫小明", r#"{"name":"小红"}"#),
            None,
            "名字要在用户原话里有证据"
        );
        assert_eq!(
            parse_self_introduction("今天天气不错", r#"{"name":"小明"}"#),
            None,
            "没有自述触发不写"
        );
        assert_eq!(
            parse_self_introduction("我叫[CQ:at,qq=1]", r#"{"name":"[CQ:at,qq=1]"}"#),
            None,
            "标记与符号不能进入称呼"
        );
        let long = "名".repeat(30);
        assert_eq!(
            parse_self_introduction(
                &format!("我叫{long}"),
                &format!(r#"{{"name":"{long}"}}"#)
            ),
            None,
            "过长的自述称呼不写"
        );
    }
}
