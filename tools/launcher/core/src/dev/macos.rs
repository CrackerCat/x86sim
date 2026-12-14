//! macOS programs in Swift Build's script phases, run under Darling (macOS's frameworks and all) as a Mac runs them:
//! - a macOS executable a phase runs (a build tool it downloaded: Firefox's nimbus-fml): Swift Build runs in a user
//!   namespace of x86Sim's (xcodebuild/helpers.rs) with a binfmt_misc of its own (`x86sim tool binfmt`), where Linux
//!   hands x86_64 and universal Mach-O executables to `x86sim tool macho`;
//! - `swift run` (`x86sim tool swift@macos`, first on the phases' PATH): on a Mac SwiftPM builds the package's tool for the
//!   host and runs it. Here a tool that builds for Linux runs on Linux; build tools such as SwiftGen use AppKit and
//!   CoreText, so they do not: the Linux toolchain builds those for macOS (x86_64, with the Darwin SDK's MacOSX SDK)
//!   and they run under Darling. Every other `swift` command is the real swift's (the next one on PATH).
//! - `swiftc` with the macOS SDK and no target (`x86sim tool swiftc@macos`, beside `swift`): a phase that compiles a
//!   tool of its own (WordPress's LintAppLocalizedStringsUsage.sh: `SDKROOT=<macosx> swiftc -sdk <macosx> lint.swift`)
//!   gets a macOS executable on a Mac; here it is built for x86_64 macOS with the Darwin SDK as `swift run` builds
//!   one, and runs under Darling through binfmt_misc. Any other `swiftc` is the real one.
//! - commands a phase finds in /usr/bin by the Mac's names and meanings (a phase that runs `env -i` sees no PATH of
//!   x86Sim's): /usr/bin/what, /usr/bin/shasum, and grep reading `\d` / `\D` as BSD grep does (Firefox's
//!   nimbus-fml.sh: `grep -E -o "\d+\.\d+\.\d+"`), in a tmp overlay on the namespace's /usr/bin (usr_bin); and
//!   /usr/libexec/PlistBuddy (Signal's update_plist_info.sh), in one on /usr/libexec (or /usr: Arch has none).
//! - SourceKit for the macOS programs that load it (SwiftLint, through SourceKitten): Darling's developer dir
//!   (/Library/Developer/DarlingCLT, which `run` gives them as DEVELOPER_DIR and TOOLCHAIN_DIR: Swift Build's are
//!   Linux's) has usr/lib/sourcekitdInProc.framework, as Xcode's toolchain does. It forwards to the host Swift
//!   toolchain's libsourcekitdInProc.so (LINUX_SOURCEKIT_LIB_PATH): Xcode's own is arm64 only.
//!
//! A program runs in a Darling prefix of its own (one run at a time, the container stopped afterwards). Its arguments,
//! environment, working directory and exit status pass through as they are: the prefix links each top-level Linux dir
//! the macOS root does not have (/home, /srv, ...) to Linux's, so Linux paths name the same files there. Paths under
//! the dirs both have (/tmp, /usr, /var, /etc) are Darling's.
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The Darwin SDK target a Mac's host tools build for (Darling runs x86_64 only)
pub(crate) const TRIPLE: &str = "x86_64-apple-macosx";

/// SwiftPM options (run's and the global ones) that take a value as the next argument
const VALUED: &[&str] = &[
    "--package-path", "--cache-path", "--config-path", "--security-path", "--scratch-path", "--build-path", "--swift-sdks-path", "--toolset",
    "--pkg-config-path", "--default-registry-url", "--netrc-file", "--resolver-fingerprint-checking", "--resolver-signing-entity-checking",
    "-c", "--configuration", "-Xcc", "-Xswiftc", "-Xlinker", "-Xcxx", "-Xxcbuild", "-Xbuild-tools-swiftc", "-Xmanifest", "--triple", "--sdk",
    "--toolchain", "--arch", "--swift-sdk", "--experimental-swift-sdk", "--sanitize", "-j", "--jobs", "--build-system", "--debug-info-format",
    "--product", "--traits", "--explicit-target-dependency-import-check", "--manifest-cache", "--experimental-explicit-module-build-mode",
];

/// `swift run`'s arguments: (SwiftPM options, product, the tool's arguments)
#[derive(Debug, PartialEq)]
struct Run {
    opts: Vec<OsString>,
    product: Option<OsString>,
    args: Vec<OsString>,
}

fn parse(argv: Vec<OsString>) -> Run {
    let mut it = argv.into_iter();
    let mut r = Run { opts: vec![], product: None, args: vec![] };
    while let Some(a) = it.next() {
        let s = a.to_string_lossy();
        if s == "--" {
            break;
        }
        if !s.starts_with('-') {
            r.product = Some(a);
            break;
        }
        let valued = VALUED.contains(&&*s);
        r.opts.push(a);
        if valued {
            r.opts.extend(it.next());
        }
    }
    // after the product (or "--"): the tool's own arguments; a product named after "--" comes first
    if r.product.is_none() {
        r.product = it.next();
    }
    r.args.extend(it);
    r
}

