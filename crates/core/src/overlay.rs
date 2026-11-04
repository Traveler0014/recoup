//! 过场层的安全状态机：**任何情况下都不许把用户的屏幕留在黑屏上**。
//!
//! 职责：这是整个设计里唯一一个"能让人看不见自己桌面"的组件（跨屏、置顶、可全黑），
//! 所以它的失败模式被当成一等公民：所有退出路径都恰好演一次睁眼，外加一个
//! **不依赖页面活着**的硬看门狗。
//!
//! 关键决策与为什么：
//! - **状态机在 core、且是纯的**：只有这样才能穷举"done / skip / emergency / 降级 /
//!   暂停 / 页面崩掉"× 断言"最终回到 Idle 且恰好睁眼一次"。放在 shell 里就只能靠肉眼。
//! - **`end()` 幂等且恰好一次 `OpenNow`**：经典 bug 是"跳过时直接销毁窗口"，
//!   用户对着一片黑。这里用状态而不是调用方的自觉来保证。
//! - **看门狗与 WebView 无关**：`tick(now)` 只看时钟。页面卡住/渲染进程崩掉时，
//!   窗口还在、画布还黑——宿主必须能自己解除黑屏（`ForceHide`）。
//! - **`blink_budget` = 收拢时长 + 余量**：超过它还没听到"已到谷底"，就认定页面死了。
//!
//! 契约：调用方把每个动作翻译成页面/窗口操作；机器本身不碰任何 IO。
//! 参见 docs/explanation/decisions.md「过场层：一个窗口盖住整个虚拟桌面」。

use serde::{Deserialize, Serialize};

use crate::clock::Millis;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayState {
    /// 透明、什么都不画（**默认且唯一的稳态**）。
    Idle,
    /// 正在收拢（页面还黑得不够）。
    Closing,
    /// 谷底：全黑，等休息结束。
    Trough,
    /// 正在睁眼。
    Opening,
}

/// 宿主该对页面/窗口做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAction {
    None,
    /// 让页面开始收拢 → 谷底 → 舒张。
    StartBlink,
    /// 立刻睁眼（跳过剩余谷底）。
    OpenNow,
    /// 清画布 + 隐藏窗口：**宿主的兜底**，不依赖页面响应。
    ForceHide,
}

#[derive(Clone, Copy, Debug)]
pub struct OverlayMachine {
    pub state: OverlayState,
    /// 收拢后多久还没听到"已到谷底"就认为页面死了。
    pub blink_budget_ms: i64,
    /// 睁眼后多久还没听到"演完了"就强制隐藏。
    pub open_budget_ms: i64,
    deadline_ms: Millis,
    /// 统计（自检/周报要能看见兜底发生过几次）。
    pub opens: u32,
    pub force_hides: u32,
}

impl Default for OverlayMachine {
    fn default() -> Self {
        Self::new(500)
    }
}

impl OverlayMachine {
    /// `budget_margin_ms` 加在收拢时长之上。
    pub fn new(budget_margin_ms: i64) -> Self {
        Self {
            state: OverlayState::Idle,
            blink_budget_ms: 600 + budget_margin_ms,
            open_budget_ms: 900 + budget_margin_ms,
            deadline_ms: 0,
            opens: 0,
            force_hides: 0,
        }
    }

    /// 该不该对外表现为"盖着一层黑"（宿主可用它决定要不要显示窗口）。
    pub fn covers_screen(&self) -> bool {
        !matches!(self.state, OverlayState::Idle)
    }

    /// 开始一次眨眼。**已经在过场里时不叠加**：先保证把上一次收干净。
    pub fn start_blink(&mut self, now_ms: Millis, close_ms: i64) -> OverlayAction {
        if !matches!(self.state, OverlayState::Idle) {
            // 非稳态里再来一次：先强制清干净再开始，绝不留下"收拢中"的僵局。
            self.force_hides += 1;
            self.state = OverlayState::Idle;
        }
        self.blink_budget_ms = close_ms + 500;
        self.state = OverlayState::Closing;
        self.deadline_ms = now_ms + self.blink_budget_ms;
        OverlayAction::StartBlink
    }

    /// 页面报"首个暗帧已绘制"。
    ///
    /// `trough_ms` 是本次谷底预计持续的时间，`extra_ms` 是主题未就绪时允许的延长量。
    /// 必须在这里延长 deadline：谷底可能持续几十秒（整个休息时长），而收拢预算只有几百毫秒。
    /// 不延长的话，看门狗会在进入谷底约 1 秒后把自己的画面收掉（旧版本的实际 bug）。
    pub fn on_dark(&mut self, now_ms: Millis, trough_ms: i64, extra_ms: i64) {
        if self.state == OverlayState::Closing {
            self.state = OverlayState::Trough;
            self.deadline_ms = now_ms + trough_ms.max(0) + extra_ms.max(0) + self.open_budget_ms;
        }
    }

    /// **任何退出路径**都要调它：跳过 / 应急 / 推后 / 降级 / 暂停 / 正常结束。
    /// 幂等：已经睁眼或已经空闲时不再动作。
    pub fn end(&mut self, now_ms: Millis, open_ms: i64) -> OverlayAction {
        match self.state {
            OverlayState::Closing | OverlayState::Trough => {
                self.state = OverlayState::Opening;
                self.deadline_ms = now_ms + open_ms.max(1) + 500;
                OverlayAction::OpenNow
            }
            OverlayState::Opening | OverlayState::Idle => OverlayAction::None,
        }
    }

    /// 页面报"睁眼演完了"。
    pub fn on_opened(&mut self) {
        if self.state == OverlayState::Opening {
            self.state = OverlayState::Idle;
            self.opens += 1;
        }
    }

