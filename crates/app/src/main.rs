//! Windows 壳。旧的过场层源文件还在这个目录里，这条入口不编译它们。

mod bmp;
mod cue;
mod fullscreen;
mod host;
mod layout;
#[cfg(windows)]
mod sample;
#[cfg(windows)]
mod webview;
#[cfg(windows)]
mod win;

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", cue::HELP);
        return;
    }
    let args = match cue::parse(&argv) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("{err}");
            eprintln!("recoup --help");
            std::process::exit(2);
        }
    };
    if let Err(err) = run(args) {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn run(args: cue::Args) -> Result<(), String> {
    win::run(args)
}

#[cfg(not(windows))]
fn run(_args: cue::Args) -> Result<(), String> {
    Err("这个程序的窗口在 Windows 上打开。请运行发布的 recoup.exe。".into())
}