/// `x86sim tool swift ARGS`
pub fn swift(argv: Vec<OsString>) -> Result<i32> {
    let swift = super::shims::real_swift().context("no swift on PATH (x86sim dev setup swift)")?;
    if argv.first().is_some_and(|a| a == "package") {
        return package(&swift, &argv);
    }
    if argv.first().is_none_or(|a| a != "run") {
        return super::shims::exec(&swift, &argv);
    }
    let r = parse(argv[1..].to_vec());
    let sdks = super::darwin_bundle().parent().map(Path::to_path_buf).unwrap_or_default();
    let mut opts = r.opts.clone();
    opts.retain(|o| o != "--skip-build");
    let target: Vec<OsString> = ["--swift-sdks-path".into(), sdks.into_os_string(), "--swift-sdk".into(), TRIPLE.into(), "--build-system".into(), "native".into()].into();
    let product = match r.product {
        Some(p) => p,
        None => only_executable(&swift, &opts)?,
    };
    // a tool that builds for this host runs on it (ShapeScript's helpbuilder links RealityFoundation, which Darling
    // has not); one that does not (SwiftGen: AppKit, CoreText) is built for macOS and runs under Darling. The answer
    // is kept in the package's .build (a failed Linux build of SwiftGen takes a while)
    let scratch = opts.iter().position(|o| o == "--scratch-path").and_then(|i| opts.get(i + 1)).map(PathBuf::from).unwrap_or_else(|| {
        let pkg = opts.iter().position(|o| o == "--package-path").and_then(|i| opts.get(i + 1)).map(PathBuf::from).unwrap_or_else(|| ".".into());
        pkg.join(".build")
    });
    let mark = scratch.join(format!("x86sim-macos-only-{}", product.to_string_lossy()));
    if !mark.exists() {
        let host = Command::new(&swift).arg("build").args(&opts).arg("--product").arg(&product).stdout(Stdio::null()).stderr(Stdio::null()).status().context("running swift build")?;
        if host.success() {
            return super::shims::exec(&swift, &argv);
        }
        std::fs::create_dir_all(&scratch)?;
        std::fs::write(&mark, "")?;
    }
    let build = |extra: &[&str]| {
        let mut c = Command::new(&swift);
        c.arg("build").args(&opts).args(&target).arg("--product").arg(&product).args(extra);
        c
    };
    if !r.opts.iter().any(|o| o == "--skip-build") {
        let st = build(&[]).status().context("running swift build")?;
        if !st.success() {
            return Ok(st.code().unwrap_or(1));
        }
    }
    let out = build(&["--show-bin-path"]).stderr(Stdio::inherit()).output().context("running swift build --show-bin-path")?;
    if !out.status.success() {
        return Ok(out.status.code().unwrap_or(1));
    }
    let exe = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join(&product);
    run(&exe, &r.args)
}

/// The macOS a phase's own tools are built for (Darling's frameworks are older than the SDK's): SwiftPM's macOS
/// default for a package without platforms
pub(crate) const MACOS_MIN: &str = "13.0";

/// `x86sim tool swiftc ARGS`: with a MacOSX SDK (-sdk, else SDKROOT) and no -target, the build is for macOS (TRIPLE)
/// with the Darwin SDK's Swift resources and its ld64.lld (toolset/bin: the SDK's version in the load commands)
pub fn swiftc(argv: Vec<OsString>) -> Result<i32> {
    let swiftc = super::shims::real_swiftc().context("no swiftc on PATH (x86sim dev setup swift)")?;
    let bundle = super::darwin_bundle();
    let extra = macos_args(&argv, std::env::var_os("SDKROOT").as_deref(), &bundle);
    super::shims::exec(&swiftc, &[extra, argv].concat())
}

/// swiftc's added arguments for a macOS build (none for any other)
fn macos_args(argv: &[OsString], sdkroot: Option<&std::ffi::OsStr>, bundle: &Path) -> Vec<OsString> {
    let s: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    if s.iter().any(|a| a == "-target" || a.starts_with("-target=") || a == "-frontend") {
        return vec![];
    }
    let sdk = s.iter().position(|a| a == "-sdk").and_then(|i| s.get(i + 1).cloned()).or_else(|| s.iter().find_map(|a| a.strip_prefix("-sdk=").map(String::from)));
    let sdk = sdk.or_else(|| sdkroot.map(|r| r.to_string_lossy().into_owned())).unwrap_or_default();
    let name = Path::new(sdk.trim_end_matches('/')).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !(name.starts_with("MacOSX") && name.ends_with(".sdk")) {
        return vec![];
    }
    let res = bundle.join("Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift");
    let ld = bundle.join("toolset/bin/ld64.lld");
    let mut v: Vec<OsString> = vec!["-target".into(), format!("{TRIPLE}{MACOS_MIN}").into(), "-resource-dir".into(), res.into(), "-use-ld=lld".into(), "-Xclang-linker".into()];
    v.push(format!("--ld-path={}", ld.display()).into());
    v
}

