//! 开播分享卡片：把这一场开播的真实房间信息生成 QQ 分享卡片，发到通知群
//!
//! 卡片内容（标题、封面、UP 主、房间号）全部取自**这次开播**巡视到的真实数据：
//! - 标题、封面来自房间状态接口（每次巡视都刷新）；
//! - 主播称呼在开播时向 B 站房间主播接口取，取不到才退回配置里的称呼；
//! - token / msg_seq / ctime 每次生成卡片时重新写。
//!
//! 开关：`world.share_live_card`（默认关）与 `world.announce_group`（0 不发送）。
//! 只在巡视缓存里看到从下播到开播的真实转变时调用；进程刚起来时已经开播的房间
//! 不重复发卡。发送跑在既有世界巡视线程上，不触碰 1ms 主循环。

use std::time::Instant;

use tracing::{debug, info, warn};

use crate::config;
use crate::util::{self, is_http_url};

/// 等待开播卡片发送回执的最长时间
const SEND_RECEIPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// 轮询回执与检查退出信号的间隔
const SEND_RECEIPT_POLL: std::time::Duration = std::time::Duration::from_millis(10);

/// 一个主播在本场开播时的公开信息（只取卡片需要的两个字段）
struct Anchor {
    uname: String,
    face: String,
}

fn anchor_url(room_id: u64) -> String {
    format!("https://api.live.bilibili.com/live_user/v1/UserInfo/get_anchor_in_room?roomid={room_id}")
}

/// 解析主播接口响应（纯函数，可测）
fn parse_anchor_info(body: &str) -> Option<Anchor> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    if value.get("code").and_then(|v| v.as_i64())? != 0 {
        return None;
    }
    let info = value.get("data")?.get("info")?;
    let uname = info
        .get("uname")
        .and_then(|v| v.as_str())
        .and_then(|name| crate::world::sanitize_prompt_input(name, 32))?;
    let face = info
        .get("face")
        .and_then(|v| v.as_str())
        .and_then(|url| crate::world::sanitize_prompt_input(url, 300))
        .filter(|url| is_http_url(url))
        .unwrap_or_default();
    Some(Anchor { uname, face })
}

fn fetch_anchor(room_id: u64) -> Option<Anchor> {
    let body = match util::get_world_text(&anchor_url(room_id)) {
        Ok(body) => body,
        Err(error) => {
            debug!(room_id, %error, "world: 取主播信息失败，分享卡片用配置称呼");
            return None;
        }
    };
    parse_anchor_info(&body)
}

/// 封面为空时退回主播头像；只接受 http(s) 地址
fn preview_url(cover: &str, face: &str) -> String {
    [cover, face]
        .into_iter()
        .filter_map(|url| crate::world::sanitize_prompt_input(url, 300))
        .find(|url| is_http_url(url))
        .unwrap_or_default()
}

fn share_token() -> String {
    format!("{:016x}{:016x}", fastrand::u64(..), fastrand::u64(..))
}

/// 按当前这场直播的真实信息生成与 QQ 分享一致的 B 站直播间卡片 JSON
pub(crate) fn build_share_json(
    room_id: u64,
    title: &str,
    anchor: &str,
    cover: &str,
    face: &str,
    self_qq: u64,
    now: u64,
) -> String {
    let title = crate::world::sanitize_prompt_input(title, 80)
        .unwrap_or_else(|| format!("直播间{room_id}"));
    let anchor = crate::world::sanitize_prompt_input(anchor, 32)
        .unwrap_or_else(|| format!("房间{room_id}"));
    let desc = format!("UP主：{anchor}-房间号：{room_id}");
    let preview = preview_url(cover, face);
    let jump_url = format!("https://live.bilibili.com/{room_id}");
    let tag_icon = format!(
        "https://open.gtimg.cn/open/app_icon/00/95/17/76/100951776_100_m.png?t={now}"
    );
    serde_json::json!({
        "app": "com.tencent.tuwen.lua",
        "bizsrc": "qqconnect.sdkshare",
        "config": {
            "ctime": now,
            "forward": 1,
            "token": share_token(),
            "type": "normal"
        },
        "extra": {
            "app_type": 1,
            "appid": 100951776,
            "msg_seq": fastrand::u32(1..=u32::MAX) as u64,
            "uin": self_qq
        },
        "meta": {
            "news": {
                "app_type": 1,
                "appid": 100951776,
                "ctime": now,
                "desc": desc,
                "jumpUrl": jump_url,
                "preview": preview,
                "tag": "哔哩哔哩",
                "tagIcon": tag_icon,
                "title": title,
                "uin": self_qq
            }
        },
        "prompt": format!("[分享]{title}"),
        "ver": "0.0.0.1",
        "view": "news"
    })
    .to_string()
}

