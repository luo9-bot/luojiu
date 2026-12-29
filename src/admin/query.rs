//! 管理后台查询串解析：日志页与提醒页共用的唯一实现

/// 取查询参数（不处理 `+`，前端用 `encodeURIComponent` 编码）
pub(super) fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key).then_some(value)
    })
}

/// 百分号解码：中文搜索词在 URL 里是 `%E5%90%83...`
pub(super) fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_params() {
        let url = "/api/reminders?kind=fired&offset=40&limit=20&q=%E5%90%83%E8%8D%AF";
        assert_eq!(query_param(url, "kind"), Some("fired"));
        assert_eq!(query_param(url, "offset"), Some("40"));
        assert_eq!(query_param(url, "missing"), None);
        let logs = "/api/logs?file=ai_chat.log.2026-12-05&lines=50";
        assert_eq!(query_param(logs, "file"), Some("ai_chat.log.2026-12-05"));
        assert_eq!(query_param(logs, "lines"), Some("50"));
        assert_eq!(query_param("/api/logs", "file"), None);
    }

    #[test]
    fn decodes_percent_escapes_and_keeps_invalid_ones() {
        assert_eq!(percent_decode("%E5%90%83%E8%8D%AF"), "吃药");
        // 非法转义原样保留，不 panic
        assert_eq!(percent_decode("100%"), "100%");
    }
}