/// `swift package ...` (a command plugin: Pocket Casts' `swift package plugin generate-code-for-resources`). A plugin's
/// tools may be binary artifacts with macOS variants only (SwiftGen's swiftgen.artifactbundle), which SwiftPM on Linux
/// does not take for the host: the package's resolved artifacts get the Linux triple on those variants
/// (linux_variants), so the plugin runs the macOS executable, which the namespace's binfmt_misc hands to Darling. A
/// phase sets SDKROOT to the macOS SDK for SwiftPM (`xcrun --sdk macosx --show-sdk-path`): the host here is Linux, and
/// swift would build the manifest and plugins against it, so it goes
fn package(swift: &Path, argv: &[OsString]) -> Result<i32> {
    // the package dir and scratch path, as the global options name them
    let value = |name: &str| {
        let eq = format!("{name}=");
        argv.iter().enumerate().find_map(|(i, a)| {
            let s = a.to_string_lossy();
            if s == name { argv.get(i + 1).map(PathBuf::from) } else { s.strip_prefix(&eq).map(PathBuf::from) }
        })
    };
    let pkg = value("--package-path").unwrap_or_else(|| ".".into());
    let scratch = value("--scratch-path").unwrap_or_else(|| pkg.join(".build"));
    let sdkroot = std::env::var_os("SDKROOT").is_some_and(|s| Path::new(&s).file_name().is_some_and(|n| n.to_string_lossy().starts_with("MacOSX")));
    let cmd = |args: &[OsString]| {
        let mut c = Command::new(swift);
        c.args(args);
        if sdkroot {
            c.env_remove("SDKROOT");
        }
        c
    };
    let plugin = subcommand(&argv[1..]).is_some_and(|w| w == "plugin" || !BUILTIN.contains(&w.as_str()));
    if plugin {
        let mut resolve: Vec<OsString> = vec!["package".into(), "--package-path".into(), pkg.into_os_string(), "--scratch-path".into(), scratch.clone().into_os_string()];
        resolve.push("resolve".into());
        let st = cmd(&resolve).status().context("running swift package resolve")?;
        if !st.success() {
            return Ok(st.code().unwrap_or(1));
        }
        linux_variants(&scratch.join("artifacts"))?;
    }
    use std::os::unix::process::CommandExt;
    let e = cmd(argv).exec();
    bail!("{}: {e}", swift.display())
}

/// The first word of `swift package`'s arguments that is no option or option value: its subcommand
fn subcommand(args: &[OsString]) -> Option<String> {
    let mut it = args.iter().map(|a| a.to_string_lossy());
    while let Some(a) = it.next() {
        if !a.starts_with('-') {
            return Some(a.into_owned());
        }
        if VALUED.contains(&&*a) || a == "--allow-writing-to-directory" {
            it.next();
        }
    }
    None
}

/// `swift package` subcommands of SwiftPM's own (any other word names a command plugin's verb)
const BUILTIN: &[&str] = &[
    "add-dependency", "add-product", "add-target", "add-target-dependency", "add-setting", "archive-source", "clean", "completion-tool",
    "compute-checksum", "config", "describe", "diagnose-api-breaking-changes", "dump-package", "dump-symbol-graph", "edit", "experimental-api-diff",
    "init", "install", "learn", "migrate", "purge-cache", "reset", "resolve", "show-dependencies", "show-executables", "show-traits", "tools-version",
    "uninstall", "unedit", "update",
];

/// Each executable artifact in an artifacts dir whose variants are all macOS gets the Linux host's triple on its
/// x86_64 macOS variant (info.json rewritten; the zip SwiftPM checks is not touched). Also the package build-tool
/// plugins' tools of an Xcode build (xcodebuild's retry, sweetpad::build_with_retries). Whether it changed one
pub(crate) fn linux_variants(dir: &Path) -> Result<bool> {
    let mut any = false;
    let host = format!("{}-unknown-linux-gnu", std::env::consts::ARCH);
    for info in walk_info(dir, 4) {
        let Ok(text) = std::fs::read_to_string(&info) else { continue };
        // swiftgen's has a trailing comma, which SwiftPM's JSON reader takes
        let Ok(mut j) = serde_json::from_str::<serde_json::Value>(&trailing_commas(&text)) else { continue };
        let mut changed = false;
        for art in j["artifacts"].as_object_mut().into_iter().flat_map(|a| a.values_mut()) {
            if art["type"] != "executable" {
                continue;
            }
            let Some(vs) = art["variants"].as_array_mut() else { continue };
            let triples = |v: &serde_json::Value| v["supportedTriples"].as_array().cloned().unwrap_or_default();
            if !vs.iter().all(|v| triples(v).iter().all(|t| t.as_str().is_some_and(|t| t.contains("-apple-macos")))) {
                continue;
            }
            if let Some(v) = vs.iter_mut().find(|v| triples(v).iter().any(|t| t.as_str().is_some_and(|t| t.starts_with("x86_64-apple-macos")))) {
                v["supportedTriples"].as_array_mut().unwrap().push(host.clone().into());
                changed = true;
            }
        }
        if changed {
            std::fs::write(&info, serde_json::to_string_pretty(&j)?)?;
            any = true;
        }
    }
    Ok(any)
}

fn walk_info(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut v = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == "info.json") && p.parent().is_some_and(|d| d.extension().is_some_and(|x| x == "artifactbundle")) {
            v.push(p);
        } else if depth > 0 && e.file_type().is_ok_and(|t| t.is_dir()) {
            v.extend(walk_info(&p, depth - 1));
        }
    }
    v
}

/// JSON with the commas before a closing bracket or brace dropped (outside strings)
fn trailing_commas(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut in_str, mut esc) = (false, false);
    let cs: Vec<char> = s.chars().collect();
    for (i, &c) in cs.iter().enumerate() {
        if in_str {
            in_str = !(c == '"' && !esc);
            esc = c == '\\' && !esc;
        } else if c == '"' {
            in_str = true;
        } else if c == ',' && cs[i + 1..].iter().find(|c| !c.is_whitespace()).is_some_and(|n| *n == ']' || *n == '}') {
            continue;
        }
        out.push(c);
    }
    out
}

