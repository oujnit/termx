use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use termx::app::AppState;
use termx::bridge::{self, WorkerHandle};
use termx::keymap::UserConfig;
use termx::media::PreviewRenderer;
use termx::terminal::{TerminalGuard, install_panic_restore_hook};
use termx::ui;
use yazi_term::event::{Event, Report};

enum CliCommand {
    Tui,
    NativeHost,
    ExtensionInstall,
    ExtensionStatus,
    ExtensionPath,
    Version,
    Help,
}

fn parse_cli() -> Result<CliCommand> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first().map(String::as_str) else {
        return Ok(CliCommand::Tui);
    };

    if bridge::is_native_host_arg(first) || first == "--native-host" {
        return Ok(CliCommand::NativeHost);
    }

    match first {
        "-v" | "--version" | "version" => Ok(CliCommand::Version),
        "-h" | "--help" | "help" => Ok(CliCommand::Help),
        "extension" | "ext" => match args.get(1).map(String::as_str) {
            Some("install") | None => Ok(CliCommand::ExtensionInstall),
            Some("status") => Ok(CliCommand::ExtensionStatus),
            Some("path") => Ok(CliCommand::ExtensionPath),
            Some(other) => bail!("未知的 extension 子命令: {other}，可用: install | status | path"),
        },
        other => bail!("未知参数: {other}，运行 `tx --help` 查看帮助"),
    }
}

fn print_help() {
    println!(
        "TermX (tx) — 轻量级键盘优先的终端 X 客户端

用法:
  tx                       启动全屏终端客户端
  tx extension install     导出 Chrome 桥接插件并自动注册本机 Native Messaging
  tx extension status      检查 Chrome 桥接连接状态与当前登录账号
  tx extension path        输出本地 Chrome 插件目录路径
  tx --version             查看构建版本信息
  tx --help                显示此帮助说明"
    );
}

#[tokio::main]
async fn main() -> Result<()> {
    match parse_cli()? {
        CliCommand::NativeHost => bridge::run_native_host().await,
        CliCommand::Version => {
            anstream::println!("{}", termx::version_description(true));
            Ok(())
        }
        CliCommand::Help => {
            print_help();
            Ok(())
        }
        CliCommand::ExtensionPath => {
            let dir = bridge::app_data_dir()?.join("extension");
            println!("{}", dir.display());
            Ok(())
        }
        CliCommand::ExtensionInstall => {
            let report = bridge::install_extension()?;
            println!("✓ 已导出 Chrome 桥接插件 v{} 至:\n  {}", bridge::EXPECTED_EXTENSION_VERSION, report.extension_dir.display());
            println!("✓ 已注册 Native Messaging 宿主至:");
            for p in &report.host_manifests {
                println!("  {}", p.display());
            }
            match bridge::request_extension_reload().await {
                bridge::ReloadOutcome::Reloaded => {
                    println!(
                        "\n✓ 已自动通知正在运行的 Chrome 热重载扩展至 v{}，无需手动刷新！",
                        bridge::EXPECTED_EXTENSION_VERSION
                    );
                }
                bridge::ReloadOutcome::DeferredWindowless => {
                    println!(
                        "\n✓ 当前 Chrome 处于无窗口后台常驻模式，已保持现有桥接不断连，新版本将在下次打开任意窗口时自动热生效！"
                    );
                }
                bridge::ReloadOutcome::LegacyUnsupported => {
                    println!(
                        "\n⚠ 检测到 Chrome 内存中仍驻留着旧版扩展进程，请执行以下任一操作使其立即加载新版本:\n  - 方式一: 在 Chrome 打开 chrome://extensions，点击 TermX Browser Bridge 右下角的刷新图标\n  - 方式二: 按 Cmd+Q 彻底退出并重新打开一次 Chrome"
                    );
                }
                bridge::ReloadOutcome::Offline => {
                    println!(
                        "\n下一步只需在 Chrome 中执行一次:\n  1. 地址栏打开 chrome://extensions\n  2. 打开右上角「开发者模式」\n  3. 点击「加载已解压的扩展程序」，选择目录:\n     {}\n  4. 确保已在 Chrome 登录 https://x.com，随后运行 `tx` 即可！",
                        report.extension_dir.display()
                    );
                }
            }
            Ok(())
        }
        CliCommand::ExtensionStatus => {
            let st = bridge::check_status().await;
            println!("桥接监听: {}", if st.bridge_listening { "在线" } else { "未连接" });
            if st.bridge_listening {
                match st.extension_version.as_deref() {
                    Some(v) => println!("扩展版本: v{v} · 预期 v{}", bridge::EXPECTED_EXTENSION_VERSION),
                    None => println!("扩展版本: 旧版内存进程 · 预期 v{}", bridge::EXPECTED_EXTENSION_VERSION),
                }
            }
            println!("登录状态: {}", if st.signed_in { "已登录 x.com" } else { "未检测到登录" });
            if let Some(v) = st.viewer {
                println!("当前账号: {} (@{})", v.name, v.handle);
            }
            if let Some(ms) = st.latency_ms {
                println!("往返延迟: {ms} ms");
            }
            if let Some(err) = st.error {
                println!("提示信息: {err}");
            }
            Ok(())
        }
        CliCommand::Tui => run_tui().await,
    }
}

