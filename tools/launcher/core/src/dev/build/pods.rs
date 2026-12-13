//! React Native and Expo apps: the iOS project from `expo prebuild` (or the app's own ios/), its pods from `pod install`
//! (`x86sim dev setup cocoapods`), the build by the CocoaPods workspace builder (`x86sim tool xcbuild`). Metro for their
//! Debug builds: the JavaScript is served from this computer (127.0.0.1:8081 only, which the phones reach as their own
//! localhost); started by `x86sim dev run`, reloaded by `x86sim dev reload`.
use super::{titled, tool, Say};
use crate::dev::project::entries;
use crate::dev::{command, stream, work_dir, Kind};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The app's lock file: (its directory, the package manager it is of). An app in a workspace (a monorepo) has none of
/// its own: the workspace's is in its root, and the packages are often all in the root's node_modules too. So the
/// nearest one from the app's directory up: the app's own, or a workspace root's (a package.json with "workspaces", or
/// pnpm-workspace.yaml). Any other package.json above is not the app's: a stray ~/package.json with its lock file and
/// node_modules (an `npm install` run in the home directory) must not stand in for the app's install
fn lock(d: &Path) -> Option<(&Path, &'static str)> {
    d.ancestors().filter(|a| *a == d || workspace_root(a)).find_map(|a| {
        let has = |f: &str| a.join(f).exists();
        let pm = if has("yarn.lock") {
            "yarn"
        } else if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("bun.lock") || has("bun.lockb") {
            "bun"
        } else if has("package-lock.json") {
            "npm"
        } else {
            return None;
        };
        Some((a, pm))
    })
}

