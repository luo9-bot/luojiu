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

use tracing::{debug, info, warn};

use crate::config;
use crate::util::{self, is_http_url};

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
            "msg_seq": fastrand::u64(..),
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
    let card = luo9_sdk::segment::json_card(json);
    if luo9_sdk::Bot::send_group_segments(group_id, vec![card]).is_none() {
        warn!(room_id, group_id, "world: 开播分享卡片发送失败");
        return;
    }
    info!(room_id, group_id, title = %state.title, "world: 开播分享卡片已发送");
    crate::mind::push_acted(format!("在群里分享了直播间：{}", state.brief()));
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
}
