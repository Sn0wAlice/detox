//! Running detox on its own, through the Task Scheduler.
//!
//! Both tasks run in the user's session, without administrator rights, and
//! behind `conhost --headless`: a console window popping up every 15 minutes
//! is not something anybody keeps.

use std::path::PathBuf;

use super::super::schedule::{Cadence, escape};
use super::super::{Outcome, Status};
use crate::sys::cmd;
use crate::sys::win::{self, recycle};

pub const CLEANUP: &str = "detox cleanup";
pub const WATCH: &str = "detox watch";

/// Every day, every Sunday, or every so many minutes.
pub fn trigger(cadence: Cadence, hour: u32) -> String {
    let days = if cadence == Cadence::Weekly {
        "<ScheduleByWeek><DaysOfWeek><Sunday/></DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek>"
    } else {
        "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>"
    };
    format!(
        "<CalendarTrigger><StartBoundary>2026-01-01T{hour:02}:00:00</StartBoundary>{days}</CalendarTrigger>"
    )
}

pub fn every(minutes: u32) -> String {
    format!(
        "<TimeTrigger><Repetition><Interval>PT{minutes}M</Interval></Repetition>\
         <StartBoundary>2026-01-01T00:00:00</StartBoundary></TimeTrigger>"
    )
}

/// The definition of a task, as the Task Scheduler wants it.
fn definition(user: &str, program: &str, arguments: &str, trigger: &str) -> String {
    // The program is the first argument of conhost, quoted by Windows' rules.
    let arguments = escape(&format!("--headless \"{program}\" {arguments}"));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>{trigger}</Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>%SystemRoot%\System32\conhost.exe</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// The definition the Task Scheduler holds, when there is one.
pub fn query(name: &str) -> Option<String> {
    cmd::run("schtasks", &["/Query", "/TN", name, "/XML"])
        .ok()
        .map(|out| out.stdout)
}

/// Creates a task, or replaces the one of the same name.
pub fn install(name: &str, arguments: &str, trigger: &str) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|err| err.to_string())?;
    let user = recycle::sid().ok_or("cannot tell which account this is")?;
    let body = definition(user, &program.to_string_lossy(), arguments, trigger);
    let file = std::env::temp_dir().join(format!("detox-task-{}.xml", std::process::id()));
    let utf16: Vec<u8> = std::iter::once(0xFEFF)
        .chain(body.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    std::fs::write(&file, utf16).map_err(|err| err.to_string())?;
    let done = cmd::run(
        "schtasks",
        &[
            "/Create",
            "/F",
            "/TN",
            name,
            "/XML",
            &file.to_string_lossy(),
        ],
    );
    let _ = std::fs::remove_file(&file);
    done.map(|_| ())
}

pub fn uninstall(name: &str, action: &str, dry_run: bool) -> Outcome {
    if query(name).is_none() {
        return Outcome::skipped(action, "nothing was scheduled");
    }
    let shown = shown(name).to_string_lossy().into_owned();
    if dry_run {
        return Outcome::new(action, Status::Simulated).with(shown);
    }
    match cmd::run("schtasks", &["/Delete", "/F", "/TN", name]) {
        Ok(_) => Outcome::ok(action, false).with(shown),
        Err(err) => Outcome::failed(action, err),
    }
}

/// Where the user finds it.
pub fn shown(name: &str) -> PathBuf {
    format!("Task Scheduler › {name}").into()
}

/// The targets a scheduled cleanup was given, and whether it is weekly.
pub fn cleanup(definition: &str) -> Option<(Vec<String>, bool)> {
    let targets = definition
        .split_once(" clean ")?
        .1
        .split_whitespace()
        .take_while(|word| !word.starts_with("--"))
        .map(str::to_string)
        .collect();
    Some((targets, definition.contains("<ScheduleByWeek>")))
}

/// A notification in the corner of the screen. The text goes through the
/// environment, where nothing in it can be taken for a command.
pub fn notify(text: &str) -> Result<(), String> {
    const TOAST: &str = "$ErrorActionPreference='Stop'; \
        [void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]; \
        $x=[Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent('ToastText02'); \
        $t=$x.GetElementsByTagName('text'); \
        [void]$t.Item(0).AppendChild($x.CreateTextNode('detox')); \
        [void]$t.Item(1).AppendChild($x.CreateTextNode($env:DETOX_TEXT)); \
        [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier(\
        '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe')\
        .Show([Windows.UI.Notifications.ToastNotification]::new($x))";
    win::powershell(TOAST, &[("DETOX_TEXT", text)]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_holds_what_it_was_given() {
        let text = definition(
            "S-1-5-21-1",
            r"C:\R&D\detox.exe",
            "clean temp crash-dumps --yes --quiet",
            &trigger(Cadence::Weekly, 3),
        );
        assert!(text.contains(r"--headless &quot;C:\R&amp;D\detox.exe&quot; clean temp"));
        assert!(text.contains("T03:00:00") && text.contains("LeastPrivilege"));
        let (targets, weekly) = cleanup(&text).unwrap();
        assert_eq!(
            (targets.join(" ").as_str(), weekly),
            ("temp crash-dumps", true)
        );
        let daily = definition("S", "x", "clean temp --yes", &trigger(Cadence::Daily, 3));
        assert!(!cleanup(&daily).unwrap().1);
        assert!(query("detox no such task").is_none());
    }

    #[test]
    fn the_task_scheduler_accepts_what_is_written() {
        // 1 is TASK_VALIDATE_ONLY: nothing is created.
        const VALIDATE: &str = "$ErrorActionPreference='Stop'; \
            $s=New-Object -ComObject Schedule.Service; $s.Connect(); \
            [void]$s.GetFolder('\\').RegisterTask('detox test',$env:DETOX_XML,1,$null,$null,3)";
        let user = recycle::sid().unwrap();
        for trigger in [
            trigger(Cadence::Weekly, 3),
            trigger(Cadence::Daily, 23),
            every(15),
        ] {
            let text = definition(user, r"C:\R&D é\detox.exe", "watch check", &trigger);
            crate::sys::win::powershell(VALIDATE, &[("DETOX_XML", &text)]).unwrap();
        }
        assert!(query("detox test").is_none());
    }
}
