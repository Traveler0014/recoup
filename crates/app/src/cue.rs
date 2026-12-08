//! 壳怎么用已经放行的开口。遍历不读种类；这里才读。
//! 台词用开口上的原文，不另写一句。

use std::path::{Path, PathBuf};

use recoup_core::{Body, Config, Presence};
use recoup_triggers::{walk, Choice, Kind, Request, Session, POSTURE, WATER};

use crate::bmp::{self, Bmp};

pub const HELP: &str = "\
recoup [--rest image|html|web] [--file 路径] [--url 网址] [--exercise posture|water|rest] [--dir 目录]

在 Windows 上常驻。采样这台电脑，身体模型照旧折叠。
姿势、喝水（以及烧屏）的开口弹出通知。对焦环、后台满了的开口自动进入休息。

休息内容三选一，缺省是包内的本地图片，不联网：
  --rest image          本地图片铺满屏幕。--file 可换一张 24 位 BMP
  --rest html           本地 HTML。不给 --file 时用包内那页（有呼吸动效）
  --rest web --url URL  线上网页。地址要以 http:// 或 https:// 开头

试看不写日常数据目录，用来马上看见两类操作：
  --exercise posture    弹出姿势那句，按钮是「切换」「点掉」
  --exercise water      弹出喝水那句，按钮是「一口」「一杯」「倒茶」「点掉」
  --exercise rest       进入休息。图片模式按 Esc 或「结束试看」离开