/// The package's one executable product (`swift run` with no product names it)
fn only_executable(swift: &Path, opts: &[OsString]) -> Result<OsString> {
    let out = Command::new(swift).arg("package").args(opts).arg("dump-package").stderr(Stdio::inherit()).output().context("running swift package dump-package")?;
    let pkg: serde_json::Value = serde_json::from_slice(&out.stdout).context("swift package dump-package")?;
    let exes: Vec<&str> = pkg["products"].as_array().into_iter().flatten().filter(|p| p["type"].get("executable").is_some()).filter_map(|p| p["name"].as_str()).collect();
    match exes[..] {
        [one] => Ok(one.into()),
        [] => bail!("error: no executable product available"),
        _ => bail!("error: multiple executable products available: {}", exes.join(", ")),
    }
}

/// Darling's launcher
pub(crate) fn darling() -> PathBuf {
    crate::config::get("X86SIM_DARLING").map(PathBuf::from).unwrap_or_else(|| crate::aot::repo_root().join("darling-prefix/bin/darling"))
}

/// Whether this process runs in a user namespace other than the initial one (its uid map is not the identity): there
/// Darling's setuid launcher cannot work, and Darling makes a namespace of its own (DARLING_ROOTLESS)
pub(crate) fn in_user_namespace() -> bool {
    std::fs::read_to_string("/proc/self/uid_map").is_ok_and(|m| m.split_whitespace().collect::<Vec<_>>() != ["0", "0", "4294967295"])
}

/// Links in PREFIX's root for each of ROOT's top-level dirs the macOS root has no entry of (to Darling's
/// /Volumes/SystemRoot). The macOS root is Darling's own (LOWER) under the prefix (an overlay's upper dir).
fn link_roots(root: &Path, lower: &Path, prefix: &Path) -> Result<()> {
    for e in std::fs::read_dir(root)?.flatten() {
        let name = e.file_name();
        let at = prefix.join(&name);
        if e.path().is_dir() && at.symlink_metadata().is_err() && lower.join(&name).symlink_metadata().is_err() {
            std::os::unix::fs::symlink(Path::new("/Volumes/SystemRoot").join(&name), &at).with_context(|| format!("linking {}", at.display()))?;
        }
    }
    Ok(())
}

/// binfmt_misc's registrations (`:name:type:offset:magic:mask:interpreter:flags`, INTERP for the interpreter): thin
/// x86_64 Mach-O, and universal ones (fewer than 8 slices: a Java class file has the same magic, then its major version
/// of 45 or more)
fn registrations(interp: &Path) -> [String; 2] {
    let i = interp.display();
    [format!(r":macho-x86_64:M::\xcf\xfa\xed\xfe\x07\x00\x00\x01::{i}:F"), format!(r":macho-fat:M::\xca\xfe\xba\xbe\x00\x00\x00\x00:\xff\xff\xff\xff\xff\xff\xff\xf8:{i}:F")]
}

/// `x86sim tool binfmt INTERP CMD ARGS`, as root of a user namespace with CAP_SYS_ADMIN and CAP_SETFCAP (bwrap --uid 0,
/// xcodebuild/helpers.rs): a binfmt_misc of the namespace's own, with macOS executables handed to INTERP (`macho`),
/// then CMD as the user again (a namespace below, which uses its parent's binfmt_misc; CocoaPods will not run as root)
pub fn binfmt(argv: Vec<OsString>) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    let [interp, cmd, args @ ..] = &argv[..] else { bail!("usage: x86sim tool binfmt INTERP CMD [ARGS]") };
    let interp = Path::new(interp);
    // only the namespace's root can register (the register file is its), so bwrap maps the user to root
    let outer = |f: &str| std::fs::read_to_string(f).ok().and_then(|m| m.split_whitespace().nth(1).map(str::to_string)).with_context(|| format!("reading {f}"));
    let (uid, gid) = (outer("/proc/self/uid_map")?, outer("/proc/self/gid_map")?);
    let dir = c"/proc/sys/fs/binfmt_misc";
    if unsafe { libc::mount(c"binfmt_misc".as_ptr(), dir.as_ptr(), c"binfmt_misc".as_ptr(), 0, std::ptr::null()) } != 0 {
        bail!("mounting binfmt_misc: {}", std::io::Error::last_os_error());
    }
    for r in registrations(interp) {
        std::fs::write("/proc/sys/fs/binfmt_misc/register", r).context("registering macOS executables")?;
    }
    // the maps are written by the child itself (it is root here: mapping its own uid 0 needs CAP_SETFCAP), after
    // fork (unshare needs a single thread), with what was made before it: no allocation there
    let maps: [(&std::ffi::CStr, Vec<u8>); 3] =
        [(c"/proc/self/setgroups", b"deny".to_vec()), (c"/proc/self/uid_map", format!("{uid} 0 1").into_bytes()), (c"/proc/self/gid_map", format!("{gid} 0 1").into_bytes())];
    let mut c = Command::new(cmd);
    c.args(args);
    unsafe {
        c.pre_exec(move || {
            // gone with this process (bwrap --die-with-parent ends it)
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            for (f, text) in &maps {
                let fd = libc::open(f.as_ptr(), libc::O_WRONLY);
                if fd < 0 || libc::write(fd, text.as_ptr().cast(), text.len()) != text.len() as isize {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(fd);
            }
            Ok(())
        });
    }
    let st = c.status().with_context(|| format!("running {}", cmd.to_string_lossy()))?;
    Ok(st.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0)))
}

