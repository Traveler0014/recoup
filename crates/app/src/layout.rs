//! 休息表面的铺法、进出和通知位置。
//! 这里不算像素、不调用 Win32，裁切和居中的矩形可以在 Linux 上对。

/// 一块屏的 `rcMonitor`，含任务栏。原点可以是负的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// 按比例放大到盖住客户区，多出来的边裁掉。配了照片之后的缺省。
    Crop,
    /// 源整张，目标整块客户区，不保比例。
    Stretch,
    /// 整张可见。比窗口大时按比例缩进，比窗口小时不放大。
    Center,
    /// 按原像素尺寸重复，不先做一张全屏结果图。
    Tile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blit {
    pub src: Rect,
    pub dst: Rect,
    /// 裁切、拉伸、居中各做一张客户区大小的结果图。平铺不做。
    pub bakes_result: bool,
}

pub const NOTIFY_W: i32 = 480;
pub const NOTIFY_H: i32 = 200;
pub const NOTIFY_RIGHT: i32 = 24;
pub const NOTIFY_BOTTOM: i32 = 72;

pub const EDGE_PX: i32 = 8;
pub const SENTENCE_BAND: i32 = 48;

/// 居中留下的边。不是纯黑。
pub const LETTERBOX_RGB: [u8; 3] = [0x17, 0x20, 0x28];
/// 还没低于 `clear` 时的边缘。
pub const EDGE_WAITING_RGB: [u8; 3] = [0x3A, 0x34, 0x2C];
/// 这次打开的项都低于 `clear` 之后的边缘。上面不写名称，也不写数字。
pub const EDGE_CLEAR_RGB: [u8; 3] = [0x6E, 0x8F, 0x78];

pub const DEFAULT_MOTION_MS: u32 = 400;
pub const MAX_MOTION_MS: u32 = 2_000;
/// 定时器晚一拍仍算到点。超过这段再加这么多毫秒还没停，就拆窗口。
pub const MOTION_LATE_MS: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    Fade,
    Slide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub alpha: u8,
    pub dy: i32,
    pub done: bool,
    /// 超过配置的时长还停在动画里。调用方应立刻拆窗口。
    pub overrun: bool,
}

pub fn place(fit: Fit, img_w: i32, img_h: i32, client_w: i32, client_h: i32) -> Blit {
    let empty = Blit {
        src: Rect { x: 0, y: 0, w: 0, h: 0 },
        dst: Rect { x: 0, y: 0, w: 0, h: 0 },
        bakes_result: false,
    };
    if img_w <= 0 || img_h <= 0 || client_w <= 0 || client_h <= 0 {
        return empty;
    }
    let src_full = Rect { x: 0, y: 0, w: img_w, h: img_h };
    let dst_full = Rect { x: 0, y: 0, w: client_w, h: client_h };
    match fit {
        Fit::Stretch => Blit {
            src: src_full,
            dst: dst_full,
            bakes_result: true,
        },
        Fit::Crop => Blit {
            src: crop_src(img_w, img_h, client_w, client_h),
            dst: dst_full,
            bakes_result: true,
        },
        Fit::Center => Blit {
            src: src_full,
            dst: center_dst(img_w, img_h, client_w, client_h),
            bakes_result: true,
        },
        Fit::Tile => Blit {
            src: src_full,
            dst: src_full,
            bakes_result: false,
        },
    }
}

fn crop_src(img_w: i32, img_h: i32, client_w: i32, client_h: i32) -> Rect {
    let iw = img_w as i64;
    let ih = img_h as i64;
    let cw = client_w as i64;
    let ch = client_h as i64;
    if iw * ch >= ih * cw {
        let src_w = ((ih * cw) / ch).clamp(1, iw) as i32;
        Rect {
            x: (img_w - src_w) / 2,
            y: 0,
            w: src_w,
            h: img_h,
        }
    } else {
        let src_h = ((iw * ch) / cw).clamp(1, ih) as i32;
        Rect {
            x: 0,
            y: (img_h - src_h) / 2,
            w: img_w,
            h: src_h,
        }
    }
}

