//! Login items: the apps macOS opens when you log in (System Settings ›
//! General › Login Items). They are not `launchd` agents, so `agents` alone
//! never saw Notion or Nextcloud starting with the session.

#![cfg_attr(target_os = "linux", allow(dead_code, unused_imports))]

use super::{Outcome, Status};
use crate::sys::cmd;

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoginItem {
    pub name: String,
    pub path: String,
}

const LIST: &str = r#"tell application "System Events"
  set out to ""
  repeat with i in login items
    set out to out & (name of i) & tab & (path of i) & linefeed
  end repeat
end tell
return out"#;

#[cfg(target_os = "linux")]
pub use super::systemd::{login_items as list, remove_login_item as remove};

/// Every login item. Empty when System Events cannot be asked.
#[cfg(not(target_os = "linux"))]
pub fn list() -> Vec<LoginItem> {
    let Ok(out) = cmd::run("osascript", &["-e", LIST]) else {
        return Vec::new();
    };
    out.stdout
        .lines()
        .filter_map(|line| {
            let (name, path) = line.split_once('\t')?;
            Some(LoginItem {
                name: name.trim().to_string(),
                path: path.trim().to_string(),
            })
        })
        .filter(|item| !item.name.is_empty())
        .collect()
}

fn quoted(text: &str) -> String {
    text.replace(['"', '\\'], "")
}

/// Stops an item from opening at login. The app itself is not touched.
#[cfg(not(target_os = "linux"))]
pub fn remove(item: &LoginItem, dry_run: bool) -> Outcome {
    let action = format!("Login item {}", item.name);
    let undo = format!(
        "osascript -e 'tell application \"System Events\" to make login item at end with properties {{path:\"{}\", hidden:false}}'",
        quoted(&item.path)
    );
    if dry_run {
        return Outcome::new(action, Status::Simulated).with(format!("undo: {undo}"));
    }
    let script = format!(
        "tell application \"System Events\" to delete login item \"{}\"",
        quoted(&item.name)
    );
    match cmd::run("osascript", &["-e", &script]) {
        Ok(_) => Outcome::ok(action, false).with(format!("undo: {undo}")),
        Err(err) => Outcome::failed(action, err),
    }
}