/// `x86sim tool macho EXE ARGS` (binfmt_misc's interpreter for macOS executables)
pub fn macho(argv: Vec<OsString>) -> Result<i32> {
    let Some((exe, args)) = argv.split_first() else { bail!("usage: x86sim tool macho EXE [ARGS]") };
    // a program may run it with an environment of its own (SwiftGen's command plugin: no HOME, no PATH), where a Mac
    // runs it all the same: the scratch dir and Darling need both. Set while this process has one thread
    if std::env::var_os("HOME").is_none() {
        if let Some(home) = passwd_home() {
            unsafe { std::env::set_var("HOME", home) };
        }
    }
    if std::env::var_os("PATH").is_none() {
        unsafe { std::env::set_var("PATH", "/usr/local/bin:/usr/bin:/bin") };
    }
    run(Path::new(exe), args)
}

/// This user's home dir in the password database
fn passwd_home() -> Option<OsString> {
    use std::os::unix::ffi::OsStrExt;
    let pw = unsafe { libc::getpwuid(libc::getuid()) };
    if pw.is_null() || unsafe { (*pw).pw_dir }.is_null() {
        return None;
    }
    Some(std::ffi::OsStr::from_bytes(unsafe { std::ffi::CStr::from_ptr((*pw).pw_dir) }.to_bytes()).to_os_string())
}

/// Runs the macOS program EXE with ARGS under Darling, in this process's working directory: its exit status
pub fn run(exe: &Path, args: &[OsString]) -> Result<i32> {
    use std::os::fd::AsRawFd;
    let exe = &std::path::absolute(exe)?;
    let rootless = in_user_namespace();
    let scratch = crate::aot::scratch();
    let prefix = scratch.join(if rootless { "macos-prefix-rootless" } else { "macos-prefix" });
    std::fs::create_dir_all(&scratch)?;
    // one program at a time in the prefix: two `darling shell`s starting one container race
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(prefix.with_extension("lock"))?;
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            bail!("locking {}: {}", prefix.display(), std::io::Error::last_os_error());
        }
    }
    let lower = darling().parent().and_then(Path::parent).map(|d| d.join("libexec/darling")).context("Darling's root")?;
    let cmd = |args: &[&std::ffi::OsStr]| {
        let mut c = Command::new(darling());
        c.args(args).env("DPREFIX", &prefix);
        if rootless {
            c.env("DARLING_ROOTLESS", "1");
        }
        c
    };
    let quiet = |mut c: Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    // a new prefix is made by its first run; the links go in while no container runs
    if !prefix.join("System").is_dir() {
        quiet(cmd(&["shell".as_ref(), "true".as_ref()]))?;
        quiet(cmd(&["shutdown".as_ref()]))?;
    }
    link_roots(Path::new("/"), &lower, &prefix)?;
    // a run that ended without its shutdown (a cancelled build) leaves darlingserver's socket: the next server's bind
    // fails ("Address already in use") and no container starts. Under the lock nothing else uses the prefix: a socket
    // no server answers on goes
    let sock = prefix.join(".darlingserver.sock");
    if sock.exists() && !server_answers(&sock) {
        std::fs::remove_file(&sock)?;
    }
    // and a container a run left up (one killed before its shutdown) is stopped: a run from another namespace (a
    // build's) refuses to join it ("Cannot examine the Darling container"), and nothing else uses it under the lock
    let pid = std::fs::read_to_string(prefix.join(".init.pid")).ok().and_then(|p| p.trim().parse::<u32>().ok());
    if pid.is_some_and(|p| Path::new(&format!("/proc/{p}")).exists()) {
        let _ = quiet(cmd(&["shutdown".as_ref()]));
    }
    let guest = Path::new("/Volumes/SystemRoot").join(exe.strip_prefix("/").unwrap_or(exe));
    let mut c = cmd(&["shell".as_ref(), guest.as_os_str()]);
    c.args(args).env("DEVELOPER_DIR", DEVELOPER_DIR).env("TOOLCHAIN_DIR", DEVELOPER_DIR);
    if std::env::var_os("LINUX_SOURCEKIT_LIB_PATH").is_none() {
        if let Some(lib) = sourcekit_lib() {
            c.env("LINUX_SOURCEKIT_LIB_PATH", lib);
        }
    }
    let st = c.status().context("running Darling");
    // the container stays up after its last process (and keeps the build's output open): stop it
    let _ = quiet(cmd(&["shutdown".as_ref()]));
    drop(lock);
    let st = st?;
    Ok(st.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0)))
}

/// Whether a darlingserver listens on SOCK (a prefix's .darlingserver.sock). Its socket is a datagram one: a stream
/// connect to it fails (EPROTOTYPE) even with the server up; with none bound to it, a datagram connect is refused
pub(crate) fn server_answers(sock: &Path) -> bool {
    std::os::unix::net::UnixDatagram::unbound().and_then(|s| s.connect(sock)).is_ok()
}

/// Darling's developer dir: its command line tools, and the toolchain whose usr/lib has sourcekitdInProc.framework
const DEVELOPER_DIR: &str = "/Library/Developer/DarlingCLT";

