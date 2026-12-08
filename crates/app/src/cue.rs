//! 壳怎么用已经放行的开口。遍历不读种类；这里才读。
//! 台词用开口上的原文，不另写一句。

use std::path::{Path, PathBuf};

use recoup_core::{Body, Config, Presence};
use recoup_triggers::{walk, Choice, Kind, Request, Session, POSTURE, WATER};

use crate::bmp::{self, Raster};
use crate::layout::{Fit, MotionKind};

pub const HELP: &str = "\
recoup [--rest image|html|web] [--file 路径] [--url 网址] [--image 图片]
       [--fit crop|stretch|center|tile] [--motion fade|slide] [--motion-ms 毫秒]
       [--exercise posture|water|rest] [--dir 目录]

在 Windows 上常驻。采样这台电脑，身体模型照旧折叠。
姿势、喝水（以及烧屏）的开口弹出通知。对焦环、后台满了的开口自动进入休息。

没写休息内容时，每块屏自己画一条短句和屏幕边缘，不遮挡画面，也不把屏幕留黑。
配了才换下面的内容。铺法和进出放在这条命令上，不进身体模型：

  --rest image --file 图片
      本进程铺到每块屏。缺省按客户区裁切。--fit 还可以是 stretch、center、tile
  --rest html [--file 页面]
      本地 HTML。不给 --file 时用包内那页。休息打开时才创建 WebView2
  --rest web --url URL
      线上网页，地址要以 http:// 或 https:// 开头
  --image 图片
      网页或 HTML 打不开时改铺这张图。图片模式也可以用它代替 --file
  --motion fade|slide
      整窗淡入淡出，或滑入。缺省 fade。短句和边缘没有这段过场
  --motion-ms 毫秒
      进出的时长，缺省 400，最长 2000。到点就停；人离开或超时还没停就拆窗口

试看不写日常数据目录，用来马上看见两类操作：
  --exercise posture    弹出姿势那句，按钮是「切换」「点掉」
  --exercise water      弹出喝水那句，按钮是「一口」「一杯」「倒茶」「点掉」
  --exercise rest       进入休息。按 Esc 或「结束试看」离开