/// 解析宿主发送回执：只认同一个群里、正文含 JSON 卡片的成功回执
fn parse_sent_receipt(raw: &str, group_id: u64) -> Option<u64> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let sent = value.get("Sent")?;
    if sent.get("group_id").and_then(|v| v.as_u64()) != Some(group_id) {
        return None;
    }
    let message = sent.get("message").and_then(|v| v.as_str()).unwrap_or("");
    if !message.contains("[CQ:json,") {
        return None;
    }
    sent.get("message_id").and_then(|v| v.as_u64())
}

/// 提交卡片消息并等待宿主回执；返回 NapCat 确认的 message_id
fn deliver_card(group_id: u64, json: &str) -> Result<u64, String> {
    let topic = luo9_sdk::bus::Bus::topic(luo9_sdk::send::TOPIC_SENT);
    let subscriber = topic
        .subscribe_independent()
        .map_err(|error| format!("订阅发送回执失败：{error:?}"))?;
    let result = submit_and_wait(&topic, subscriber, group_id, json);
    let _ = topic.unsubscribe(subscriber);
    result
}

/// 走与普通消息一致的 CQ 字符串发送路径，等待回执（调用方为后台巡视线程）
fn submit_and_wait(
    topic: &luo9_sdk::bus::Topic<'_>,
    subscriber: usize,
    group_id: u64,
    json: &str,
) -> Result<u64, String> {
    // 清掉订阅时可能带出的旧回执，避免把上一张卡片当成本次结果
    while topic.pop(subscriber).is_some() {}
    let card = luo9_sdk::segment::json_card(json).to_cq();
    if luo9_sdk::Bot::send_group_msg(group_id, util::to_c_string(card)).is_none() {
        return Err("提交发送请求失败".to_string());
    }
    let started = Instant::now();
    while started.elapsed() < SEND_RECEIPT_TIMEOUT {
        if let Some(raw) = topic.pop(subscriber) {
            if let Some(message_id) = parse_sent_receipt(&raw, group_id) {
                return Ok(message_id);
            }
            continue;
        }
        if !crate::shutdown::sleep(SEND_RECEIPT_POLL) {
            break;
        }
    }
    Err("等待发送回执超时".to_string())
}

