mod app;
mod clipboard;
#[cfg(all(unix, not(target_os = "macos")))]
mod clipd;
mod config;
mod git;
mod git_commit;
mod mobile;
mod templates;
mod tree;
mod ui;
mod watcher;

use std::env;
use std::io::{self, IsTerminal};
use std::path::PathBuf;

use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use app::App;

/// 无论正常退出还是 panic，都恢复终端状态。
struct TuiGuard;

impl Drop for TuiGuard {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
    }
}

/// 启动子进程并交给后台线程回收。
///
/// ftree 是长期运行的 TUI：子进程退出后若无人 `wait()`，它会一直以
/// `<defunct>`（僵尸）占着进程表，直到 ftree 自己退出为止。
/// 实测：每次「双击打开 terax」的暖启动都会留下一个僵尸 terax
/// （新进程把参数转发给已在运行的实例后立即退出，而 ftree 从不回收它）。
pub(crate) fn spawn_and_reap(cmd: &mut std::process::Command) -> std::io::Result<()> {
    let mut child = cmd.spawn()?;
    // 阻塞在 wait() 上的线程不占 CPU；冷启动时它可能要等上几个小时。
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn print_usage() {
    println!("ftree — 终端交互式文件树工具");
    println!();
    println!("用法: ftree [选项] [目录]");
    println!();
    println!("选项:");
    println!("  --hidden         显示隐藏文件（默认隐藏）");
    println!("  --git-commit     启动交互式 git commit 文件选择器（子命令）");
    println!("  --clip-daemon    内部使用：X11 剪贴板守护进程（由「复制文件」自动启动，勿手动调用）");
    println!("  -h, --help       显示本帮助");
    println!();
    println!("操作（键盘 / 鼠标）:");
    println!("  ↑ ↓ / j k          移动光标          点击目录行    展开/收缩");
    println!("  Enter / → / ←      展开 / 收缩        点击文件行    选中/取消");
    println!("  空格               选中/取消          每行右侧按钮  [复制] 复制路径  [更多] 构建安装到安卓/iOS设备  [终端] 打开终端  [打开] 系统文件管理器  [yolo] Claude Code yolo模式  [Git] git操作");
    println!("  c                  复制路径（有选中项则复制全部选中）");
    println!("  C                  拼接命令（模板选择）");
    println!("  d                  复制 cd <当前文件夹> 命令（粘贴后按 Enter 执行）");
    println!("  o                  在当前文件夹打开系统终端");
    println!("  y                  在当前文件夹启动 Claude Code yolo 模式");
    println!("  t                  显示/隐藏隐藏文件（默认隐藏）");
    println!("  r                  刷新（重新读取已展开目录）");
    println!("  q / Esc            退出");
    println!();
    println!("模板配置: ~/.config/ftree/templates.toml（首次运行自动生成）");
    println!("占位符: {{files}} {{files_quoted}} {{names}} {{dir}} {{n}}");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    // X11 剪贴板守护进程（内部入口，由 clipboard.rs 在"复制文件"时启动）。
    // 必须在终端初始化和任何线程启动之前分流：进程内只有主线程时双 fork 才安全。
    #[cfg(all(unix, not(target_os = "macos")))]
    if args.iter().any(|a| a == "--clip-daemon") {
        std::process::exit(clipd::run());
    }

    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return;
    }

    // 检查 --git-commit 子命令
    if args.iter().any(|a| a == "--git-commit") {
        let dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        if git::is_git_repo(&dir) {
            if let Err(e) = git_commit::run(&dir) {
                eprintln!("git commit 错误: {}", e);
            }
        } else {
            eprintln!("错误: 当前目录不是 git 仓库");
            std::process::exit(1);
        }
        return;
    }

    let show_hidden = args.iter().any(|a| a == "--hidden");

    let mut start = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    for a in &args {
        if !a.starts_with('-') {
            start = PathBuf::from(a);
            break;
        }
    }
    if !start.is_dir() {
        eprintln!("错误: 目录不存在: {}", start.display());
        std::process::exit(1);
    }
    if !io::stdout().is_terminal() {
        eprintln!("错误: 请直接在终端中运行 ftree");
        std::process::exit(1);
    }

    enable_raw_mode().expect("无法进入 raw mode");
    let _guard = TuiGuard;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture).expect("无法切换备用屏幕");
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).expect("无法初始化终端");

    let mut app = App::new(start, show_hidden);
    let _ = app.run(&mut terminal);
    drop(terminal);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::spawn_and_reap;

    /// 当前进程名下处于 Z（僵尸）状态的子进程数量。读 /proc/<pid>/stat 的
    /// `state` 与 `ppid` 字段；comm 可能含空格/括号，所以从最后一个 ')' 之后切。
    fn zombie_children() -> usize {
        let me = std::process::id();
        let mut count = 0;
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r.trim()) else {
                continue;
            };
            let mut fields = rest.split_whitespace();
            let state = fields.next().unwrap_or("");
            let ppid = fields.next().unwrap_or("0").parse::<u32>().unwrap_or(0);
            if ppid == me && state == "Z" {
                count += 1;
            }
        }
        count
    }

    /// 回归测试：spawn 出来的子进程必须被回收，不能留下 <defunct>。
    /// （实测 bug：每次双击打开 terax 的暖启动都会在 ftree 名下留一个僵尸 terax）
    #[test]
    fn spawn_and_reap_reaps_child() {
        // 其它测试（剪贴板）也会派生子进程，用 before 做基线，只断言"没有新增僵尸"
        let before = zombie_children();

        let mut cmd = std::process::Command::new("true");
        spawn_and_reap(&mut cmd).expect("spawn 失败");

        for _ in 0..100 {
            if zombie_children() <= before {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("子进程未被回收，残留僵尸 {}", zombie_children());
    }
}