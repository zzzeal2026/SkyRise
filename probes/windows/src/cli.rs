pub const DEFAULT_ITERATIONS: u32 = 20;
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_ITERATIONS: u32 = 1_000_000;
pub const MAX_TIMEOUT_MS: u64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub iterations: u32,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedCommand {
    Run(Config),
    Help,
}

pub fn parse_args<I>(args: I) -> Result<ParsedCommand, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = args.into_iter();
    let mut iterations = DEFAULT_ITERATIONS;
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut positional_iterations_seen = false;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParsedCommand::Help),
            "--iterations" | "--count" => {
                let value = args.next().ok_or_else(|| format!("{arg} 缺少次数参数"))?;
                iterations = parse_iterations(&value)?;
            }
            "--timeout-ms" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--timeout-ms 缺少毫秒数".to_string())?;
                timeout_ms = parse_timeout_ms(&value)?;
            }
            _ if arg.starts_with("--iterations=") => {
                iterations = parse_iterations(&arg["--iterations=".len()..])?;
            }
            _ if arg.starts_with("--count=") => {
                iterations = parse_iterations(&arg["--count=".len()..])?;
            }
            _ if arg.starts_with("--timeout-ms=") => {
                timeout_ms = parse_timeout_ms(&arg["--timeout-ms=".len()..])?;
            }
            _ if !arg.starts_with('-') && !positional_iterations_seen => {
                iterations = parse_iterations(&arg)?;
                positional_iterations_seen = true;
            }
            _ => return Err(format!("未知参数: {arg}")),
        }
    }

    Ok(ParsedCommand::Run(Config {
        iterations,
        timeout_ms,
    }))
}

fn parse_iterations(text: &str) -> Result<u32, String> {
    let value: u32 = text
        .parse()
        .map_err(|_| format!("次数必须是正整数，实际为 {text:?}"))?;
    if (1..=MAX_ITERATIONS).contains(&value) {
        Ok(value)
    } else {
        Err(format!(
            "次数必须在 1..={MAX_ITERATIONS} 之间，实际为 {value}"
        ))
    }
}

fn parse_timeout_ms(text: &str) -> Result<u64, String> {
    let value: u64 = text
        .parse()
        .map_err(|_| format!("超时毫秒数必须是正整数，实际为 {text:?}"))?;
    if (1..=MAX_TIMEOUT_MS).contains(&value) {
        Ok(value)
    } else {
        Err(format!(
            "超时毫秒数必须在 1..={MAX_TIMEOUT_MS} 之间，实际为 {value}"
        ))
    }
}

pub fn parse_counter_display(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    trimmed.parse().ok()
}

pub fn print_usage() {
    println!(
        "用法:\n  skyrise-windows-uia-probe [次数] [--iterations N] [--timeout-ms MS]\n\n选项:\n  --iterations N, --count N   执行 UIA 定位、Invoke 和回读的总次数（默认 {DEFAULT_ITERATIONS}，范围 1..={MAX_ITERATIONS}）\n  --timeout-ms MS             主线程硬超时，超时后销毁测试窗口并退出（默认 {DEFAULT_TIMEOUT_MS}）\n  -h, --help                  显示帮助\n\n也可直接传入一个整数作为次数。"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> ParsedCommand {
        parse_args(args.iter().map(|arg| (*arg).to_string())).unwrap()
    }

    #[test]
    fn defaults_are_used_without_arguments() {
        assert_eq!(
            parse(&[]),
            ParsedCommand::Run(Config {
                iterations: DEFAULT_ITERATIONS,
                timeout_ms: DEFAULT_TIMEOUT_MS,
            })
        );
    }

    #[test]
    fn positional_and_named_iterations_are_supported() {
        assert_eq!(
            parse(&["7"]),
            ParsedCommand::Run(Config {
                iterations: 7,
                timeout_ms: DEFAULT_TIMEOUT_MS,
            })
        );
        assert_eq!(
            parse(&["--count=9", "--timeout-ms", "1200"]),
            ParsedCommand::Run(Config {
                iterations: 9,
                timeout_ms: 1200,
            })
        );
    }

    #[test]
    fn help_and_invalid_values_are_handled() {
        assert_eq!(parse(&["--help"]), ParsedCommand::Help);
        assert!(parse_args(["--iterations".to_string(), "0".to_string()]).is_err());
        assert!(parse_args(["--timeout-ms".to_string(), "abc".to_string()]).is_err());
        assert!(parse_args(["--unknown".to_string()]).is_err());
    }

    #[test]
    fn counter_display_requires_decimal_digits() {
        assert_eq!(parse_counter_display(" 42\r\n"), Some(42));
        assert_eq!(parse_counter_display(""), None);
        assert_eq!(parse_counter_display("-1"), None);
        assert_eq!(parse_counter_display("1.0"), None);
    }
}
