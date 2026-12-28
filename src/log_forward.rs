//! 插件日志转发层：把插件线程里的 tracing 事件同步到宿主统一日志通道
//!
//! 插件原有的文件/控制台订阅保持不动；这里只额外挂一层，把每条事件整理成
//! `{"level":"...","source":"target","message":"..."}` 发布到 `luo9_log`。
//! 宿主收到后并入自己的 tracing 管线，控制台与 WebUI 日志页因此同时看到本体与插件日志。
//!
//! 发布失败（例如独立运行测试时总线未初始化）静默忽略，日志不会反向影响插件。

use std::fmt;

use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

/// 与 SDK `luo9_sdk::log` 及宿主 `log_bridge` 约定的统一日志 topic
const TOPIC_LOG: &str = "luo9_log";

/// 线协议字段与 SDK `LogRecord` 一致
#[derive(serde::Serialize)]
struct WireLog<'a> {
    level: &'a str,
    source: &'a str,
    message: &'a str,
}

/// 转发 tracing 事件的日志层
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct ForwardLayer;

impl<S> Layer<S> for ForwardLayer
where
    S: Subscriber,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let message = visitor.finish();
        let level = metadata.level().as_str().to_ascii_lowercase();
        publish(&level, metadata.target(), &message);
    }
}

fn publish(level: &str, source: &str, message: &str) {
    let Ok(payload) = serde_json::to_string(&WireLog {
        level,
        source,
        message,
    }) else {
        return;
    };
    let _ = luo9_sdk::bus::Bus::topic(TOPIC_LOG).publish(&payload);
}

/// 收集 tracing 事件的 `message` 与其余字段，拼成一行可读文本
#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: Vec<String>,
}

impl MessageVisitor {
    fn finish(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else if self.message.is_empty() {
            self.fields.join(" ")
        } else {
            format!("{} {}", self.message, self.fields.join(" "))
        }
    }

    fn record_field(&mut self, field: &Field, rendered: String) {
        if field.name() == "message" {
            self.message = rendered;
        } else {
            self.fields.push(format!("{}={}", field.name(), rendered));
        }
    }
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record_field(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_field(field, value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use tracing_subscriber::prelude::*;

    fn wait_for_record(sub_id: usize, expected_message: &str) -> Option<serde_json::Value> {
        let topic = luo9_sdk::bus::Bus::topic(TOPIC_LOG);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Some(payload) = topic.pop(sub_id) {
                let value: serde_json::Value =
                    serde_json::from_str(&payload).expect("转发层应发布合法 JSON");
                if value["message"]
                    .as_str()
                    .is_some_and(|message| message == expected_message)
                {
                    return Some(value);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn tracing_event_is_forwarded_to_unified_log_topic() {
        luo9_sdk::bus::Bus::init().expect("测试初始化总线不应失败");
        let topic = luo9_sdk::bus::Bus::topic(TOPIC_LOG);
        let sub_id = topic.subscribe_independent().expect("应能订阅日志 topic");
        let subscriber = tracing_subscriber::registry().with(ForwardLayer);
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(
                target: "plugin_ai_chat::forward_test",
                count = 3,
                "转发层联调"
            );
        });
        let record = wait_for_record(sub_id, "转发层联调 count=3");
        let _ = topic.unsubscribe(sub_id);
        let record = record.expect("应能在 luo9_log 上收到转发记录");
        assert_eq!(record["level"], "warn");
        assert_eq!(record["source"], "plugin_ai_chat::forward_test");
    }
}