async fn run_tui() -> Result<()> {
    install_panic_restore_hook();
    let mut terminal = TerminalGuard::enter().context("初始化终端界面失败")?;
    let mut preview = PreviewRenderer::new();

    let config_path = std::env::var_os("TERMX_CONFIG")
        .map(PathBuf::from)
        .or_else(|| bridge::app_data_dir().ok().map(|d| d.join("config.lua")));

    let mut startup_err = None;
    let user_config = if let Some(path) = &config_path {
        let _ = UserConfig::seed(path);
        match UserConfig::load(path) {
            Ok(cfg) => cfg,
            Err(err) => {
                startup_err = Some(format!("config.lua 加载失败，已回退默认配置: {err:#}"));
                UserConfig::default()
            }
        }
    } else {
        UserConfig::default()
    };

    let mut app = AppState::new(user_config, config_path.clone());
    if let Some(msg) = startup_err {
        app.set_status(msg);
    }

    let WorkerHandle {
        commands,
        mut events,
    } = bridge::spawn_worker();

    let mut anim_interval = tokio::time::interval(Duration::from_millis(120));
    anim_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut redraw = true;

    loop {
        if app.reload_requested {
            app.reload_requested = false;
            if let Some(path) = &config_path {
                app.apply_reloaded_config(path);
                redraw = true;
            }
        }

        if redraw {
            terminal
                .terminal_mut()
                .draw(|frame| {
                    ui::render(frame, &mut app);
                    preview.render(frame, &app.media_slots, &app.media_paths, false);
                })
                .context("终端渲染失败")?;
            redraw = false;
        }

        if app.should_quit {
            break;
        }

        for media_cmd in app.request_visible_media() {
            let _ = commands.try_send(media_cmd);
        }
        for tr_cmd in app.request_visible_translations() {
            let _ = commands.try_send(tr_cmd);
        }

        tokio::select! {
            term_ev = terminal.next_event() => {
                redraw = true;
                match term_ev {
                    Some(Ok(Event::Key(key))) => {
                        for cmd in app.handle_key(key) {
                            let _ = commands.send(cmd).await;
                        }
                    }
                    Some(Ok(Event::Mouse(mouse))) => {
                        for cmd in app.handle_mouse(mouse) {
                            let _ = commands.send(cmd).await;
                        }
                    }
                    Some(Ok(Event::Paste(text))) => {
                        for cmd in app.handle_paste(&text) {
                            let _ = commands.send(cmd).await;
                        }
                    }
                    Some(Ok(Event::Resize(_))) => {
                        preview.invalidate();
                    }
                    Some(Ok(Event::Report(Report::BackgroundColor(rgb)))) => {
                        app.terminal_bg = Some(rgb.map(|c| (c >> 8) as u8));
                    }
                    Some(Err(_)) | None => {
                        app.should_quit = true;
                    }
                    _ => {}
                }
            }
            Some(worker_ev) = events.recv() => {
                redraw = true;
                for cmd in app.handle_worker_event(worker_ev) {
                    let _ = commands.send(cmd).await;
                }
            }
            preview_res = preview.finished() => {
                redraw = true;
                if let Ok(failures) = preview_res {
                    for f in failures {
                        if let termx::media::MediaSource::Url(u) = f.source {
                            app.media_failures.insert(u, f.error);
                        }
                    }
                }
            }
            _ = anim_interval.tick() => {
                let needed = app.needs_animation();
                app.tick_animation();
                if needed {
                    redraw = true;
                }
            }
            _ = tokio::signal::ctrl_c() => {
                app.should_quit = true;
            }
        }
    }

    Ok(())
}
