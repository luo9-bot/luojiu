//! 场景化消息防抖：按场景选用合并窗口
//!
//! 一个对话流（同一个群 / 同一个人的私聊）里的消息要凑成一批再交给她看，
//! 但不同场景里“等多久”应该不同：私聊是直接对她说，尽早看；群聊里被 @ 或
//! 叫名字默认立刻看；她刚在这个群说过话属于续聊；群里别人聊别的则多等一会儿，
//! 免得把没说完的话切成半截。

use std::time::Instant;

/// 一档场景的合并窗口
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Window {
    /// 静默窗口 (毫秒)：最新一条到现在安静这么久，就算说完了
    pub quiet_ms: u64,
    /// 硬上限 (毫秒)：最老一条到来这么久，哪怕还在刷屏也先看一眼
    pub max_wait_ms: u64,
}

impl Window {
    pub(crate) const fn new(quiet_ms: u64, max_wait_ms: u64) -> Self {
        Self {
            quiet_ms,
            max_wait_ms,
        }
    }

    /// 静默窗口或硬上限任一到达就就绪
    pub(crate) fn is_ready(self, now: Instant, oldest: Instant, newest: Instant) -> bool {
        let quiet = now.duration_since(newest).as_millis() >= self.quiet_ms as u128;
        let max_wait = now.duration_since(oldest).as_millis() >= self.max_wait_ms as u128;
        quiet || max_wait
    }
}

/// 一段正在聚合的对话属于哪种场景
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scenario {
    /// 私聊
    Private,
    /// 群聊里被 @ 或叫名字
    Called,
    /// 群聊续聊：她最近在这个群说过话
    Active,
    /// 群聊旁观：群里的其他人正在聊，她没参与
    Ambient,
}

/// 四档场景的防抖策略
#[derive(Debug, Clone, Copy)]
pub(crate) struct CoalescePolicy {
    pub private: Window,
    pub called: Window,
    pub active: Window,
    pub ambient: Window,
}

impl CoalescePolicy {
    pub(crate) fn window(self, scenario: Scenario) -> Window {
        match scenario {
            Scenario::Private => self.private,
            Scenario::Called => self.called,
            Scenario::Active => self.active,
            Scenario::Ambient => self.ambient,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn quiet_window_releases_before_max_wait() {
        let now = Instant::now();
        let window = Window::new(1500, 8000);
        let oldest = now - Duration::from_millis(4000);
        let newest = now - Duration::from_millis(1500);
        assert!(window.is_ready(now, oldest, newest));
        let newest = now - Duration::from_millis(1499);
        assert!(!window.is_ready(now, oldest, newest));
    }

    #[test]
    fn max_wait_releases_even_while_talking() {
        let now = Instant::now();
        let window = Window::new(1500, 8000);
        let oldest = now - Duration::from_millis(8000);
        let newest = now - Duration::from_millis(100);
        assert!(window.is_ready(now, oldest, newest));
    }

    #[test]
    fn each_scenario_reads_its_own_window() {
        let policy = CoalescePolicy {
            private: Window::new(1, 1),
            called: Window::new(2, 2),
            active: Window::new(3, 3),
            ambient: Window::new(4, 4),
        };
        assert_eq!(policy.window(Scenario::Private), Window::new(1, 1));
        assert_eq!(policy.window(Scenario::Called), Window::new(2, 2));
        assert_eq!(policy.window(Scenario::Active), Window::new(3, 3));
        assert_eq!(policy.window(Scenario::Ambient), Window::new(4, 4));
    }
}
