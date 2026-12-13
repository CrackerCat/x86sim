use anyhow::Result;
use std::path::Path;
use x86sim_core::{exit, setup, update};

#[derive(clap::Parser)]
#[command(name = "x86sim update", about = "Update the x86Sim AppImage and list phones to restart")]
struct Cmd {
    #[arg(long, help = "Only check for updates (exit 3 if available, 0 if up to date)")]
    check: bool,
    #[arg(long, default_value = "auto", value_parser = ["stable", "pre", "auto"], help = "Release channel (auto follows the running version)")]
    channel: String,
    #[arg(long, help = "Print the result as JSON")]
    json: bool,
}

#[derive(Default, serde::Serialize)]
struct Report {
    current: String,
    channel: &'static str,
    latest: Option<String>,
    update_available: Option<bool>,
    installed: Option<String>,
    restart_note: Option<String>,
    error: Option<String>,
}

impl Report {
    fn failed(mut self, code: i32, error: String) -> (i32, Self) {
        self.error = Some(error);
        (code, self)
    }

    fn print(&self) {
        println!("x86Sim {} ({} channel)", self.current, self.channel);
        if let Some(available) = self.update_available {
            println!("Latest: {} ({})", self.latest.as_deref().unwrap_or("no release"), if available { "update available" } else { "up to date" });
        }
        if let Some(path) = &self.installed {
            println!("Installed {} at {path}", self.latest.as_deref().unwrap_or_default());
        }
        if let Some(note) = &self.restart_note {
            println!("{note}");
        }
        if let Some(error) = &self.error {
            eprintln!("x86sim update: {error}");
        }
    }
}

fn run(cmd: &Cmd, current: String, target: Option<&Path>, latest: impl FnOnce(&str) -> Result<Option<update::Release>>) -> (i32, Report) {
    let mut report = Report { current, channel: update::effective_channel(&cmd.channel), ..Report::default() };
    let Some(target) = target else {
        return report.failed(4, "self-update needs the AppImage file; run x86sim.AppImage update".into());
    };
    let Some(key) = update::version_key(&report.current) else {
        return report.failed(1, "couldn't determine the running version".into());
    };
    let release = match latest(report.channel) {
        Ok(r) => r,
        Err(e) => return report.failed(1, format!("couldn't check for updates: {e:#}")),
    };
    report.latest = release.as_ref().map(|r| r.tag.clone());
    let newer = release.filter(|r| update::version_key(&r.tag).is_some_and(|k| k > key));
    report.update_available = Some(newer.is_some());
    let Some(rel) = newer else { return (0, report) };
    if cmd.check {
        return (3, report);
    }
    match update::install(&rel, target, Default::default()) {
        Ok(path) => {
            report.installed = Some(path.display().to_string());
            report.restart_note = notes(update::restart_note(), x86sim_core::share::status().map(|st| st.pid));
            (0, report)
        }
        Err(e) => report.failed(1, format!("couldn't install {}: {e:#}", rel.tag)),
    }
}

/// What still runs the previous version after an install: phones (update::restart_note) and the hub, whose
/// `x86sim serve` keeps the old program until it is started again
fn notes(phones: Option<String>, serve_pid: Option<u32>) -> Option<String> {
    let hub = serve_pid.map(|pid| format!("the hub (x86sim serve, pid {pid}) still runs the previous version: x86sim serve stop, then start it again"));
    match (phones, hub) {
        (Some(p), Some(h)) => Some(format!("{p}\n{h}")),
        (p, h) => p.or(h),
    }
}

pub fn main(args: Vec<String>) -> Result<i32> {
    let cmd = exit::parse::<Cmd>("x86sim update", &args)?;
    let (code, report) = run(&cmd, setup::version(), update::running_appimage().as_deref(), update::latest);
    if cmd.json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        report.print();
    }
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(channel: &str) -> Result<Option<update::Release>> {
        assert_eq!(channel, "stable");
        Ok(Some(update::Release {
            tag: "v0.13.0".into(),
            url: String::new(),
            prerelease: false,
            asset_name: "x86sim-0.13.0-x86_64.AppImage".into(),
            asset_url: String::new(),
            asset_size: 0,
            sums_url: None,
        }))
    }

    #[test]
    fn check_versions() {
        let cmd = exit::parse::<Cmd>("x86sim update", &["--check".into(), "--channel".into(), "stable".into(), "--json".into()]).unwrap();
        let target = Some(Path::new("x86sim.AppImage"));
        let (code, report) = run(&cmd, "0.13.0".into(), target, latest);
        assert_eq!(code, 0);
        assert_eq!(report.latest.as_deref(), Some("v0.13.0"));
        assert_eq!(report.update_available, Some(false));
        let (code, report) = run(&cmd, "0.12.9".into(), target, latest);
        assert_eq!(code, 3);
        assert_eq!(serde_json::to_value(report).unwrap(), serde_json::json!({
            "current": "0.12.9", "channel": "stable", "latest": "v0.13.0", "update_available": true,
            "installed": null, "restart_note": null, "error": null
        }));
    }

    #[test]
    fn restart_notes() {
        assert_eq!(notes(None, None), None);
        assert_eq!(notes(Some("a still runs".into()), None).as_deref(), Some("a still runs"));
        assert!(notes(None, Some(42)).unwrap().contains("pid 42"));
        assert_eq!(notes(Some("a".into()), Some(7)).unwrap().lines().count(), 2);
    }

    #[test]
    fn check_failures() {
        let cmd = exit::parse::<Cmd>("x86sim update", &["--check".into()]).unwrap();
        let (code, report) = run(&cmd, "0.13.0".into(), Some(Path::new("x86sim.AppImage")), |_| anyhow::bail!("offline"));
        assert_eq!(code, 1);
        assert!(report.error.unwrap().contains("offline"));
        assert_eq!(report.update_available, None);
        let (code, report) = run(&cmd, "0.13.0 (checkout)".into(), None, |_| panic!("must not check without the AppImage"));
        assert_eq!(code, 4);
        assert!(report.error.unwrap().contains("AppImage file"));
    }
}