日常运行不加 --exercise。坐着累计过线后，壳自己弹出或进入休息。
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestMode {
    Sentence,
    Image,
    Html,
    Web,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exercise {
    Posture,
    Water,
    Rest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub rest: RestMode,
    pub file: Option<PathBuf>,
    pub url: Option<String>,
    pub image: Option<PathBuf>,
    pub fit: crate::layout::Fit,
    pub motion: crate::layout::MotionKind,
    pub motion_ms: u32,
    pub exercise: Option<Exercise>,
    pub dir: Option<PathBuf>,
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut rest = RestMode::Sentence;
    let mut file = None;
    let mut url = None;
    let mut image = None;
    let mut fit = crate::layout::Fit::Crop;
    let mut motion = crate::layout::MotionKind::Fade;
    let mut motion_ms = crate::layout::DEFAULT_MOTION_MS;
    let mut exercise = None;
    let mut dir = None;
    let mut it = argv.iter().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--rest" => {
                rest = match it.next().map(String::as_str) {
                    Some("sentence") => RestMode::Sentence,
                    Some("image") => RestMode::Image,
                    Some("html") => RestMode::Html,
                    Some("web") => RestMode::Web,
                    Some(other) => {
                        return Err(format!(
                            "--rest 只能是 sentence、image、html 或 web，收到 {other}"
                        ))
                    }
                    None => return Err("--rest 后面要跟 sentence、image、html 或 web".into()),
                };
            }
            "--file" => {
                file = Some(PathBuf::from(
                    it.next().ok_or("--file 后面要跟路径")?.as_str(),
                ));
            }
            "--url" => {
                url = Some(it.next().ok_or("--url 后面要跟网址")?.clone());
            }
            "--image" => {
                image = Some(PathBuf::from(
                    it.next().ok_or("--image 后面要跟图片路径")?.as_str(),
                ));
            }
            "--fit" => {
                fit = match it.next().map(String::as_str) {
                    Some("crop") => crate::layout::Fit::Crop,
                    Some("stretch") => crate::layout::Fit::Stretch,
                    Some("center") => crate::layout::Fit::Center,
                    Some("tile") => crate::layout::Fit::Tile,
                    Some(other) => {
                        return Err(format!(
                            "--fit 只能是 crop、stretch、center 或 tile，收到 {other}"
                        ))
                    }
                    None => return Err("--fit 后面要跟 crop、stretch、center 或 tile".into()),
                };
            }
            "--motion" => {
                motion = match it.next().map(String::as_str) {
                    Some("fade") => crate::layout::MotionKind::Fade,
                    Some("slide") => crate::layout::MotionKind::Slide,
                    Some(other) => {
                        return Err(format!("--motion 只能是 fade 或 slide，收到 {other}"))
                    }
                    None => return Err("--motion 后面要跟 fade 或 slide".into()),
                };
            }
            "--motion-ms" => {
                let raw = it.next().ok_or("--motion-ms 后面要跟毫秒")?;
                let ms: u32 = raw
                    .parse()
                    .map_err(|_| format!("--motion-ms 要是整数毫秒，收到 {raw}"))?;
                if ms > crate::layout::MAX_MOTION_MS {
                    return Err(format!(
                        "--motion-ms 最长 {} 毫秒，收到 {ms}",
                        crate::layout::MAX_MOTION_MS
                    ));
                }
                motion_ms = ms;
            }
            "--exercise" => {
                exercise = Some(match it.next().map(String::as_str) {
                    Some("posture") => Exercise::Posture,
                    Some("water") => Exercise::Water,
                    Some("rest") => Exercise::Rest,
                    Some(other) => {
                        return Err(format!(
                            "--exercise 只能是 posture、water 或 rest，收到 {other}"
                        ))
                    }
                    None => return Err("--exercise 后面要跟 posture、water 或 rest".into()),
                });
            }
            "--dir" => {
                dir = Some(PathBuf::from(
                    it.next().ok_or("--dir 后面要跟目录")?.as_str(),
                ));
            }
            "--help" | "-h" => {}
            other => return Err(format!("未知参数 {other}")),
        }
    }
    if rest == RestMode::Web {
        let Some(url) = url.as_deref() else {
            return Err("线上网页要带 --url，例如 --rest web --url https://example.com".into());
        };
        if !is_web_url(url) {
            return Err("线上网页的地址要以 http:// 或 https:// 开头".into());
        }
    }
    if rest == RestMode::Image && file.is_none() && image.is_none() {
        return Err("本地图片要带 --file 或 --image".into());
    }
    Ok(Args {
        rest,
        file,
        url,
        image,
        fit,
        motion,
        motion_ms,
        exercise,
        dir,
    })
}

pub fn is_web_url(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("https://") || url.starts_with("http://")
}

/// 通知还是休息。只看开口上已有的种类。
pub fn is_rest(req: &Request) -> bool {
    matches!(req.kind, Kind::Settle)
}

pub fn choices_for(id: &str) -> Vec<Choice> {
    match id {
        POSTURE => vec![Choice::Ok, Choice::Dismiss],
        WATER => vec![Choice::Sip, Choice::Cup, Choice::Void, Choice::Dismiss],
        _ => vec![Choice::Ok, Choice::Dismiss],
    }
}

pub fn choice_label(id: &str, choice: Choice) -> &'static str {
    match (id, choice) {
        (POSTURE, Choice::Ok) => "切换",
        (WATER, Choice::Sip) => "一口",
        (WATER, Choice::Cup) => "一杯",
        (WATER, Choice::Void) => "倒茶",
        (_, Choice::Dismiss) => "点掉",
        (_, Choice::Ok) => "接受",
        _ => "点掉",
    }
}