    /// 硬看门狗：只看时钟。页面/渲染进程死掉时，这是**宿主唯一能自己解除黑屏**的手段。
    pub fn tick(&mut self, now_ms: Millis) -> OverlayAction {
        if matches!(self.state, OverlayState::Idle) {
            return OverlayAction::None;
        }
        if now_ms > self.deadline_ms {
            self.state = OverlayState::Idle;
            self.force_hides += 1;
            return OverlayAction::ForceHide;
        }
        OverlayAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Millis = 1_700_000_000_000;
    const CLOSE: i64 = 600;
    const OPEN: i64 = 900;

    /// 一次完整眨眼。
    fn blink(m: &mut OverlayMachine) {
        assert_eq!(m.start_blink(T, CLOSE), OverlayAction::StartBlink);
        m.on_dark(T, 5000, 0);
        assert_eq!(m.state, OverlayState::Trough);
    }

    #[test]
    fn normal_done_path_opens_exactly_once() {
        let mut m = OverlayMachine::default();
        blink(&mut m);
        assert_eq!(m.end(T + 5000, OPEN), OverlayAction::OpenNow, "到点睁眼");
        assert_eq!(
            m.end(T + 5001, OPEN),
            OverlayAction::None,
            "幂等：不再重复睁眼"
        );
        m.on_opened();
        assert_eq!(m.state, OverlayState::Idle);
        assert_eq!(m.opens, 1);
        assert_eq!(m.force_hides, 0);
        assert!(!m.covers_screen());
    }

    #[test]
    fn every_exit_path_leaves_the_overlay_open_and_idle() {
        // 穷举退出路径：它们的共同契约只有一条——**恰好一次睁眼，最终回到 Idle**。
        for path in [
            "done",
            "skip",
            "emergency",
            "postpone",
            "pause",
            "theme_timeout_degrade",
        ] {
            let mut m = OverlayMachine::default();
            blink(&mut m);
            assert_eq!(
                m.end(T + 1000, OPEN),
                OverlayAction::OpenNow,
                "路径 {path} 必须睁眼"
            );
            m.on_opened();
            assert_eq!(m.state, OverlayState::Idle, "路径 {path} 必须回到 Idle");
            assert_eq!(m.opens, 1, "路径 {path} 恰好睁眼一次");
            assert!(!m.covers_screen(), "路径 {path} 不能留在黑屏上");
        }
    }

    #[test]
    fn end_before_the_blink_even_started_is_harmless() {
        // 比如"预告期就被跳过"：还没收拢，不需要睁眼，也不能留下黑屏。
        let mut m = OverlayMachine::default();
        assert_eq!(m.end(T, OPEN), OverlayAction::None);
        assert_eq!(m.state, OverlayState::Idle);
        assert!(!m.covers_screen());
    }

    #[test]
    fn watchdog_force_hides_when_the_page_is_dead() {
        // 页面从没报过 dark（渲染进程崩了/卡了）：宿主必须自己解除黑屏。
        let mut m = OverlayMachine::default();
        m.start_blink(T, CLOSE);
        assert_eq!(m.tick(T + CLOSE + 400), OverlayAction::None, "预算内先等");
        assert_eq!(
            m.tick(T + CLOSE + 600),
            OverlayAction::ForceHide,
            "超预算必须兜底"
        );
        assert_eq!(m.state, OverlayState::Idle);
        assert_eq!(m.force_hides, 1);
        assert!(!m.covers_screen());
    }

    #[test]
    fn trough_does_not_trip_the_watchdog() {
        // 谷底持续 5 秒：deadline 必须被延长到谷底之后，而不是收拢预算之后。
        let mut m = OverlayMachine::default();
        assert_eq!(m.start_blink(T, CLOSE), OverlayAction::StartBlink);
        m.on_dark(T + 50, 5000, 0);
        assert_eq!(
            m.tick(T + CLOSE + 600),
            OverlayAction::None,
            "谷底期间不得兜底"
        );
        assert_eq!(m.end(T + 6000, OPEN), OverlayAction::OpenNow);
        m.on_opened();
        assert_eq!(m.state, OverlayState::Idle);
    }

    #[test]
    fn watchdog_also_covers_a_stuck_open() {
        let mut m = OverlayMachine::default();
        blink(&mut m);
        assert_eq!(m.end(T + 1000, OPEN), OverlayAction::OpenNow);
        // 页面报"睁眼演完"之前就死了：也不能留在半亮的黑幕上
        assert_eq!(m.tick(T + 1000 + OPEN + 600), OverlayAction::ForceHide);
        assert_eq!(m.state, OverlayState::Idle);
    }

    #[test]
    fn starting_while_closing_does_not_stack_and_does_not_strand_black() {
        let mut m = OverlayMachine::default();
        blink(&mut m);
        let a = m.start_blink(T + 100, CLOSE);
        assert_eq!(a, OverlayAction::StartBlink);
        assert_eq!(m.state, OverlayState::Closing, "重新开始而不是叠加");
        assert!(m.force_hides >= 1, "上一次被记为兜底清理");
        assert_eq!(m.end(T + 200, OPEN), OverlayAction::OpenNow);
        m.on_opened();
        assert_eq!(m.state, OverlayState::Idle);
    }

    #[test]
    fn covers_screen_is_false_only_when_idle() {
        let mut m = OverlayMachine::default();
        assert!(!m.covers_screen());
        blink(&mut m);
        assert!(m.covers_screen(), "收拢期也算盖着（还没睁眼）");
        m.end(T + 1000, OPEN);
        assert!(m.covers_screen(), "睁眼过程中仍然盖着");
        m.on_opened();
        assert!(!m.covers_screen());
    }
}
