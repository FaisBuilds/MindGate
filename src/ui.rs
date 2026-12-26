use std::env;

/// Terminal wordmark printed once on `gauntlet init`, never on other commands.
pub const BANNER: &str = r#"██████╗  █████╗ ██╗   ██╗███╗   ██╗████████╗██╗     ███████╗████████╗
██╔════╝ ██╔══██╗██║   ██║████╗  ██║╚══██╔══╝██║     ██╔════╝╚══██╔══╝
██║  ███╗███████║██║   ██║██╔██╗ ██║   ██║   ██║     █████╗     ██║
██║   ██║██╔══██║██║   ██║██║╚██╗██║   ██║   ██║     ██╔══╝     ██║
╚██████╔╝██║  ██║╚██████╔╝██║ ╚████║   ██║   ███████╗███████╗   ██║
 ╚═════╝ ╚═╝  ╚═╝ ╚═════╝ ╚═╝  ╚═══╝   ╚═╝   ╚══════╝╚══════╝   ╚═╝"#;

pub const RECOVERY_NOTICE: &str = "\
Recovery (break-glass):
  1. Reboot, hold Shift (or Esc) for the GRUB menu -> Advanced options for Ubuntu -> recovery mode -> root shell.
  2. If the filesystem is read-only: mount -o remount,rw /
  3. Run `gauntlet recover`. It restores sudo from the verified backup and prints what it reverted.";

fn use_color() -> bool {
    env::var_os("NO_COLOR").is_none()
}

pub fn red(text: &str) -> String {
    if use_color() {
        format!("\x1b[31m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn green(text: &str) -> String {
    if use_color() {
        format!("\x1b[32m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn yellow(text: &str) -> String {
    if use_color() {
        format!("\x1b[33m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Format a three-part plain-English error message:
/// what happened, why, what to do next.
pub fn format_error(what: &str, why: &str, next: &str) -> String {
    format!("{}\n{why}\n{next}", red(what))
}

#[derive(Debug)]
pub struct UserError {
    pub what: String,
    pub why: String,
    pub next: String,
}

impl UserError {
    pub fn new(
        what: impl Into<String>,
        why: impl Into<String>,
        next: impl Into<String>,
    ) -> Self {
        Self {
            what: what.into(),
            why: why.into(),
            next: next.into(),
        }
    }

    pub fn render(&self) -> String {
        format_error(&self.what, &self.why, &self.next)
    }
}

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.render())
    }
}

impl std::error::Error for UserError {}