pub fn exercise_request(which: Exercise) -> Request {
    let cfg = Config::builtin();
    let mut body = Body::new(&cfg.rates);
    match which {
        Exercise::Posture => body.silt = cfg.lines.silt_line + 1,
        Exercise::Water => body.fresh = 0,
        Exercise::Rest => body.cramp = cfg.lines.cramp_line + 1,
    }
    opening_of(body)
}

pub fn opening_of(body: Body) -> Request {
    let cfg = Config::builtin();
    let presence = Presence {
        active_input: true,
        screen_on: true,
        locked: false,
        fullscreen: false,
        away: false,
    };
    walk(
        &body,
        &presence,
        &Session::default(),
        1,
        &[],
        &cfg.rates,
        &cfg.lines,
    )
    .opening
    .expect("这一拍应有开口")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopLayer {
    Rest,
    Notify,
}

/// 后抬的盖在上面。通知必须在休息之后，句子才看得见。
pub fn topmost_lift_order() -> [TopLayer; 2] {
    [TopLayer::Rest, TopLayer::Notify]
}

pub fn file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file:///");
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const REST_HTML: &str = include_str!("../assets/rest.html");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fallback {
    Sentence,
    Image { raster: Raster, fit: Fit },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Show {
    Sentence,
    Image { raster: Raster, fit: Fit },
    Page { url: String, fallback: Fallback },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfacePlan {
    pub show: Show,
    pub motion: MotionKind,
    pub motion_ms: u32,
    pub note: Option<String>,
}

/// 解码失败或页面文件不在时，表面仍然打开，退回短句和边缘；有图则用图。
pub fn prepare_rest(args: &Args, text: &str, dir: &Path) -> SurfacePlan {
    let (fallback, fallback_note) = fallback_of(args);
    let finish = |show, note: Option<String>| SurfacePlan {
        show,
        motion: args.motion,
        motion_ms: args.motion_ms,
        note: match (note, fallback_note.clone()) {
            (Some(a), Some(b)) => Some(format!("{a}；{b}")),
            (Some(a), None) => Some(a),
            (None, other) => other,
        },
    };
    match args.rest {
        RestMode::Sentence => finish(Show::Sentence, None),
        RestMode::Image => {
            let Some(path) = args.file.as_ref().or(args.image.as_ref()) else {
                return finish(
                    Show::Sentence,
                    Some("本地图片要带 --file 或 --image".into()),
                );
            };
            match read_raster(path) {
                Ok(raster) => finish(
                    Show::Image {
                        raster,
                        fit: args.fit,
                    },
                    None,
                ),
                Err(note) => finish(Show::Sentence, Some(note)),
            }
        }
        RestMode::Html => match html_url(args, text, dir) {
            Ok(url) => finish(Show::Page { url, fallback }, None),
            Err(note) => match fallback {
                Fallback::Image { raster, fit } => {
                    finish(Show::Image { raster, fit }, Some(note))
                }
                Fallback::Sentence => finish(Show::Sentence, Some(note)),
            },
        },
        RestMode::Web => {
            let url = args.url.clone().unwrap_or_default();
            if is_web_url(&url) {
                finish(Show::Page { url, fallback }, None)
            } else {
                finish(
                    Show::Sentence,
                    Some("线上网页的地址要以 http:// 或 https:// 开头".into()),
                )
            }
        }
    }
}

fn read_raster(path: &Path) -> Result<Raster, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("打不开图片：{e}"))?;
    bmp::decode_raster(&bytes).map_err(|e| format!("{}：{e}", path.display()))
}

fn fallback_of(args: &Args) -> (Fallback, Option<String>) {
    let Some(path) = args.image.as_ref() else {
        return (Fallback::Sentence, None);
    };
    if args.rest == RestMode::Image {
        return (Fallback::Sentence, None);
    }
    match read_raster(path) {
        Ok(raster) => (
            Fallback::Image {
                raster,
                fit: args.fit,
            },
            None,
        ),
        Err(note) => (Fallback::Sentence, Some(note)),
    }
}

fn html_url(args: &Args, text: &str, dir: &Path) -> Result<String, String> {
    let path = if let Some(path) = &args.file {
        if !path.is_file() {
            return Err(format!("找不到本地 HTML：{}", path.display()));
        }
        path.clone()
    } else {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join("rest.html");
        let page = REST_HTML.replace("{{TEXT}}", &escape_html(text));
        std::fs::write(&path, page).map_err(|e| e.to_string())?;
        path
    };
    Ok(file_url(&path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use recoup_triggers::{CRAMP, FILM, STUCK};

    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("recoup".to_string())
            .chain(args.iter().map(|s| (*s).to_string()))
            .collect()
    }

    #[test]
    fn default_rest_is_the_sentence_and_the_edge() {
        let args = parse(&argv(&[])).unwrap();
        assert_eq!(args.rest, RestMode::Sentence);
        assert!(args.file.is_none());
        assert!(args.url.is_none());
        assert!(args.image.is_none());
        assert_eq!(args.fit, Fit::Crop);
        assert_eq!(args.motion, MotionKind::Fade);
        assert_eq!(args.motion_ms, 400);
        assert!(args.exercise.is_none());
        let plan = prepare_rest(&args, "一句", Path::new("."));
        assert!(matches!(plan.show, Show::Sentence));
        assert!(plan.note.is_none());
    }

    #[test]
    fn image_html_and_web_parse_with_fit_and_motion() {
        assert_eq!(
            parse(&argv(&["--rest", "html"])).unwrap().rest,
            RestMode::Html
        );
        let web = parse(&argv(&[
            "--rest",
            "web",
            "--url",
            "https://example.com/a",
            "--image",
            "C:\\photo.png",
            "--motion",
            "slide",
            "--motion-ms",
            "240",
        ]))
        .unwrap();
        assert_eq!(web.rest, RestMode::Web);
        assert_eq!(web.url.as_deref(), Some("https://example.com/a"));
        assert_eq!(web.image.unwrap(), PathBuf::from("C:\\photo.png"));
        assert_eq!(web.motion, MotionKind::Slide);
        assert_eq!(web.motion_ms, 240);
        let image = parse(&argv(&[
            "--rest",
            "image",
            "--file",
            "C:\\a.bmp",
            "--fit",
            "center",
        ]))
        .unwrap();
        assert_eq!(image.file.unwrap(), PathBuf::from("C:\\a.bmp"));
        assert_eq!(image.fit, Fit::Center);
        assert!(parse(&argv(&["--rest", "image"])).is_err());
        assert!(parse(&argv(&["--motion-ms", "9000"])).is_err());
    }

    #[test]
    fn web_requires_an_http_url() {
        assert!(parse(&argv(&["--rest", "web"])).is_err());
        assert!(parse(&argv(&["--rest", "web", "--url", "file:///c:/a.html"])).is_err());
    }

    #[test]
    fn posture_and_water_are_notifications_and_keep_the_sentence() {
        let posture = exercise_request(Exercise::Posture);
        assert_eq!(posture.id, POSTURE);
        assert!(!is_rest(&posture));
        assert_eq!(
            posture.text,
            "人像外卖面一样坐坨了，坐着闭眼拌不开，起来走两步抖散"
        );
        assert_eq!(choices_for(posture.id), vec![Choice::Ok, Choice::Dismiss]);
        assert_eq!(choice_label(posture.id, Choice::Ok), "切换");

        let water = exercise_request(Exercise::Water);
        assert_eq!(water.id, WATER);
        assert!(!is_rest(&water));
        assert_eq!(water.text, "壶里白水见底了，续一口，或者续一杯");
        assert_eq!(
            choices_for(water.id),
            vec![Choice::Sip, Choice::Cup, Choice::Void, Choice::Dismiss]
        );
    }

    #[test]
    fn water_both_over_line_keeps_the_joined_sentence() {
        let cfg = Config::builtin();
        let mut body = Body::new(&cfg.rates);
        body.fresh = 0;
        body.prepee = cfg.lines.prepee_line + 1;
        let req = opening_of(body);
        assert_eq!(req.id, WATER);
        assert_eq!(
            req.text,
            "壶里白水见底了，续一口，或者续一杯泡好的茶攒够一壶了，一次倒掉"
        );
    }

    #[test]
    fn settle_openings_enter_rest_with_the_original_sentence() {
        let rest = exercise_request(Exercise::Rest);
        assert_eq!(rest.id, CRAMP);
        assert!(is_rest(&rest));
        assert_eq!(rest.text, "对焦环卡死在近处了，看远处几分钟拧松上点润滑");

        let cfg = Config::builtin();
        let mut body = Body::new(&cfg.rates);
        body.stuck = cfg.lines.stuck_line + 1;
        let stuck = opening_of(body);
        assert_eq!(stuck.id, STUCK);
        assert!(is_rest(&stuck));
        assert_eq!(stuck.text, "脑子后台挂满了，离开屏幕划掉几个");
    }

    #[test]
    fn film_whisper_stays_a_notification() {
        let cfg = Config::builtin();
        let mut body = Body::new(&cfg.rates);
        body.film = cfg.lines.film_line + 1;
        let req = opening_of(body);
        assert_eq!(req.id, FILM);
        assert!(!is_rest(&req));
        assert_eq!(req.text, "视网膜快烧屏了，移开视线眨一分钟刷新");
    }

    #[test]
    fn file_url_encodes_spaces() {
        assert_eq!(
            file_url(Path::new("C:\\a b\\x.html")),
            "file:///C:/a%20b/x.html"
        );
    }

    #[test]
    fn bundled_html_keeps_the_motion_and_escapes_the_sentence() {
        let dir = std::env::temp_dir().join(format!("recoup-html-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let args = parse(&argv(&["--rest", "html"])).unwrap();
        let prepared = prepare_rest(&args, "a<b>&c", &dir);
        let Show::Page { url, fallback } = prepared.show else {
            panic!("html");
        };
        assert!(matches!(fallback, Fallback::Sentence));
        assert!(url.starts_with("file:///"));
        let page = std::fs::read_to_string(dir.join("rest.html")).unwrap();
        assert!(page.contains("@keyframes breathe"));
        assert!(page.contains("a&lt;b&gt;&amp;c"));
        assert!(!page.contains("{{TEXT}}"));
        assert!(!page.contains("a<b>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_image_falls_back_to_the_sentence_and_a_page_keeps_its_url() {
        let missing = parse(&argv(&["--rest", "image", "--file", "C:\\no-such.bmp"])).unwrap();
        let plan = prepare_rest(&missing, "一句", Path::new("."));
        assert!(matches!(plan.show, Show::Sentence));
        assert!(plan.note.unwrap().contains("打不开图片"));

        let web = parse(&argv(&["--rest", "web", "--url", "https://example.com/a"])).unwrap();
        let plan = prepare_rest(&web, "一句", Path::new("."));
        match plan.show {
            Show::Page { url, fallback } => {
                assert_eq!(url, "https://example.com/a");
                assert!(matches!(fallback, Fallback::Sentence));
            }
            other => panic!("{other:?}"),
        }
        assert!(plan.note.is_none());
    }

    #[test]
    fn notification_is_lifted_after_rest() {
        let order = topmost_lift_order();
        assert_eq!(order, [TopLayer::Rest, TopLayer::Notify]);
    }

    #[test]
    fn help_names_the_three_rest_modes() {
        assert!(HELP.contains("--rest image"));
        assert!(HELP.contains("--rest html"));
        assert!(HELP.contains("--rest web"));
        assert!(HELP.contains("--fit"));
        assert!(HELP.contains("--motion"));
        assert!(!HELP.contains("--app="));
        assert!(HELP.contains("--exercise posture"));
        assert!(HELP.contains("--exercise water"));
        assert!(HELP.contains("--exercise rest"));
    }
}