fn center_dst(img_w: i32, img_h: i32, client_w: i32, client_h: i32) -> Rect {
    let (dw, dh) = if img_w <= client_w && img_h <= client_h {
        (img_w, img_h)
    } else {
        let iw = img_w as i64;
        let ih = img_h as i64;
        let cw = client_w as i64;
        let ch = client_h as i64;
        if iw * ch >= ih * cw {
            let dh = ((ih * cw) / iw).clamp(1, ch) as i32;
            (client_w, dh)
        } else {
            let dw = ((iw * ch) / ih).clamp(1, cw) as i32;
            (dw, client_h)
        }
    };
    Rect {
        x: (client_w - dw) / 2,
        y: (client_h - dh) / 2,
        w: dw,
        h: dh,
    }
}

/// 平铺的左上角。步长是原图像素，不按客户区放大。
#[cfg(test)]
pub fn tile_origins(img_w: i32, img_h: i32, client_w: i32, client_h: i32) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    if img_w <= 0 || img_h <= 0 || client_w <= 0 || client_h <= 0 {
        return out;
    }
    let mut y = 0;
    while y < client_h {
        let mut x = 0;
        while x < client_w {
            out.push((x, y));
            x += img_w;
        }
        y += img_h;
    }
    out
}

/// 一张 32 位结果图的字节数。平铺是 0。这是缓冲大小，不是工作集。
#[cfg(test)]
pub fn result_bytes(client_w: i32, client_h: i32, fit: Fit) -> usize {
    if !place(fit, 1, 1, client_w, client_h).bakes_result {
        return 0;
    }
    (client_w as usize)
        .saturating_mul(client_h as usize)
        .saturating_mul(4)
}

pub fn window_rect(mon: &Monitor) -> Rect {
    Rect {
        x: mon.x,
        y: mon.y,
        w: mon.w,
        h: mon.h,
    }
}

#[cfg(test)]
pub fn cover_rects(monitors: &[Monitor]) -> Vec<Rect> {
    monitors.iter().map(window_rect).collect()
}

pub fn notify_rect(mon: &Monitor) -> Rect {
    let w = NOTIFY_W.min(mon.w.max(1));
    let h = NOTIFY_H.min(mon.h.max(1));
    let x = (mon.x + mon.w - w - NOTIFY_RIGHT).max(mon.x);
    let y = (mon.y + mon.h - h - NOTIFY_BOTTOM).max(mon.y);
    Rect { x, y, w, h }
}

/// 光标落在哪块屏。落在缝上时用第一块。
pub fn monitor_index(x: i32, y: i32, monitors: &[Monitor]) -> usize {
    monitors
        .iter()
        .position(|m| x >= m.x && y >= m.y && x < m.x.saturating_add(m.w) && y < m.y.saturating_add(m.h))
        .unwrap_or(0)
}

pub fn frame(
    kind: MotionKind,
    entering: bool,
    elapsed_ms: u32,
    duration_ms: u32,
    height: i32,
) -> Frame {
    let height = height.max(0);
    let overrun = duration_ms > 0 && elapsed_ms > duration_ms.saturating_add(MOTION_LATE_MS);
    let done = duration_ms == 0 || elapsed_ms >= duration_ms;
    let elapsed = if duration_ms == 0 {
        0
    } else {
        elapsed_ms.min(duration_ms)
    };
    let along = if duration_ms == 0 {
        255
    } else {
        (255u32 * elapsed / duration_ms) as u8
    };
    let traveled = if duration_ms == 0 {
        height
    } else {
        (i64::from(height) * i64::from(elapsed) / i64::from(duration_ms)) as i32
    };
    let (alpha, dy) = match (kind, entering) {
        (MotionKind::Fade, true) => (along, 0),
        (MotionKind::Fade, false) => (255 - along, 0),
        (MotionKind::Slide, true) => (255, height - traveled),
        (MotionKind::Slide, false) => (255, traveled),
    };
    Frame {
        alpha,
        dy,
        done,
        overrun,
    }
}

