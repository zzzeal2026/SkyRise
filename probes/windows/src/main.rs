#[cfg_attr(not(windows), allow(dead_code))]
mod cli;

#[cfg(windows)]
mod windows_impl;

fn main() {
    std::process::exit(run());
}

#[cfg(windows)]
fn run() -> i32 {
    match cli::parse_args(std::env::args().skip(1)) {
        Ok(cli::ParsedCommand::Help) => {
            cli::print_usage();
            0
        }
        Ok(cli::ParsedCommand::Run(config)) => windows_impl::run(config),
        Err(error) => {
            eprintln!("参数错误: {error}");
            cli::print_usage();
            2
        }
    }
}

#[cfg(not(windows))]
fn run() -> i32 {
    eprintln!("此实验仅支持 Windows；当前平台不受支持。");
    2
}