/// The host Swift toolchain's lib dir with libsourcekitdInProc.so (the `swift` on PATH's)
pub(crate) fn sourcekit_lib() -> Option<PathBuf> {
    let swift = std::fs::canonicalize(crate::dev::which("swift")?).ok()?;
    Some(swift.parent()?.parent()?.join("lib")).filter(|l| l.join("libsourcekitdInProc.so").is_file())
}

/// Where GNU grep is in the namespace's /usr/bin, x86Sim's `grep` taking its place
const GNU_GREP: &str = "/usr/bin/x86sim-gnu-grep";

/// The wrappers of Swift Build's namespace, written in DIR (one build's own: the namespace binds them in place)
pub fn wrappers(dir: &Path) -> Result<()> {
    for t in ["swift@macos", "swiftc@macos", "macho", "grep@mac", "what", "PlistBuddy"] {
        super::tools::write_wrapper(dir, t)?;
    }
    Ok(())
}

/// The namespace's tmp overlays and what each gets bound in, (file, its path there), from the wrappers in DIR: the
/// Mac's /usr/libexec/PlistBuddy (in /usr where there is no /usr/libexec: only a tmp overlay's own top dir takes new
/// entries) and commands in /usr/bin (usr_bin), `swift` and `swiftc` in Swift Build's universal platform. None when one is missing
pub fn overlays(dir: &Path) -> Option<Vec<(PathBuf, Vec<(PathBuf, PathBuf)>)>> {
    let libexec = Path::new("/usr/libexec");
    let over = if libexec.is_dir() { libexec } else { Path::new("/usr") };
    let mut v = vec![(over.into(), vec![(dir.join("PlistBuddy"), libexec.join("PlistBuddy"))]), ("/usr/bin".into(), usr_bin(dir)?)];
    // the path as it resolves (`current` is a link): a bind under a link would go where the link points anyway
    if let Ok(up) = std::fs::canonicalize(super::setup::swiftbuild::universal_platform()) {
        v.push((up.clone(), vec![(dir.join("swift"), up.join("swift")), (dir.join("swiftc"), up.join("swiftc"))]));
    }
    Some(v)
}

/// What the namespace's /usr/bin (a tmp overlay) gets bound in, with the wrappers in DIR: (file, its path there). None
/// when one is missing
fn usr_bin(dir: &Path) -> Option<Vec<(PathBuf, PathBuf)>> {
    let mut b = vec![];
    let bin = Path::new("/usr/bin");
    if !bin.join("what").exists() {
        b.push((dir.join("what"), bin.join("what")));
    }
    // Arch keeps it in /usr/bin/core_perl
    if !bin.join("shasum").exists() {
        if let Some(p) = super::which("shasum") {
            b.push((p, bin.join("shasum")));
        }
    }
    b.push((std::fs::canonicalize(bin.join("grep")).ok()?, GNU_GREP.into()));
    b.push((dir.join("grep"), bin.join("grep")));
    Some(b)
}

/// `x86sim tool grep@mac ARGS` (the namespace's /usr/bin/grep): GNU grep, with `\d` and `\D` in basic and extended
/// patterns read as digit and non-digit, as macOS's BSD grep reads them (GNU grep warns and reads `d`)
pub fn grep(argv: Vec<OsString>) -> Result<i32> {
    super::shims::exec(GNU_GREP, &grep_args(argv))
}

/// grep's arguments with the patterns' `\d` / `\D` made bracket expressions
fn grep_args(mut argv: Vec<OsString>) -> Vec<OsString> {
    // the short options that take a value, and the long ones that take it as the next argument
    const SHORT: &str = "efmABCdD";
    const LONG: &[&str] = &[
        "--regexp", "--file", "--max-count", "--after-context", "--before-context", "--context", "--directories", "--devices", "--label",
        "--include", "--exclude", "--exclude-from", "--exclude-dir", "--binary-files", "--group-separator",
    ];
    let mut patterns = vec![];
    let (mut explicit, mut literal, mut operand) = (false, false, None);
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].to_string_lossy().into_owned();
        if a == "--" {
            operand = operand.or((i + 1 < argv.len()).then_some(i + 1));
            break;
        } else if let Some(long) = a.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or(long);
            literal |= ["fixed-strings", "perl-regexp"].contains(&name);
            if name == "regexp" {
                explicit = true;
                if long.contains('=') {
                    patterns.push((i, a.find('=').unwrap() + 1));
                } else if i + 1 < argv.len() {
                    patterns.push((i + 1, 0));
                }
            }
            if !long.contains('=') && LONG.contains(&&*format!("--{name}")) {
                i += 1;
            }
        } else if a.len() > 1 && a.starts_with('-') {
            for (at, c) in a.char_indices().skip(1) {
                literal |= c == 'F' || c == 'P';
                if SHORT.contains(c) {
                    let rest = at + c.len_utf8();
                    let value = if rest < a.len() { Some((i, rest)) } else { (i + 1 < argv.len()).then(|| { i += 1; (i, 0) }) };
                    if c == 'e' {
                        explicit = true;
                        patterns.extend(value);
                    }
                    break;
                }
            }
        } else if operand.is_none() {
            operand = Some(i);
        }
        i += 1;
    }
    if !explicit {
        patterns.extend(operand.map(|o| (o, 0)));
    }
    if literal {
        return argv;
    }
    for (i, from) in patterns {
        let a = argv[i].to_string_lossy().into_owned();
        if a[from..].contains("\\d") || a[from..].contains("\\D") {
            argv[i] = format!("{}{}", &a[..from], bsd_digits(&a[from..])).into();
        }
    }
    argv
}