pub const END_COMMAND: u32 = 1;
/// `BN_CLICKED`。焦点进出是 6 和 7，不能当成点击。
pub const CLICK_NOTIFY: u32 = 0;

/// 只有点击才结束试看。按钮失焦、被拆掉时的通知不是点击。
pub fn command_from_click(control_id: u32, notify: u32, source: isize, end_button: isize) -> u32 {
    if notify != CLICK_NOTIFY {
        return 0;
    }
    if end_button != 0 && source == end_button {
        END_COMMAND
    } else {
        control_id
    }
}

/// 短句窗口穿透点击，也不激活，键盘到不了。试看的 Esc 只能走热键。
pub fn exercise_escape_uses_hotkey(exercise: bool) -> bool {
    exercise
}

/// 一次把退出状态读完。调用方只许锁一次。
pub fn still_exiting(phase_is_exit: bool, any_window: bool) -> bool {
    phase_is_exit && any_window
}

/// 网页准备好之后怎么出现。滑入必须是不透明的，淡入才从全透明开始。
pub fn page_reveal(motion: MotionKind) -> PageReveal {
    match motion {
        MotionKind::Fade => PageReveal { alpha: 0, slides: false },
        MotionKind::Slide => PageReveal { alpha: 255, slides: true },
    }
}

/// 进出结束都拆掉分层，滑入也不能留着全透明的分层窗口。
pub fn snap_clears_layered(motion: MotionKind) -> bool {
    let _ = motion;
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageReveal {
    pub alpha: u8,
    pub slides: bool,
}

/// 先绑新的父窗口，再拆旧的。两边的句柄不能是同一批。
pub fn refit_pages(old: &[isize], new_hosts: &[isize]) -> (Vec<isize>, Vec<isize>) {
    (new_hosts.to_vec(), old.to_vec())
}

/// 换屏时进出还没完，就停在当前这一帧，不把窗口先放回屏上再加一次剩余偏移。
/// 已经晚于时长加宽限的，要拆掉，不能当成正常结束留在屏上。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefitMotion {
    Continue { alpha: u8, dy: i32 },
    Finished,
    Overrun,
}

pub fn refit_while_entering(
    motion: MotionKind,
    elapsed_ms: u32,
    duration_ms: u32,
    height: i32,
) -> RefitMotion {
    let frame = frame(motion, true, elapsed_ms, duration_ms, height);
    if frame.overrun {
        return RefitMotion::Overrun;
    }
    if frame.done {
        return RefitMotion::Finished;
    }
    let alpha = match motion {
        MotionKind::Fade => frame.alpha,
        MotionKind::Slide => 255,
    };
    RefitMotion::Continue { alpha, dy: frame.dy }
}

/// 进入还没完时，图片先不要露在终点，等当前这一帧摆好再出现。
pub fn hold_image_until_frame(entering: bool) -> bool {
    entering
}

/// 进入中的新窗口还藏着。先摆好并露出来，再拆旧窗口，中间才不会露出桌面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefitHandoff {
    ShowThenDrop,
    DropOld,
}

pub fn refit_handoff(entering: bool) -> RefitHandoff {
    if entering {
        RefitHandoff::ShowThenDrop
    } else {
        RefitHandoff::DropOld
    }
}

/// 进入已经超时。先拆掉还拿着的旧窗口，再做可能堵住的关闭。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Teardown {
    DropTracked,
    Close,
}

pub fn overrun_teardown() -> [Teardown; 2] {
    [Teardown::DropTracked, Teardown::Close]
}

/// 关闭过程中才创建出来的控件要关掉。会话已经没了也一样。
pub fn late_controller_must_close(session_open: bool, closing: bool) -> bool {
    !session_open || closing
}

/// 还有控件没关时，不能删它占着的配置目录。
pub fn may_delete_profile(unclosed: usize) -> bool {
    unclosed == 0
}