/// A JavaScript workspace's root (npm, yarn and bun: "workspaces" in package.json; pnpm: pnpm-workspace.yaml)
fn workspace_root(a: &Path) -> bool {
    a.join("pnpm-workspace.yaml").is_file()
        || std::fs::read(a.join("package.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).is_some_and(|j| j.get("workspaces").is_some())
}

/// The JavaScript package manager the app uses (its lock file, or its workspace's)
pub fn package_manager(d: &Path) -> &'static str {
    lock(d).map_or("npm", |l| l.1)
}

/// The Node a project pins (.nvmrc / .node-version in its directory or above, as nvm and fnm look): (version, file)
pub fn node_pin(d: &Path) -> Option<(String, PathBuf)> {
    d.ancestors().flat_map(|a| [a.join(".nvmrc"), a.join(".node-version")]).find_map(|f| {
        let v = std::fs::read_to_string(&f).ok()?.lines().next()?.trim().trim_start_matches('v').to_string();
        (!v.is_empty()).then_some((v, f))
    })
}

/// The package manager a project pins in package.json (`packageManager`, else `devEngines.packageManager`): its name
pub fn pm_pin(d: &Path) -> Option<String> {
    d.ancestors().find_map(|a| {
        let j: serde_json::Value = serde_json::from_slice(&std::fs::read(a.join("package.json")).ok()?).ok()?;
        let dev = &j["devEngines"]["packageManager"];
        let name = j["packageManager"].as_str().and_then(|p| p.split('@').next()).or_else(|| dev.get(0).unwrap_or(dev)["name"].as_str())?;
        Some(name.to_string()).filter(|n| !n.is_empty())
    })
}

/// Whether node --version's V (v24.15.0) is the pinned PIN (24.15.0, 24.15 or 24)
fn node_is(v: &str, pin: &str) -> bool {
    let v: Vec<&str> = v.trim().trim_start_matches('v').split('.').collect();
    let p: Vec<&str> = pin.split('.').collect();
    p.len() <= v.len() && p.iter().zip(&v).all(|(a, b)| a == b)
}

/// What runs an app's JavaScript tools, as on a Mac with the project's own versions: the Node it pins (on PATH when that
/// is the one, else mise's install of it) and the package manager package.json pins, run by Corepack (which downloads
/// and runs the pinned version) when that is pnpm or yarn, else the one its lock file names
pub struct Js {
    path: Vec<PathBuf>,
    pub pm: String,
}

impl Js {
    pub fn of(d: &Path) -> Result<Js> {
        let mut path = vec![];
        if let Some((pin, file)) = node_pin(d) {
            let on_path = crate::dev::which("node").and_then(|n| crate::dev::output(&n, &["--version"]));
            if !on_path.is_some_and(|v| node_is(&v, &pin)) {
                let mise = crate::dev::which("mise").and_then(|m| crate::dev::output(&m, &["where", &format!("node@{pin}")]));
                let bin = mise.map(|w| PathBuf::from(w.trim()).join("bin")).filter(|b| b.join("node").is_file());
                path.push(bin.with_context(|| format!("{} pins Node {pin}, which is not installed: mise install node@{pin}", file.display()))?);
            }
        }
        // Corepack runs pnpm and yarn; npm comes with Node, bun is its own
        let Some(pm) = pm_pin(d).filter(|p| p == "pnpm" || p == "yarn") else { return Ok(Js { path, pm: package_manager(d).into() }) };
        let shims = crate::dev::work_dir().join("corepack");
        std::fs::create_dir_all(&shims)?;
        let mut js = Js { path, pm };
        let mut c = js.cmd("corepack");
        c.args(["enable", "--install-directory"]).arg(&shims).arg(&js.pm).stdin(std::process::Stdio::null());
        let ok = c.output().is_ok_and(|o| o.status.success());
        anyhow::ensure!(ok, "{}: package.json pins {}, run by Corepack, which this Node lacks (Node 25 and later ship without it): npm install -g corepack", d.display(), js.pm);
        js.path.insert(0, shims);
        Ok(js)
    }

    /// The pinned tools first on C's PATH; Corepack downloads without asking. sharp (image processing, in many apps'
    /// dev dependencies) installs its prebuilt binary, as on a Mac, even where this host has a libvips of its own: with
    /// one, sharp's install compiles itself against it instead, which fails when the host's libvips or Node is newer
    /// than that sharp knows (Joplin's sharp 0.34.3 against libvips 8.18: "'NewOrCopy' is not a member of
    /// 'Napi::Buffer<char>'"). A user's own SHARP_IGNORE_GLOBAL_LIBVIPS is kept
    pub fn apply(&self, c: &mut std::process::Command) {
        super::path_first(c, &self.path);
        c.env("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0");
        if std::env::var_os("SHARP_IGNORE_GLOBAL_LIBVIPS").is_none() {
            c.env("SHARP_IGNORE_GLOBAL_LIBVIPS", "1");
        }
    }

    pub fn cmd(&self, prog: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        let mut c = command(prog);
        self.apply(&mut c);
        c
    }
}

/// `PM install` when the app has no node_modules: none of its own and none in its workspace's root (where a workspace's
/// install puts the packages; the app's directory then often has none)
pub fn node_modules(d: &Path, say: Say) -> Result<Js> {
    let js = Js::of(d)?;
    let root = lock(d).map_or(d, |l| l.0);
    if !d.join("node_modules").is_dir() && !root.join("node_modules").is_dir() {
        let mut c = js.cmd(&js.pm);
        c.arg("install").current_dir(d);
        titled(c, &format!("{} install", js.pm), say)?;
    }
    Ok(js)
}

/// The app's React Native (node_modules/react-native, the app's or the nearest above it, as Node resolves it):
/// (major, minor)
fn rn_version(d: &Path) -> Option<(u32, u32)> {
    let f = d.ancestors().map(|a| a.join("node_modules/react-native/package.json")).find(|f| f.is_file())?;
    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
    let mut v = j["version"].as_str()?.split('.').map(|n| n.parse().ok());
    Some((v.next()??, v.next()??))
}

/// The ios/ workspace pod install made: (ios dir, workspace)
fn workspace(d: &Path) -> Option<(PathBuf, PathBuf)> {
    let ios = d.join("ios");
    let ws = entries(&ios).into_iter().find(|p| p.extension().is_some_and(|e| e == "xcworkspace"))?;
    Some((ios, ws))
}

fn mtime(p: &Path) -> Option<std::time::SystemTime> {
    p.metadata().and_then(|m| m.modified()).ok()
}

/// node_modules, ios/ (expo prebuild), pods: what the build needs, done when missing or out of date
fn prepare(d: &Path, kind: Kind, say: Say) -> Result<Js> {
    let js = node_modules(d, say)?;
    let ios = d.join("ios");
    if kind == Kind::Expo && !ios.is_dir() {
        let mut c = js.cmd("npx");
        c.args(["expo", "prebuild", "--platform", "ios", "--no-install"]).env("CI", "1").current_dir(d);
        titled(c, "expo prebuild --platform ios", say)?;
    }
    anyhow::ensure!(ios.join("Podfile").exists(), "{}: no ios/Podfile (a React Native app has one; Expo makes one with expo prebuild)", d.display());
    let lock = std::fs::read(ios.join("Podfile.lock")).ok();
    let manifest = std::fs::read(ios.join("Pods/Manifest.lock")).ok();
    if lock.is_none() || lock != manifest || mtime(&ios.join("Podfile")) > mtime(&ios.join("Pods/Manifest.lock")) || workspace(d).is_none() {
        let mut c = js.cmd(crate::dev::setup::pods::pod().context("CocoaPods is not installed: x86sim dev setup cocoapods")?);
        c.arg("install").current_dir(&ios);
        // React Native 0.82 dropped the old architecture: use_react_native! sets RCT_NEW_ARCH_ENABLED=1, but pods
        // the Podfile reads before it (use_expo_modules!, use_native_modules!) check it already
        if std::env::var_os("RCT_NEW_ARCH_ENABLED").is_none() && rn_version(d).is_some_and(|v| v >= (0, 82)) {
            c.env("RCT_NEW_ARCH_ENABLED", "1");
        }
        titled(c, "pod install", say)?;
    }
    Ok(js)
}

/// A simulator (or DEVICE: sdk iphoneos) build of a React Native / Expo app: the .app
pub fn build(d: &Path, kind: Kind, device: bool, release: bool, say: Say) -> Result<PathBuf> {
    let js = prepare(d, kind, say)?;
    let (ios, ws) = workspace(d).context("no .xcworkspace in ios/ after pod install")?;
    let scheme = ws.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let sdk = if device { "iphoneos" } else { "iphonesimulator" };
    let cfg = if release { "Release" } else { "Debug" };
    let mut c = tool("xcbuild");
    js.apply(&mut c);
    c.arg("-workspace").arg(&ws).args(["-scheme", &scheme, "-sdk", sdk, "-configuration", cfg]).current_dir(&ios);
    if std::env::var_os("XCBUILD_JOBS").is_none() {
        c.args(["-jobs", "4"]);
    }
    say(&format!("== build {scheme} ({sdk}, {cfg})"));
    let mut app = None;
    let rc = stream(c, &mut |l: &str| {
        if let Some(a) = l.strip_prefix("app: ") {
            app = Some(PathBuf::from(a.trim()));
        }
        // ld64.lld says this for every image; it is not news
        if !l.contains("does not support linking for platform") {
            say(l);
        }
    })?;
    anyhow::ensure!(rc == 0, "the build failed (exit {rc})");
    app.context("the build named no .app")
}

/// Metro's answer on port 8081 (any app's Metro)
pub fn metro_running() -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&"127.0.0.1:8081".parse().unwrap(), std::time::Duration::from_secs(1)) else { return false };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    let _ = s.write_all(b"GET /status HTTP/1.0\r\nHost: localhost\r\n\r\n");
    let mut b = String::new();
    let _ = s.read_to_string(&mut b);
    b.contains("packager-status:running")
}