/// A pattern with `\d` / `\D` outside bracket expressions written as [0-9] / [^0-9]
fn bsd_digits(p: &str) -> String {
    let mut out = String::new();
    let mut it = p.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some('d') => out.push_str("[0-9]"),
                Some('D') => out.push_str("[^0-9]"),
                Some(n) => {
                    out.push('\\');
                    out.push(n);
                }
                None => out.push('\\'),
            },
            // a bracket expression, copied as it is: "]" first (after "^") is a member, and so is "[:class:]"
            '[' => {
                out.push('[');
                if it.peek() == Some(&'^') {
                    out.push(it.next().unwrap());
                }
                if it.peek() == Some(&']') {
                    out.push(it.next().unwrap());
                }
                while let Some(b) = it.next() {
                    out.push(b);
                    if b == '[' && matches!(it.peek(), Some(':' | '.' | '=')) {
                        let kind = it.next().unwrap();
                        out.push(kind);
                        while let Some(x) = it.next() {
                            out.push(x);
                            if x == kind && it.peek() == Some(&']') {
                                out.push(it.next().unwrap());
                                break;
                            }
                        }
                    } else if b == ']' {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    /// swiftc builds for macOS only with a MacOSX SDK and no target of the command line's own
    #[test]
    fn swiftc_macos_args() {
        let b = Path::new("/b");
        let mac = "/b/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX27.2.sdk";
        let ios = "/b/Developer/Platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator27.2.sdk";
        let a = macos_args(&os(&["-O", "-sdk", mac, "x.swift", "-o", "x"]), None, b);
        assert_eq!(a[..2], os(&["-target", "x86_64-apple-macosx13.0"]));
        assert!(a.contains(&OsString::from("--ld-path=/b/toolset/bin/ld64.lld")));
        assert!(!macos_args(&os(&["x.swift"]), Some(std::ffi::OsStr::new(mac)), b).is_empty(), "SDKROOT");
        assert!(!macos_args(&os(&[&format!("-sdk={mac}/"), "x.swift"]), None, b).is_empty());
        assert!(macos_args(&os(&["-sdk", mac, "-target", "arm64-apple-macosx14.0", "x.swift"]), None, b).is_empty());
        assert!(macos_args(&os(&["-sdk", ios, "x.swift"]), Some(std::ffi::OsStr::new(mac)), b).is_empty());
        assert!(macos_args(&os(&["x.swift"]), None, b).is_empty());
        assert!(macos_args(&os(&["-frontend", "-c", "x.swift"]), Some(std::ffi::OsStr::new(mac)), b).is_empty());
    }

    #[test]
    fn run_args_split_at_the_product() {
        // Home Assistant's Tools/build_tool
        let r = parse(os(&["--disable-sandbox", "--package-path", "/p/BuildTools", "--cache-path", "/p/.build/c", "--scratch-path", "/p/BuildTools/.build", "swiftgen", "config", "run", "-c", "x.yml"]));
        assert_eq!(r.opts, os(&["--disable-sandbox", "--package-path", "/p/BuildTools", "--cache-path", "/p/.build/c", "--scratch-path", "/p/BuildTools/.build"]));
        assert_eq!(r.product, Some("swiftgen".into()));
        assert_eq!(r.args, os(&["config", "run", "-c", "x.yml"]));
        // -c's value is no product; "--opt=value" is one argument
        let r = parse(os(&["-c", "release", "--scratch-path=/s", "swiftformat", "--disable", "a,b", "."]));
        assert_eq!(r.opts, os(&["-c", "release", "--scratch-path=/s"]));
        assert_eq!(r.product, Some("swiftformat".into()));
        assert_eq!(r.args, os(&["--disable", "a,b", "."]));
    }

    #[test]
    fn run_args_after_dashes() {
        let r = parse(os(&["-v", "--", "tool", "-x"]));
        assert_eq!((r.opts, r.product, r.args), (os(&["-v"]), Some("tool".into()), os(&["-x"])));
        let r = parse(os(&["--skip-build"]));
        assert_eq!((r.opts, r.product, r.args), (os(&["--skip-build"]), None, vec![]));
    }

    #[test]
    fn macos_only_executables_get_the_linux_triple() {
        let t = std::env::temp_dir().join(format!("x86sim-macos-art-{}", std::process::id()));
        let b = t.join("swiftgenplugin/swiftgen/swiftgen.artifactbundle");
        std::fs::create_dir_all(&b).unwrap();
        // SwiftGen's own, trailing comma and all
        std::fs::write(b.join("info.json"), r#"{"schemaVersion": "1.0", "artifacts": {"swiftgen": {"type": "executable", "version": "6.6.2",
            "variants": [{"path": "swiftgen/bin/swiftgen", "supportedTriples": ["x86_64-apple-macosx", "arm64-apple-macosx"]},]}}}"#).unwrap();
        let l = t.join("lint/SwiftLintBinary.artifactbundle");
        std::fs::create_dir_all(&l).unwrap();
        let lint = r#"{"artifacts": {"swiftlint": {"type": "executable", "variants": [{"path": "m", "supportedTriples": ["x86_64-apple-macosx"]}, {"path": "l", "supportedTriples": ["x86_64-unknown-linux-gnu"]}]}}}"#;
        std::fs::write(l.join("info.json"), lint).unwrap();
        linux_variants(&t).unwrap();
        let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(b.join("info.json")).unwrap()).unwrap();
        let host = format!("{}-unknown-linux-gnu", std::env::consts::ARCH);
        assert_eq!(j["artifacts"]["swiftgen"]["variants"][0]["supportedTriples"], serde_json::json!(["x86_64-apple-macosx", "arm64-apple-macosx", host]));
        // one with a Linux variant of its own is left as it is
        assert_eq!(std::fs::read_to_string(l.join("info.json")).unwrap(), lint);
        let words = |v: &[&str]| subcommand(&os(v));
        // Pocket Casts' Makefile
        assert_eq!(words(&["plugin", "--allow-writing-to-directory", "..", "generate-code-for-resources"]), Some("plugin".into()));
        assert_eq!(words(&["--package-path", "/p", "--allow-writing-to-directory", "..", "resolve"]), Some("resolve".into()));
        assert_eq!(trailing_commas(r#"{"a": ["x,]", 1, ], "b": {"c": 2 ,}}"#), r#"{"a": ["x,]", 1 ], "b": {"c": 2 }}"#);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn binfmt_registrations() {
        let [thin, fat] = registrations(Path::new("/x/macho"));
        assert_eq!(thin, r":macho-x86_64:M::\xcf\xfa\xed\xfe\x07\x00\x00\x01::/x/macho:F");
        assert_eq!(fat, r":macho-fat:M::\xca\xfe\xba\xbe\x00\x00\x00\x00:\xff\xff\xff\xff\xff\xff\xff\xf8:/x/macho:F");
        // the fat mask takes a 2-slice universal binary, not a Java class file (major 52)
        let bytes = |s: &str| s.split("\\x").skip(1).map(|h| u8::from_str_radix(&h[..2], 16).unwrap()).collect::<Vec<u8>>();
        let (magic, mask) = (bytes(fat.split(':').nth(4).unwrap()), bytes(fat.split(':').nth(5).unwrap()));
        let hit = |f: &[u8]| f.iter().zip(&mask).map(|(b, m)| b & m).eq(magic.iter().copied());
        assert!(hit(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2]));
        assert!(!hit(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52]));
    }

    #[test]
    fn roots_linked_where_the_prefix_has_none() {
        let t = std::env::temp_dir().join(format!("x86sim-macos-{}", std::process::id()));
        let (root, lower, prefix) = (t.join("root"), t.join("lower"), t.join("prefix"));
        for d in ["home", "srv", "usr", "tmp", "etc"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("file"), "").unwrap();
        // the upper dir has usr; tmp and etc are the lower root's only
        std::fs::create_dir_all(prefix.join("usr")).unwrap();
        std::fs::create_dir_all(&lower).unwrap();
        std::os::unix::fs::symlink("private/tmp", lower.join("tmp")).unwrap();
        std::fs::create_dir_all(lower.join("etc")).unwrap();
        link_roots(&root, &lower, &prefix).unwrap();
        link_roots(&root, &lower, &prefix).unwrap();
        assert_eq!(std::fs::read_link(prefix.join("home")).unwrap(), Path::new("/Volumes/SystemRoot/home"));
        assert_eq!(std::fs::read_link(prefix.join("srv")).unwrap(), Path::new("/Volumes/SystemRoot/srv"));
        for d in ["tmp", "etc", "file"] {
            assert!(prefix.join(d).symlink_metadata().is_err(), "{d}");
        }
        assert!(prefix.join("usr").is_dir() && !prefix.join("usr").is_symlink());
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn grep_reads_digits_as_bsd_grep() {
        assert_eq!(bsd_digits(r"\d+\.\d+\.\d+"), r"[0-9]+\.[0-9]+\.[0-9]+");
        assert_eq!(bsd_digits(r"\D[\d]\w"), r"[^0-9][\d]\w");
        assert_eq!(bsd_digits(r"[]\d[:digit:]]\d"), r"[]\d[:digit:]][0-9]");
        assert_eq!(bsd_digits(r"[^]x]\d\\d"), r"[^]x][0-9]\\d");
        let args = |v: &[&str]| grep_args(os(v)).into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>();
        // Firefox's nimbus-fml.sh
        assert_eq!(args(&["-E", "-o", r"\d+\.\d+"]), ["-E", "-o", r"[0-9]+\.[0-9]+"]);
        assert_eq!(args(&["-A", "3", r"\d", "f"]), ["-A", "3", "[0-9]", "f"]);
        assert_eq!(args(&["-A3", r"x\d", r"\d"]), ["-A3", "x[0-9]", r"\d"]);
        assert_eq!(args(&["-oe", r"\d", "-e", r"\D", r"\d"]), ["-oe", "[0-9]", "-e", "[^0-9]", r"\d"]);
        assert_eq!(args(&[r"-e\d", r"--regexp=\d", "--context", r"\d", "--", r"\d"]), ["-e[0-9]", "--regexp=[0-9]", "--context", r"\d", "--", r"\d"]);
        assert_eq!(args(&["--", r"\d", "file"]), ["--", "[0-9]", "file"]);
        // fixed strings and Perl patterns are grep's own
        assert_eq!(args(&["-F", r"\d"]), ["-F", r"\d"]);
        assert_eq!(args(&["-oP", r"\d"]), ["-oP", r"\d"]);
    }
}