/// 泵消息的结果。退出不能再当成「还有消息」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PumpStep {
    Empty,
    Message,
    Quit,
}

/// 只有普通消息才继续抽队列。退出或空队列都停，关闭才能结束。
pub fn continue_pump(step: PumpStep) -> bool {
    step == PumpStep::Message
}

/// 进入收成停留时，页面要吃点击。短句一直穿透。
pub fn clear_click_through_on_settle(sentence: bool) -> bool {
    !sentence
}

/// 只有导航已经成功，换屏才把网页露出来。
pub fn reveal_on_refit(already_revealed: bool) -> bool {
    already_revealed
}

/// 控件完成时用创建回调自己带的父窗口，不用完成序号去取列表。
pub fn parent_for_completion(handler_hwnd: isize, completion_index: usize, hwnds: &[isize]) -> isize {
    let _ = (completion_index, hwnds);
    handler_hwnd
}

/// 网页这条路失败时画什么。有图就用图，否则是短句和边缘。
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Painted {
    Sentence,
    Image,
}

#[cfg(test)]
pub fn fallback_paint(has_image: bool) -> Painted {
    if has_image {
        Painted::Image
    } else {
        Painted::Sentence
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(x: i32, y: i32, w: i32, h: i32) -> Monitor {
        Monitor { x, y, w, h }
    }

    #[test]
    fn crop_on_a_wider_screen_cuts_the_top_and_bottom() {
        let blit = place(Fit::Crop, 1920, 1080, 2560, 1080);
        assert_eq!(blit.src, Rect { x: 0, y: 135, w: 1920, h: 810 });
        assert_eq!(blit.dst, Rect { x: 0, y: 0, w: 2560, h: 1080 });
        assert!(blit.bakes_result);
    }

    #[test]
    fn crop_on_a_taller_screen_cuts_the_sides() {
        let blit = place(Fit::Crop, 1920, 1080, 1920, 1200);
        assert_eq!(blit.src, Rect { x: 96, y: 0, w: 1728, h: 1080 });
        assert_eq!(blit.dst, Rect { x: 0, y: 0, w: 1920, h: 1200 });
    }

    #[test]
    fn crop_still_enlarges_a_small_image_and_center_does_not() {
        let crop = place(Fit::Crop, 100, 50, 200, 200);
        assert_eq!(crop.src, Rect { x: 25, y: 0, w: 50, h: 50 });
        assert_eq!(crop.dst.w, 200);
        let center = place(Fit::Center, 100, 50, 200, 200);
        assert_eq!(center.src, Rect { x: 0, y: 0, w: 100, h: 50 });
        assert_eq!(center.dst, Rect { x: 50, y: 75, w: 100, h: 50 });
    }

    #[test]
    fn stretch_ignores_aspect_and_center_letterboxes_a_wide_photo() {
        let stretch = place(Fit::Stretch, 3840, 2160, 1920, 1200);
        assert_eq!(stretch.src.w, 3840);
        assert_eq!(stretch.dst, Rect { x: 0, y: 0, w: 1920, h: 1200 });
        let center = place(Fit::Center, 3840, 2160, 1920, 1200);
        assert_eq!(center.dst, Rect { x: 0, y: 60, w: 1920, h: 1080 });
        assert_ne!(LETTERBOX_RGB, [0, 0, 0]);
    }

    #[test]
    fn same_aspect_crop_uses_the_whole_image() {
        let blit = place(Fit::Crop, 1920, 1080, 1920, 1080);
        assert_eq!(blit.src, Rect { x: 0, y: 0, w: 1920, h: 1080 });
        assert_eq!(blit.dst.w, 1920);
    }

    #[test]
    fn tile_keeps_native_pixels_and_skips_the_fullscreen_buffer() {
        let blit = place(Fit::Tile, 80, 48, 200, 100);
        assert!(!blit.bakes_result);
        assert_eq!(blit.dst, Rect { x: 0, y: 0, w: 80, h: 48 });
        assert_eq!(
            tile_origins(80, 48, 200, 90),
            vec![(0, 0), (80, 0), (160, 0), (0, 48), (80, 48), (160, 48)]
        );
        assert_eq!(result_bytes(1920, 1080, Fit::Tile), 0);
    }

    #[test]
    fn each_monitor_gets_its_own_result_not_one_spanned_bitmap() {
        let one = result_bytes(1920, 1080, Fit::Crop);
        assert_eq!(one, 8_294_400);
        assert_eq!(one + one, 16_588_800);
        assert_eq!(result_bytes(3840, 1080, Fit::Stretch), 16_588_800);
        let monitors = [mon(0, 0, 1920, 1080), mon(1920, 0, 1920, 1080)];
        let rects = cover_rects(&monitors);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].w, 1920);
        assert_eq!(rects[1].x, 1920);
    }

    #[test]
    fn staggered_monitors_do_not_cover_the_empty_corner() {
        let monitors = [mon(0, 0, 1920, 1080), mon(-1000, 200, 1280, 1024)];
        let rects = cover_rects(&monitors);
        assert_eq!(rects[1], Rect { x: -1000, y: 200, w: 1280, h: 1024 });
        assert!(rects.iter().all(|r| r.w != 2920));
    }

    #[test]
    fn notify_follows_the_cursor_monitor() {
        let monitors = [mon(0, 0, 1920, 1080), mon(-1920, 0, 1920, 1080)];
        let index = monitor_index(-100, 40, &monitors);
        assert_eq!(index, 1);
        assert_eq!(
            notify_rect(&monitors[index]),
            Rect { x: -504, y: 808, w: 480, h: 200 }
        );
        assert_ne!(notify_rect(&monitors[index]).x, notify_rect(&monitors[0]).x);
    }

    #[test]
    fn fade_and_slide_share_one_clock_and_overrun_is_past_the_duration() {
        let enter = frame(MotionKind::Fade, true, 0, 400, 1000);
        assert_eq!(enter.alpha, 0);
        assert!(!enter.done);
        let mid = frame(MotionKind::Fade, true, 200, 400, 1000);
        assert_eq!(mid.alpha, 127);
        let end = frame(MotionKind::Fade, true, 400, 400, 1000);
        assert_eq!(end.alpha, 255);
        assert!(end.done);
        assert!(!end.overrun);
        let out = frame(MotionKind::Fade, false, 200, 400, 1000);
        assert_eq!(out.alpha, 128);
        let slide_in = frame(MotionKind::Slide, true, 0, 400, 1000);
        assert_eq!(slide_in.dy, 1000);
        assert_eq!(slide_in.alpha, 255);
        let slide_mid = frame(MotionKind::Slide, true, 200, 400, 1000);
        assert_eq!(slide_mid.dy, 500);
        let slide_out = frame(MotionKind::Slide, false, 400, 400, 1000);
        assert_eq!(slide_out.dy, 1000);
        assert!(slide_out.done);
        let late = frame(MotionKind::Fade, true, 401, 400, 1000);
        assert!(late.done);
        assert!(!late.overrun);
        let stalled = frame(MotionKind::Fade, true, 400 + MOTION_LATE_MS + 1, 400, 1000);
        assert!(stalled.overrun);
    }

    #[test]
    fn edge_colors_differ_and_neither_is_black() {
        assert_ne!(EDGE_WAITING_RGB, EDGE_CLEAR_RGB);
        assert_ne!(EDGE_WAITING_RGB, [0, 0, 0]);
        assert_ne!(EDGE_CLEAR_RGB, [0, 0, 0]);
        assert!(EDGE_PX > 0 && SENTENCE_BAND > EDGE_PX);
    }

    #[test]
    fn a_failed_page_with_an_image_paints_the_image() {
        assert_eq!(fallback_paint(true), Painted::Image);
        assert_eq!(fallback_paint(false), Painted::Sentence);
    }

    #[test]
    fn a_popup_end_button_is_the_end_command_even_when_its_id_is_zero() {
        assert_eq!(command_from_click(0, CLICK_NOTIFY, 42, 42), END_COMMAND);
        assert_eq!(command_from_click(0, CLICK_NOTIFY, 7, 42), 0);
        assert_eq!(command_from_click(11, CLICK_NOTIFY, 9, 42), 11);
        assert_eq!(command_from_click(END_COMMAND, 7, 42, 42), 0);
        assert_eq!(command_from_click(END_COMMAND, 6, 0, 0), 0);
        assert!(exercise_escape_uses_hotkey(true));
        assert!(!exercise_escape_uses_hotkey(false));
    }

    #[test]
    fn exit_state_is_one_snapshot() {
        assert!(still_exiting(true, true));
        assert!(!still_exiting(true, false));
        assert!(!still_exiting(false, true));
    }

    #[test]
    fn slide_reveal_is_opaque_and_both_motions_drop_the_layered_style() {
        assert_eq!(page_reveal(MotionKind::Slide).alpha, 255);
        assert!(page_reveal(MotionKind::Slide).slides);
        assert_eq!(page_reveal(MotionKind::Fade).alpha, 0);
        assert!(!page_reveal(MotionKind::Fade).slides);
        assert!(snap_clears_layered(MotionKind::Slide));
        assert!(snap_clears_layered(MotionKind::Fade));
    }

    #[test]
    fn a_display_change_keeps_the_current_slide_instead_of_restarting_it() {
        let mid = refit_while_entering(MotionKind::Slide, 200, 400, 1000);
        assert_eq!(mid, RefitMotion::Continue { alpha: 255, dy: 500 });
        let fade = refit_while_entering(MotionKind::Fade, 200, 400, 1000);
        assert_eq!(fade, RefitMotion::Continue { alpha: 127, dy: 0 });
        assert_eq!(
            refit_while_entering(MotionKind::Slide, 400, 400, 1000),
            RefitMotion::Finished
        );
        assert_eq!(
            refit_while_entering(MotionKind::Fade, 400 + MOTION_LATE_MS + 1, 400, 1000),
            RefitMotion::Overrun
        );
        assert!(hold_image_until_frame(true));
        assert!(!hold_image_until_frame(false));
        assert_eq!(refit_handoff(true), RefitHandoff::ShowThenDrop);
        assert_eq!(refit_handoff(false), RefitHandoff::DropOld);
        assert_eq!(
            overrun_teardown(),
            [Teardown::DropTracked, Teardown::Close]
        );
        assert!(late_controller_must_close(true, true));
        assert!(late_controller_must_close(false, false));
        assert!(!late_controller_must_close(true, false));
        assert!(!may_delete_profile(1));
        assert!(may_delete_profile(0));
        assert!(continue_pump(PumpStep::Message));
        assert!(!continue_pump(PumpStep::Empty));
        assert!(!continue_pump(PumpStep::Quit));
        assert!(clear_click_through_on_settle(false));
        assert!(!clear_click_through_on_settle(true));
        assert!(reveal_on_refit(true));
        assert!(!reveal_on_refit(false));
    }

    #[test]
    fn display_change_binds_the_new_parents_before_the_old_ones_go() {
        let (bind, destroy) = refit_pages(&[1, 2], &[3, 4]);
        assert_eq!(bind, vec![3, 4]);
        assert_eq!(destroy, vec![1, 2]);
        assert!(bind.iter().all(|hwnd| !destroy.contains(hwnd)));
    }

    #[test]
    fn an_out_of_order_controller_keeps_the_parent_it_was_created_with() {
        let hwnds = [10_isize, 20];
        assert_eq!(parent_for_completion(20, 0, &hwnds), 20);
        assert_ne!(parent_for_completion(20, 0, &hwnds), hwnds[0]);
        assert_eq!(parent_for_completion(10, 1, &hwnds), 10);
    }
}
