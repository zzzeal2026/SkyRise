#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod guide;
mod host;
mod monitor;
mod voice;
use host::Host;
use std::{env, io::Write};

#[cfg(windows)]
fn desktop(host: Host, smoke: bool) -> Result<(), String> {
    use tao::{
        dpi::LogicalSize,
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        window::WindowBuilder,
    };
    use wry::{NewWindowResponse, WebContext, WebViewBuilder};
    let event_loop = EventLoopBuilder::<bool>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("SkyRise · 实验流程")
        .with_visible(!smoke)
        .with_focused(!smoke)
        .with_inner_size(LogicalSize::new(1190., 790.))
        .with_min_inner_size(LogicalSize::new(390., 580.))
        .build(&event_loop)
        .map_err(|e| e.to_string())?;
    let url = format!("{}/", host.url);
    let allowed = url.clone();
    let profile =
        env::var_os("LOCALAPPDATA").map(|p| std::path::PathBuf::from(p).join("SkyRise/WebView"));
    let mut context = WebContext::new(profile);
    std::thread::spawn(move || host.run());
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_navigation_handler(move |u| u == allowed)
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    if smoke {
        let proxy = event_loop.create_proxy();
        builder = builder
            .with_ipc_handler(move |msg| {
                let _ = proxy.send_event(msg.body() == "skyrise:pass");
            })
            .with_initialization_script(include_str!("../tools/native-smoke.js"));
        let timeout = event_loop.create_proxy();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let _ = timeout.send_event(false);
        });
    }
    let view = builder.build(&window).map_err(|e| e.to_string())?;
    event_loop.run(move |event, _, control| {
        let _keep_alive = (&view, &window, &context);
        *control = ControlFlow::Wait;
        if let Event::UserEvent(ok) = event {
            if !ok {
                eprintln!("FAIL: native self-test");
                std::process::exit(1)
            }
            println!("PASS: WebView2, local preview, confirmation, undo");
            *control = ControlFlow::Exit;
        }
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control = ControlFlow::Exit;
        }
    });
}
fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    #[cfg(windows)]
    if args == ["--smoke-desktop"] {
        return desktop(Host::new(0)?, true);
    }
    if args.len() > 2 || args.first().is_some_and(|v| v != "--serve") {
        return Err("Usage: skyrise [--serve [port]]".to_owned());
    }
    let port = args
        .get(1)
        .map(|s| s.parse::<u16>())
        .transpose()
        .map_err(|_| "Invalid port")?
        .unwrap_or(0);
    let host = Host::new(port)?;
    #[cfg(windows)]
    if args.is_empty() {
        return desktop(host, false);
    }
    println!("{}", host.url);
    let _ = std::io::stdout().flush();
    host.run();
    Ok(())
}
