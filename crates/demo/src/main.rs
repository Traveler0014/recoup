//! 临时试跑页。Windows 上默认读取这台电脑的键鼠、锁屏、亮屏和全屏。

mod fullscreen;
#[cfg(windows)]
mod host;
mod world;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use recoup_triggers::Choice;
use world::World;

const PAGE: &str = include_str!("page.html");

fn main() {
    let mut debug = false;
    let mut no_debug = false;
    let mut manual = false;
    let mut port = 8732u16;
    let mut dir = default_dir();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--debug" => debug = true,
            "--no-debug" => no_debug = true,
            "--manual" => manual = true,
            "--port" => port = args.next().and_then(|s| s.parse().ok()).unwrap_or(port),
            "--dir" => {
                if let Some(p) = args.next() {
                    dir = PathBuf::from(p);
                }
            }
            "--help" | "-h" => {
                println!(
                    "recoup-demo [--manual] [--debug] [--no-debug] [--port 8732] [--dir 目录]"
                );
                println!("Windows 上默认读取这台电脑的键鼠、锁屏、亮屏和全屏，并打开试跑页。");
                println!("--manual 改回页面上的开关，不读本机。");
                return;
            }
            _ => eprintln!("忽略未知参数 {arg}"),
        }
    }
    let live = cfg!(windows) && !manual;
    if live && !no_debug {
        debug = true;
    }
    if no_debug {
        debug = false;
    }
    let mut world = match World::open(&dir, debug) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    world.live = live;
    #[cfg(windows)]
    if live {
        println!("正在读这台 Windows：键鼠空闲、锁屏、全屏。");
        println!("亮屏在收到显示器电源通知之前，先当作亮着。");
        host::start();
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("端口 {port} 打不开: {e}");
            std::process::exit(1);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    let url = format!("http://127.0.0.1:{port}/");
    println!("试跑页 {url}");
    println!("数据目录 {}", world.data_dir().display());
    println!("debug 日志 {}/debug.jsonl", world.data_dir().display());
    open_browser(&url);
    let world = Arc::new(Mutex::new(world));
    #[cfg(windows)]
    if live {
        let world = Arc::clone(&world);
        std::thread::spawn(move || live_loop(world));
    }
    for conn in listener.incoming() {
        let Ok(conn) = conn else { continue };
        let world = Arc::clone(&world);
        std::thread::spawn(move || {
            let _ = handle(conn, &world);
        });
    }
}

fn handle(mut stream: TcpStream, world: &Mutex<World>) -> std::io::Result<()> {
    let mut buf = [0u8; 8192];
    let n = stream.read(&mut buf)?;
    let text = String::from_utf8_lossy(&buf[..n]);
    let mut lines = text.lines();
    let request = lines.next().unwrap_or("");
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    let json = if path == "/" {
        None
    } else {
        let mut world = world.lock().expect("world");
        Some(dispatch(&mut world, method, path, &body))
    };
    if path == "/" {
        write_response(&mut stream, "text/html; charset=utf-8", PAGE.as_bytes())
    } else if let Some(value) = json {
        write_response(
            &mut stream,
            "application/json; charset=utf-8",
            value.to_string().as_bytes(),
        )
    } else {
        Ok(())
    }
}

fn dispatch(world: &mut World, method: &str, path: &str, body: &str) -> serde_json::Value {
    if method == "GET" && path == "/api/state" {
        return world.state();
    }
    if world.live
        && matches!(
            path,
            "/api/advance" | "/api/input" | "/api/screen" | "/api/lock" | "/api/full"
        )
    {
        return world.state();
    }
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::json!({}));
    match path {
        "/api/advance" => world.advance(v.get("ms").and_then(|x| x.as_i64()).unwrap_or(0)),
        "/api/input" => world.set_input(v.get("held").and_then(|x| x.as_bool()).unwrap_or(false)),
        "/api/screen" => world.set_screen(v.get("on").and_then(|x| x.as_bool()).unwrap_or(true)),
        "/api/lock" => world.set_locked(v.get("on").and_then(|x| x.as_bool()).unwrap_or(false)),
        "/api/full" => world.set_fullscreen(v.get("on").and_then(|x| x.as_bool()).unwrap_or(false)),
        "/api/debug" => world.set_debug(v.get("on").and_then(|x| x.as_bool()).unwrap_or(false)),
        "/api/accept" => {
            let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("");
            world.accept(
                id,
                choice(v.get("choice").and_then(|x| x.as_str()).unwrap_or("ok")),
            );
        }
        "/api/tray" => {
            world.tray(choice(
                v.get("action").and_then(|x| x.as_str()).unwrap_or(""),
            ));
        }
        "/api/complete" => world.complete_spoken(),
        _ => {}
    }
    world.state()
}

fn choice(raw: &str) -> Choice {
    match raw {
        "dismiss" => Choice::Dismiss,
        "sip" => Choice::Sip,
        "cup" => Choice::Cup,
        "void" => Choice::Void,
        "ok" => Choice::Ok,
        _ => Choice::Dismiss,
    }
}

fn write_response(stream: &mut TcpStream, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn default_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("recoup-demo-data")))
        .unwrap_or_else(|| PathBuf::from("recoup-demo-data"))
}

#[cfg(windows)]
fn live_loop(world: Arc<Mutex<World>>) {
    let started = std::time::Instant::now();
    // 模型时间接着上次存下的时刻走，不用进程启动后的毫秒数。
    // 启动后的毫秒数比存档小的时候，observe 会整段丢掉。
    let base = world.lock().ok().map(|w| w.now).unwrap_or(0);
    loop {
        let fact = host::poll();
        let elapsed = started.elapsed().as_millis() as i64;
        if let Ok(mut world) = world.lock() {
            world.observe(
                base.saturating_add(elapsed),
                fact.idle_ms,
                fact.screen_on,
                fact.screen_known,
                fact.locked,
                fact.fullscreen,
            );
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}