日常运行不加 --exercise。坐着累计过线后，壳自己弹出或进入休息。
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestMode {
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
    pub exercise: Option<Exercise>,
    pub dir: Option<PathBuf>,
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut rest = RestMode::Image;
    let mut file = None;
    let mut url = None;
    let mut exercise = None;
    let mut dir = None;
    let mut it = argv.iter().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--rest" => {
                rest = match it.next().map(String::as_str) {
                    Some("image") => RestMode::Image,
                    Some("html") => RestMode::Html,
                    Some("web") => RestMode::Web,
                    Some(other) => {
                        return Err(format!("--rest 只能是 image、html 或 web，收到 {other}"))
                    }
                    None => return Err("--rest 后面要跟 image、html 或 web".into()),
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
    Ok(Args {
        rest,
        file,
        url,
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

pub fn browser_candidates() -> &'static [&'static str] {
    &[
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ]
}

/// 独立配置目录，避免接到用户已经开着的 Edge / Chrome 上。
pub fn browser_args(url: &str, profile: &Path) -> Vec<String> {
    vec![
        profile_stop_marker(profile),
        format!("--app={url}"),
        "--start-fullscreen".into(),
        "--new-window".into(),
        "--no-first-run".into(),
        "--disable-sync".into(),
        "--disable-extensions".into(),
        "--no-default-browser-check".into(),
    ]
}

/// 启动时写进浏览器参数的那一条。子进程常改成带引号的形式，结束时两条都认。
pub fn profile_stop_marker(profile: &Path) -> String {
    profile_stop_needles(profile)[0].clone()
}

/// 未加引号，以及 `--user-data-dir="路径"`。路径里的空格会让浏览器加上这层引号。
pub fn profile_stop_needles(profile: &Path) -> [String; 2] {
    let path = profile.display().to_string();
    [
        format!("--user-data-dir={path}"),
        format!("--user-data-dir=\"{path}\""),
    ]
}

/// 清扫脚本的内容。标记只写在文件里，不写进 powershell 自己的命令行。
pub fn sweeper_script(needles: &[String]) -> String {
    let listed = needles
        .iter()
        .map(|needle| format!("'{}'", needle.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "$needles = @({listed})\r\n\
         $ids = New-Object System.Collections.Generic.List[int]\r\n\
         Get-CimInstance Win32_Process | ForEach-Object {{\r\n\
           $cmd = $_.CommandLine\r\n\
           if (-not $cmd) {{ return }}\r\n\
           if ($_.ProcessId -eq $PID) {{ return }}\r\n\
           foreach ($needle in $needles) {{\r\n\
             if ($cmd.Contains($needle)) {{\r\n\
               $ids.Add([int]$_.ProcessId) | Out-Null\r\n\
               break\r\n\
             }}\r\n\
           }}\r\n\
         }}\r\n\
         foreach ($id in $ids) {{\r\n\
           Stop-Process -Id $id -Force -ErrorAction SilentlyContinue\r\n\
         }}\r\n"
    )
}

/// `-File` 的参数里不能出现配置目录，否则清扫进程会把自己算进去。
/// `Bypass` 只作用于这一次进程。客户端默认 Restricted，会拒绝 `.ps1`。
pub fn sweeper_launch_args(script: &Path) -> Vec<String> {
    vec![
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-File".into(),
        script.display().to_string(),
    ]
}

#[cfg(test)]
pub fn command_matches_profile(command_line: &str, profile: &Path) -> bool {
    profile_stop_needles(profile)
        .iter()
        .any(|needle| command_line.contains(needle))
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
pub enum PreparedRest {
    Image { bmp: Bmp },
    Page { url: String },
}

pub fn prepare_rest(args: &Args, text: &str, dir: &Path) -> Result<PreparedRest, String> {
    match args.rest {
        RestMode::Image => {
            let bmp = if let Some(path) = &args.file {
                let bytes = std::fs::read(path).map_err(|e| format!("打不开图片：{e}"))?;
                bmp::decode_bmp(&bytes)?
            } else {
                bmp::bundled()
            };
            Ok(PreparedRest::Image { bmp })
        }
        RestMode::Html => {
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
            Ok(PreparedRest::Page {
                url: file_url(&path),
            })
        }
        RestMode::Web => {
            let url = args.url.clone().ok_or("线上网页要带 --url")?;
            if !is_web_url(&url) {
                return Err("线上网页的地址要以 http:// 或 https:// 开头".into());
            }
            Ok(PreparedRest::Page { url })
        }
    }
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
    fn default_rest_is_the_offline_image() {
        let args = parse(&argv(&[])).unwrap();
        assert_eq!(args.rest, RestMode::Image);
        assert!(args.file.is_none());
        assert!(args.url.is_none());
        assert!(args.exercise.is_none());
    }

    #[test]
    fn three_rest_modes_parse() {
        assert_eq!(
            parse(&argv(&["--rest", "html"])).unwrap().rest,
            RestMode::Html
        );
        let web = parse(&argv(&["--rest", "web", "--url", "https://example.com/a"])).unwrap();
        assert_eq!(web.rest, RestMode::Web);
        assert_eq!(web.url.as_deref(), Some("https://example.com/a"));
        let image = parse(&argv(&["--rest", "image", "--file", "C:\\a.bmp"])).unwrap();
        assert_eq!(image.file.unwrap(), PathBuf::from("C:\\a.bmp"));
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
        let args = Args {
            rest: RestMode::Html,
            file: None,
            url: None,
            exercise: None,
            dir: None,
        };
        let prepared = prepare_rest(&args, "a<b>&c", &dir).unwrap();
        let PreparedRest::Page { url } = prepared else {
            panic!("html");
        };
        assert!(url.starts_with("file:///"));
        let page = std::fs::read_to_string(dir.join("rest.html")).unwrap();
        assert!(page.contains("@keyframes breathe"));
        assert!(page.contains("a&lt;b&gt;&amp;c"));
        assert!(!page.contains("{{TEXT}}"));
        assert!(!page.contains("a<b>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn browser_uses_a_private_profile() {
        let profile = Path::new(r"C:\Temp\recoup-rest-profile-1");
        let args = browser_args("https://example.com/rest", profile);
        assert_eq!(args[0], r"--user-data-dir=C:\Temp\recoup-rest-profile-1");
        assert!(args
            .iter()
            .any(|arg| arg == "--app=https://example.com/rest"));
        assert!(args.iter().any(|arg| arg == "--start-fullscreen"));
        assert!(!args.iter().any(|arg| arg.contains("taskkill")));
        assert_eq!(
            profile_stop_marker(profile),
            r"--user-data-dir=C:\Temp\recoup-rest-profile-1"
        );
        assert!(browser_candidates()
            .iter()
            .any(|path| path.ends_with("msedge.exe")));
    }

    #[test]
    fn sweeper_spares_itself_and_matches_quoted_paths() {
        let profile = Path::new(r"C:\Users\A B\recoup-data\rest-profile-9");
        let quoted = format!("--user-data-dir=\"{}\"", profile.display());
        assert!(command_matches_profile(&quoted, profile));
        assert!(command_matches_profile(
            &profile_stop_marker(profile),
            profile
        ));
        assert!(!command_matches_profile(
            "msedge.exe --app=https://example.com",
            profile
        ));
        let script = Path::new(r"C:\Users\A B\recoup-data\rest-stop-1.ps1");
        let args = sweeper_launch_args(script);
        let launch = args.join(" ");
        assert!(args
            .windows(2)
            .any(|pair| { pair[0] == "-ExecutionPolicy" && pair[1] == "Bypass" }));
        assert!(args.iter().any(|arg| arg == "-File"));
        assert!(!args.iter().any(|arg| arg == "-Command"));
        assert!(!command_matches_profile(&launch, profile));
        assert!(!launch.contains("rest-profile-9"));
        let body = sweeper_script(&profile_stop_needles(profile));
        assert!(body.contains("$PID"));
        assert!(command_matches_profile(&body, profile));
        assert!(body.contains(r#"--user-data-dir="C:\Users\A B\recoup-data\rest-profile-9""#));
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
        assert!(HELP.contains("--exercise posture"));
        assert!(HELP.contains("--exercise water"));
        assert!(HELP.contains("--exercise rest"));
    }
}
