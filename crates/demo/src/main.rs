//! 临时试跑页。`cargo run -p recoup-demo` 在 Windows 和 Linux 上都能开。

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
    let mut port = 8732u16;
    let mut dir = PathBuf::from("recoup-demo-data");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--debug" => debug = true,
            "--port" => port = args.next().and_then(|s| s.parse().ok()).unwrap_or(port),
            "--dir" => {
                if let Some(p) = args.next() {
                    dir = PathBuf::from(p);
                }
            }
            "--help" | "-h" => {
                println!(
                    "cargo run -p recoup-demo -- [--debug] [--port 8732] [--dir recoup-demo-data]"
                );
                return;
            }
            _ => eprintln!("忽略未知参数 {arg}"),
        }
    }
    let world = match World::open(&dir, debug) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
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
        _ => {}
    }
    world.state()
}

fn choice(raw: &str) -> Choice {
    match raw {
        "dismiss" => Choice::Dismiss,
        "sip" => Choice::Sip,
        "cup" => Choice::Cup,
        "void" | "ok" => Choice::Ok,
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