/// 开播时：按配置开关把这场的真实信息生成分享卡片并发送
pub(crate) fn share_live(room_id: u64, name: &str, state: &super::RoomState) {
    let cfg = config::get();
    if !cfg.world.share_live_card {
        return;
    }
    let group_id = cfg.world.announce_group;
    if group_id == 0 {
        debug!(room_id, "world: 已开启开播分享但未配置 announce_group，跳过");
        return;
    }
    let anchor = fetch_anchor(room_id);
    let anchor_name = anchor
        .as_ref()
        .map(|item| item.uname.as_str())
        .filter(|uname| !uname.is_empty())
        .unwrap_or(name);
    let face = anchor.as_ref().map(|item| item.face.as_str()).unwrap_or("");
    let json = build_share_json(
        room_id,
        &state.title,
        anchor_name,
        &state.cover,
        face,
        cfg.self_qq,
        util::now_secs(),
    );
    match deliver_card(group_id, &json) {
        Ok(message_id) => {
            info!(room_id, group_id, message_id, title = %state.title, "world: 开播分享卡片已发送");
            crate::mind::push_acted(format!("在群里分享了直播间：{}", state.brief()));
        }
        Err(error) => {
            warn!(room_id, group_id, %error, "world: 开播分享卡片发送失败");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_anchor_name_and_face() {
        let body = r#"{"code":0,"msg":"success","data":{"info":{"uid":327968287,
            "uname":" 蓬松土豆泥 ","face":"https://i1.hdslb.com/bfs/face/x.jpg"}}}"#;
        let anchor = parse_anchor_info(body).expect("应当解析主播信息");
        assert_eq!(anchor.uname, "蓬松土豆泥");
        assert_eq!(anchor.face, "https://i1.hdslb.com/bfs/face/x.jpg");
    }

    #[test]
    fn rejects_bad_anchor_responses() {
        assert!(parse_anchor_info(r#"{"code":-352,"message":"-352"}"#).is_none());
        assert!(parse_anchor_info("oops").is_none());
        assert!(parse_anchor_info(r#"{"code":0,"data":{"info":{}}}"#).is_none());
    }

    #[test]
    fn preview_prefers_cover_then_face_and_requires_http() {
        assert_eq!(
            preview_url("https://i0.hdslb.com/cover.jpg", "https://i1.hdslb.com/face.jpg"),
            "https://i0.hdslb.com/cover.jpg"
        );
        assert_eq!(
            preview_url("", "https://i1.hdslb.com/face.jpg"),
            "https://i1.hdslb.com/face.jpg"
        );
        assert_eq!(preview_url("javascript:alert(1)", "not-a-url"), "");
    }

    #[test]
    fn card_fields_follow_current_room_state() {
        let json = build_share_json(
            13160979,
            "【怪猎荒野】世界太刀天尊首战荒野",
            "蓬松土豆泥",
            "https://i0.hdslb.com/bfs/live/cover.jpg",
            "https://i1.hdslb.com/bfs/face/face.jpg",
            2557657882,
            1_798_186_527,
        );
        let value: serde_json::Value = serde_json::from_str(&json).expect("合法 JSON");
        assert_eq!(value["app"], "com.tencent.tuwen.lua");
        assert_eq!(value["view"], "news");
        assert_eq!(
            value["meta"]["news"]["title"],
            "【怪猎荒野】世界太刀天尊首战荒野"
        );
        assert_eq!(
            value["meta"]["news"]["desc"],
            "UP主：蓬松土豆泥-房间号：13160979"
        );
        assert_eq!(
            value["meta"]["news"]["jumpUrl"],
            "https://live.bilibili.com/13160979"
        );
        assert_eq!(
            value["meta"]["news"]["preview"],
            "https://i0.hdslb.com/bfs/live/cover.jpg"
        );
        assert_eq!(value["meta"]["news"]["tag"], "哔哩哔哩");
        assert_eq!(value["prompt"], "[分享]【怪猎荒野】世界太刀天尊首战荒野");
        assert_eq!(value["extra"]["uin"], 2557657882_u64);
        assert_eq!(value["config"]["ctime"], 1_798_186_527_u64);
        assert_eq!(value["config"]["forward"], 1);
        let msg_seq = value["extra"]["msg_seq"]
            .as_u64()
            .expect("分享卡片带 msg_seq");
        assert!(msg_seq >= 1 && msg_seq <= u32::MAX as u64, "msg_seq 保持 32 位正整数");
        let token = value["config"]["token"]
            .as_str()
            .expect("分享卡片带 token");
        assert_eq!(token.len(), 32, "token 每次生成 32 位十六进制");
    }

    #[test]
    fn new_stream_gets_a_new_card_payload() {
        let first: serde_json::Value = serde_json::from_str(&build_share_json(
            42,
            "第一场标题",
            "主播甲",
            "https://i0.hdslb.com/1.jpg",
            "",
            100,
            1_000,
        ))
        .expect("合法 JSON");
        let second: serde_json::Value = serde_json::from_str(&build_share_json(
            42,
            "第二场标题",
            "主播甲",
            "https://i0.hdslb.com/2.jpg",
            "",
            100,
            2_000,
        ))
        .expect("合法 JSON");
        assert_eq!(first["meta"]["news"]["title"], "第一场标题");
        assert_eq!(second["meta"]["news"]["title"], "第二场标题");
        assert_ne!(
            first["meta"]["news"]["preview"],
            second["meta"]["news"]["preview"]
        );
        assert_ne!(first["config"]["ctime"], second["config"]["ctime"]);
    }

    #[test]
    fn sent_receipt_only_matches_same_group_json_card() {
        let raw = r#"{"Sent":{"group_id":427124964,"message_id":123,"message":"[CQ:json,data=%7B%7D]"}}"#;
        assert_eq!(parse_sent_receipt(raw, 427124964), Some(123));
        assert_eq!(parse_sent_receipt(raw, 1), None);
        let text = r#"{"Sent":{"group_id":427124964,"message_id":124,"message":"普通消息"}}"#;
        assert_eq!(parse_sent_receipt(text, 427124964), None);
    }

    #[test]
    fn card_cq_uses_json_segment_and_escapes_parameters() {
        let cq = luo9_sdk::segment::json_card(r#"{"prompt":"[分享]a,b"}"#).to_cq();
        assert!(cq.starts_with("[CQ:json,data="), "{cq}");
        assert!(cq.contains("&#91;分享&#93;") && cq.contains("&#44;"), "{cq}");
    }
}