fn metro_files(dir: &Path) -> (PathBuf, PathBuf) {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (work_dir().join(format!("metro-{name}.log")), work_dir().join(format!("metro-{name}.pid")))
}

/// Starts Metro for the app (expo start / react-native start) in the background unless one answers on 8081.
/// Its log and pid are in the dev work dir; it keeps running for edits (Fast Refresh) until `x86sim dev metro --stop`.
pub fn start_metro(dir: &Path, kind: &str, say: &mut dyn FnMut(&str)) -> Result<()> {
    if metro_running() {
        say("Metro already answers on localhost:8081");
        return Ok(());
    }
    let (log, pidf) = metro_files(dir);
    std::fs::create_dir_all(work_dir())?;
    let mut c = Js::of(dir)?.cmd("setsid");
    c.arg("npx");
    // on this computer only: both listen on every interface by default (Expo's host type lan, React Native's empty
    // --host), which serves the app's source to the network; the phones reach it as their own localhost, and device
    // builds (dev device) are Release builds with the JavaScript inside
    if kind == "expo" {
        c.args(["expo", "start", "--port", "8081", "--host", "localhost"]);
    } else {
        c.args(["react-native", "start", "--port", "8081", "--host", "127.0.0.1"]);
    }
    c.current_dir(dir).env("BROWSER", "none").env("EXPO_NO_TELEMETRY", "1").env_remove("CI");
    let f = std::fs::File::create(&log)?;
    c.stdin(std::process::Stdio::null()).stdout(f.try_clone()?).stderr(f);
    let mut child = c.spawn().map_err(|e| anyhow::anyhow!("starting Metro: {e}"))?;
    std::fs::write(&pidf, child.id().to_string())?;
    std::thread::spawn(move || child.wait());
    say(&format!("== Metro (log {})", log.display()));
    for _ in 0..90 {
        if metro_running() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    anyhow::bail!("Metro did not answer on localhost:8081 within 90 s (log: {})", log.display())
}

/// Stops the Metro this module started for DIR (its process group, by the recorded pid)
pub fn stop_metro(dir: &Path) -> Result<bool> {
    let (_, pidf) = metro_files(dir);
    let Some(pid) = std::fs::read_to_string(&pidf).ok().and_then(|s| s.trim().parse::<i32>().ok()) else { return Ok(false) };
    unsafe {
        libc::kill(-pid, libc::SIGTERM);
    }
    let _ = std::fs::remove_file(pidf);
    Ok(true)
}

/// Reloads the JavaScript of every app connected to Metro (what `r` in Metro's terminal does)
pub fn reload() -> Result<()> {
    use std::io::{Read, Write};
    anyhow::ensure!(metro_running(), "Metro is not running on localhost:8081 (x86sim dev run starts it)");
    let mut s = std::net::TcpStream::connect("127.0.0.1:8081")?;
    s.write_all(b"POST /reload HTTP/1.0\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")?;
    let mut b = String::new();
    let _ = s.read_to_string(&mut b);
    anyhow::ensure!(b.starts_with("HTTP/1.1 200") || b.starts_with("HTTP/1.0 200"), "Metro refused the reload: {}", b.lines().next().unwrap_or(""));
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn pins() {
        let t = std::env::temp_dir().join(format!("x86sim-jspin-{}", std::process::id()));
        let app = t.join("repo/app");
        std::fs::create_dir_all(&app).unwrap();
        // the nearest pin wins; nvm's leading v goes
        std::fs::write(t.join("repo/.node-version"), "22\n").unwrap();
        assert_eq!(super::node_pin(&app), Some(("22".into(), t.join("repo/.node-version"))));
        std::fs::write(app.join(".nvmrc"), "v24.15.0\n").unwrap();
        assert_eq!(super::node_pin(&app).unwrap().0, "24.15.0");
        assert!(super::node_is("v24.15.0\n", "24.15.0") && super::node_is("v24.15.0", "24") && !super::node_is("v26.13.1", "24"));
        assert!(!super::node_is("v24.1.0", "24.15"));
        // packageManager (Corepack's field), else devEngines (one or a list)
        assert_eq!(super::pm_pin(&app), None);
        std::fs::write(app.join("package.json"), r#"{"devEngines": {"packageManager": {"name": "pnpm", "version": "12.16.1"}}}"#).unwrap();
        assert_eq!(super::pm_pin(&app).as_deref(), Some("pnpm"));
        std::fs::write(app.join("package.json"), r#"{"devEngines": {"packageManager": [{"name": "bun"}]}}"#).unwrap();
        assert_eq!(super::pm_pin(&app).as_deref(), Some("bun"));
        std::fs::write(app.join("package.json"), r#"{"packageManager": "yarn@4.5.0+sha512.abc"}"#).unwrap();
        assert_eq!(super::pm_pin(&app).as_deref(), Some("yarn"));
        // React Native's version
        assert_eq!(super::rn_version(&app), None);
        std::fs::create_dir_all(app.join("node_modules/react-native")).unwrap();
        std::fs::write(app.join("node_modules/react-native/package.json"), r#"{"version": "0.83.9"}"#).unwrap();
        assert_eq!(super::rn_version(&app), Some((0, 83)));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn workspace() {
        let t = std::env::temp_dir().join(format!("x86sim-jsws-{}", std::process::id()));
        let (root, app) = (t.join("repo"), t.join("repo/packages/app"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(root.join("package.json"), r#"{"workspaces": ["packages/*"]}"#).unwrap();
        std::fs::write(app.join("package.json"), "{}").unwrap();
        // the workspace's lock file, in its root
        std::fs::write(root.join("bun.lock"), "").unwrap();
        assert_eq!(super::lock(&app), Some((root.as_path(), "bun")));
        assert_eq!(super::package_manager(&app), "bun");
        // the app's own, nearer, wins
        std::fs::write(app.join("package-lock.json"), "{}").unwrap();
        assert_eq!(super::lock(&app), Some((app.as_path(), "npm")));
        std::fs::write(app.join("yarn.lock"), "").unwrap();
        assert_eq!(super::package_manager(&app), "yarn");
        std::fs::remove_file(app.join("package-lock.json")).unwrap();
        std::fs::remove_file(app.join("yarn.lock")).unwrap();
        // React Native in the root's node_modules
        assert_eq!(super::rn_version(&app), None);
        std::fs::create_dir_all(root.join("node_modules/react-native")).unwrap();
        std::fs::write(root.join("node_modules/react-native/package.json"), r#"{"version": "0.88.2"}"#).unwrap();
        assert_eq!(super::rn_version(&app), Some((0, 88)));
        // a lock file above in a package that is no workspace root (a stray ~/package.json) is not the app's
        std::fs::write(root.join("package.json"), "{}").unwrap();
        assert_eq!(super::lock(&app), None);
        assert_eq!(super::package_manager(&app), "npm");
        // pnpm's workspace root
        std::fs::write(root.join("pnpm-workspace.yaml"), "packages: ['packages/*']\n").unwrap();
        assert_eq!(super::lock(&app), Some((root.as_path(), "bun")));
        std::fs::remove_file(root.join("pnpm-workspace.yaml")).unwrap();
        // a lock file in a directory above that is no package is not the app's
        std::fs::remove_file(root.join("package.json")).unwrap();
        assert_ne!(super::package_manager(&app), "bun");
        std::fs::remove_dir_all(&t).unwrap();
    }
}
