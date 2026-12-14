//! The Swift toolchain's lldb made to run here for `x86sim debug` (Swift values in `frame variable`, `po`,
//! `expression`). Two things keep it from running as installed:
//! 1. liblldb links the libpython3.X it was built with. When the system has another one, a private CPython of that
//!    version (python-build-standalone, pinned by sha256) goes in <base>/python-3.X, used through LD_LIBRARY_PATH /
//!    PYTHONHOME for lldb only.
//! 2. Swift expressions compile with the resource dir lldb derives from liblldb's real path, which on Linux is the
//!    Linux one (its module maps collide with the iOS SDK's). <base>/toolchain is a view with copies of lldb, lldb-dap
//!    and liblldb (reflinks where the file system has them) whose usr/lib/swift is the Darwin resource dir.
//! 3. swift.org's Ubuntu 24.04 toolchain links libraries newer distributions dropped (libxml2.so.2, and the ICU 74 it
//!    links: libxml2 2.14 is libxml2.so.16, #296). Ubuntu 26.04 gets swift.org's 26.04 build (#377), so this is for a
//!    24.04 build an older x86Sim installed there and for other distributions on the 24.04 build. The ones the host
//!    lacks (ldd) come from Ubuntu 24.04's packages, pinned by sha256 (tools/dev/pins.toml [lldb_libs]), into
//!    <base>/lib, used through LD_LIBRARY_PATH for lldb only.
use crate::aot::repo_root;
use crate::dev::{dev_home, sdk_bundle};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// python-build-standalone x86_64 install_only_stripped builds: (Python X.Y, release tag, full version, sha256)
const PBS: &[(&str, &str, &str, &str)] = &[
    ("3.9", "20251014", "3.9.24", "0339804b69bc00d5dde58c6694174c8e97e6f16c8ace90fe9a1b1a15456ac510"),
    ("3.10", "20251014", "3.10.19", "c0b09b744293f2aad85b1ef84544f8a7ba383675b29d1f7efd1e96bb9984399f"),
    ("3.11", "20261026", "3.11.18", "17c4978a36c496dc53c08899ef8dad1ad2734f6325f08d6033a1e66419e0af26"),
    ("3.12", "20261026", "3.12.16", "ce4f6d0a6cfdb3bed6e44c2f9affd85943c76a42e25ad3a259002f31d6fb8a20"),
    ("3.13", "20261026", "3.13.18", "df15fe60d3ff55bf9dcf25824b5572756bb8816ff93865a273d3301d7066a8b7"),
    ("3.14", "20261026", "3.14.10", "4d3c16c59ed0802a3d1d34d8bce504b15ceeaff39d62dadecc6a9fa803412aed"),
];
/// Sonames the toolchain's lldb may need that a host can lack: (soname, the pinned package's file name prefix, the
/// libraries taken from it, by soname)
const COMPAT: &[(&str, &str, &[&str])] =
    &[("libxml2.so.2", "libxml2_", &["libxml2.so.2"]), ("libicuuc.so.74", "libicu74_", ICU74), ("libicudata.so.74", "libicu74_", ICU74), ("libicui18n.so.74", "libicu74_", ICU74)];
const ICU74: &[&str] = &["libicuuc.so.74", "libicudata.so.74", "libicui18n.so.74"];
/// 3: lldb-dap in the view (the MCP debug session); 4: usr/lib*/python* in the view (ubi9 toolchains)
const STAMP_VERSION: u32 = 4;

/// A set-up Swift lldb (<base>/stamp.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwiftLldb {
    pub version: u32,
    pub toolchain: PathBuf,
    /// liblldb's path, size and mtime: a toolchain update sets up again
    pub liblldb: (PathBuf, u64, i64),
    pub python_home: Option<PathBuf>,
    pub ld_library_path: Vec<PathBuf>,
    /// the Darwin resource dir: None means po / expression of Swift values do not work
    pub resource_dir: Option<PathBuf>,
    pub lldb: PathBuf,
    pub lldb_dap: Option<PathBuf>,
    pub lldb_version: String,
}

impl SwiftLldb {
    /// Sets up `cmd` to run this lldb (or, with None, the system's)
    pub fn apply_env(info: Option<&SwiftLldb>, cmd: &mut Command) {
        // a debuginfod lookup per image (0.4 s each, ~1000 images in an app)
        cmd.env_remove("DEBUGINFOD_URLS");
        let Some(info) = info else { return };
        if !info.ld_library_path.is_empty() {
            cmd.env("LD_LIBRARY_PATH", library_path(&info.ld_library_path));
        }
        if let Some(h) = &info.python_home {
            cmd.env("PYTHONHOME", h).env_remove("PYTHONPATH");
        }
    }
}

/// `first`, then this process's LD_LIBRARY_PATH, as one LD_LIBRARY_PATH. Its folders one by one: taken whole, a
/// value with several (a ':' in it) made join_paths fail and lldb ran with an empty library path.
fn library_path(first: &[PathBuf]) -> std::ffi::OsString {
    let mut p = first.to_vec();
    p.extend(std::env::var_os("LD_LIBRARY_PATH").iter().flat_map(std::env::split_paths).filter(|d| !d.as_os_str().is_empty()));
    std::env::join_paths(p).unwrap_or_default()
}

pub fn base() -> PathBuf {
    dev_home().join("swift-lldb")
}

fn realpath(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// A Darwin-layout Swift resource dir: the SDK bundle's, or the repo's sdks/swift-lib
fn darwin_resource_dir() -> Option<PathBuf> {
    [sdk_bundle().join("Developer/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift"), repo_root().join("sdks/swift-lib")]
        .into_iter()
        .find(|d| d.join("iphonesimulator").is_dir())
        .map(|d| realpath(&d))
}

/// The simulator SDK of ios / tvos / watchos / xros
pub fn sim_sdk(platform: &str) -> Option<PathBuf> {
    let name = match platform {
        "tvos" => "AppleTVSimulator",
        "watchos" => "WatchSimulator",
        "xros" => "XRSimulator",
        _ => "iPhoneSimulator",
    };
    [sdk_bundle().join(format!("Developer/Platforms/{name}.platform/Developer/SDKs/{name}.sdk")), repo_root().join(format!("sdks/{name}.sdk"))]
        .into_iter()
        .find(|d| d.join("SDKSettings.json").is_file())
        .map(|d| realpath(&d))
}

/// usr/ dirs of Swift toolchains that have an lldb, most preferred first
pub fn toolchains() -> Vec<PathBuf> {
    let mut c: Vec<PathBuf> = std::env::var_os("X86SIM_SWIFT_TOOLCHAIN").map(|t| PathBuf::from(t).join("usr")).into_iter().collect();
    c.push(dev_home().join("swift/usr"));
    // the swift on PATH: through toolchain_root(), which sees through a proxy such as swiftly's (its swift is a link
    // to the swiftly binary, whose parent's parent is no toolchain)
    if let Ok(root) = crate::dev::setup::sdk::toolchain_root() {
        c.push(root.join("usr"));
    }
    c.extend(["/usr/lib/swift/usr", "/usr/share/swift/usr", "/opt/swift/usr"].map(PathBuf::from));
    let mut out: Vec<PathBuf> = vec![];
    for u in c.iter().map(|u| realpath(u)) {
        // lib/swift: a Swift toolchain, not an upstream LLVM
        if !out.contains(&u) && u.join("bin/lldb").is_file() && liblldb(&u).is_some() && u.join("lib/swift").is_dir() {
            out.push(u);
        }
    }
    out
}

/// The toolchain's real liblldb file
fn liblldb(usr: &Path) -> Option<PathBuf> {
    let mut names: Vec<String> = std::fs::read_dir(usr.join("lib")).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("liblldb.so")).collect();
    names.sort();
    names.last().map(|n| realpath(&usr.join("lib").join(n)))
}

/// DT_NEEDED names of an ELF64 little-endian file (its SHT_DYNAMIC section and that section's string table)
fn elf_needed(path: &Path) -> Option<Vec<String>> {
    let f = std::fs::File::open(path).ok()?;
    let b = unsafe { memmap2::Mmap::map(&f) }.ok()?;
    let int = |o: usize, n: usize| -> Option<usize> { Some(b.get(o..o + n)?.iter().rev().fold(0, |v, x| v << 8 | *x as usize)) };
    if b.len() < 64 || &b[..4] != b"\x7fELF" || b[4] != 2 || b[5] != 1 {
        return None;
    }
    let (shoff, shentsize, shnum) = (int(0x28, 8)?, int(0x3a, 2)?, int(0x3c, 2)?);
    // a section header's (type, link, offset, size)
    let sec = |i: usize| -> Option<(usize, usize, usize, usize)> {
        let o = shoff + i * shentsize;
        Some((int(o + 4, 4)?, int(o + 40, 4)?, int(o + 24, 8)?, int(o + 32, 8)?))
    };
    let (_, link, off, size) = (0..shnum).filter_map(sec).find(|s| s.0 == 6)?;
    let (_, _, stroff, strsize) = sec(link)?;
    let strs = b.get(stroff..stroff + strsize)?;
    let name = |v: usize| strs.get(v..).and_then(|t| t.split(|c| *c == 0).next()).map(|n| String::from_utf8_lossy(n).into_owned());
    let mut out = vec![];
    // (d_tag, d_val) pairs up to DT_NULL; DT_NEEDED = 1
    for e in (off..off + size).step_by(16) {
        match int(e, 8)? {
            0 => break,
            1 => out.extend(name(int(e + 8, 8)?)),
            _ => {}
        }
    }
    Some(out)
}

/// The libpython3.X a library links
fn python_needed(lib: &Path) -> Option<String> {
    elf_needed(lib)?.iter().find_map(|n| n.strip_prefix("libpython")?.split(".so").next().map(String::from))
}

fn file_key(p: &Path) -> Result<(PathBuf, u64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(p)?;
    Ok((p.to_path_buf(), m.size(), m.mtime()))
}

/// (exit ok, stdout, stderr) of a command
fn runs(mut cmd: Command) -> (bool, String, String) {
    cmd.stdin(Stdio::null());
    match crate::cancel::output(cmd.stdout(Stdio::piped()).stderr(Stdio::piped())) {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string(), String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => (false, String::new(), e.to_string()),
    }
}

/// The private CPython `ver` in <base>/python-<ver>: its prefix
fn install_python(ver: &str, say: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    let dest = base().join(format!("python-{ver}"));
    if dest.join(format!("lib/libpython{ver}.so.1.0")).is_file() {
        return Ok(dest);
    }
    let Some(&(_, tag, full, sha)) = PBS.iter().find(|p| p.0 == ver) else {
        bail!("lldb needs libpython{ver} and x86sim has no private build of it pinned (install Python {ver}'s shared library, or X86SIM_LLDB=/path/to/lldb)");
    };
    ensure!(std::env::consts::ARCH == "x86_64", "no private Python for {} hosts (install libpython{ver})", std::env::consts::ARCH);
    let url = format!("https://github.com/astral-sh/python-build-standalone/releases/download/{tag}/cpython-{full}%2B{tag}-x86_64-unknown-linux-gnu-install_only_stripped.tar.gz");
    std::fs::create_dir_all(base())?;
    let tmp = base().join(format!(".python-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let r = (|| -> Result<()> {
        let tgz = tmp.join("python.tar.gz");
        say(&format!("== swift lldb: download Python {full} ({url})"));
        // quiet (no progress bar), and a stalled download fails instead of hanging the first `x86sim debug`
        let ok = Command::new("curl")
            .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3", "--connect-timeout", "30", "--speed-limit", "1024", "--speed-time", "60", "-o"])
            .arg(&tgz)
            .arg(&url)
            .status()?
            .success();
        ensure!(ok, "Python download failed");
        let got = crate::ocr::sha256_file(&tgz)?;
        ensure!(got == sha, "Python download: sha256 {got}, expected {sha}");
        say(&format!("== swift lldb: unpack into {}", dest.display()));
        ensure!(Command::new("tar").arg("-xzf").arg(&tgz).arg("-C").arg(&tmp).status()?.success(), "unpacking Python failed");
        let src = tmp.join("python");
        ensure!(src.join(format!("lib/libpython{ver}.so.1.0")).is_file(), "no libpython{ver}.so.1.0 in the archive");
        // lldb needs libpython and the standard library, not Tk, IDLE, pip, headers or man pages (~30 MB)
        let lib = src.join("lib");
        let mut drop = vec![src.join("share"), src.join("include")];
        drop.extend(
            std::fs::read_dir(&lib)?
                .flatten()
                .filter(|e| ["tcl", "tk", "itcl", "thread", "libtcl", "libtk", "libitcl"].iter().any(|p| e.file_name().to_string_lossy().starts_with(p)))
                .map(|e| e.path()),
        );
        drop.extend(["idlelib", "ensurepip", "tkinter", "turtledemo", "lib2to3", "site-packages"].map(|d| lib.join(format!("python{ver}/{d}"))));
        for p in drop {
            let _ = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
        std::fs::create_dir_all(lib.join(format!("python{ver}/site-packages")))?;
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&src, &dest)?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r.map(|_| dest)
}

/// What `bin` (with `ld` first on the library path) links that the dynamic loader does not find (ldd's "not found")
fn missing_libs(bin: &Path, ld: &[PathBuf]) -> Vec<String> {
    let mut c = Command::new("ldd");
    c.arg(bin);
    if !ld.is_empty() {
        c.env("LD_LIBRARY_PATH", library_path(ld));
    }
    let (_, out, _) = runs(c);
    not_found(&out)
}

fn not_found(ldd: &str) -> Vec<String> {
    let mut v: Vec<String> = ldd.lines().filter_map(|l| l.trim().strip_suffix("=> not found").map(|n| n.trim().to_string())).collect();
    v.dedup();
    v
}

/// <base>/lib with the libraries `missing` names that a pinned package has ([`COMPAT`]); Ok(None) when there are none
fn install_compat(missing: &[String], say: &mut dyn FnMut(&str)) -> Result<Option<PathBuf>> {
    let dest = base().join("lib");
    let pin = crate::dev::pins::get("lldb_libs");
    let mut debs: Vec<(&str, &[&str])> = vec![];
    let mut ours = false;
    for m in missing {
        if let Some(&(_, deb, libs)) = COMPAT.iter().find(|c| c.0 == m) {
            ours = true;
            if !debs.iter().any(|d| d.0 == deb) && !libs.iter().all(|l| dest.join(l).exists()) {
                debs.push((deb, libs));
            }
        }
    }
    if !ours {
        return Ok(None);
    }
    // there from an earlier setup
    if debs.is_empty() {
        return Ok(Some(dest));
    }
    ensure!(std::env::consts::ARCH == "x86_64", "lldb needs {} and x86sim has them for x86_64 hosts only", missing.join(", "));
    std::fs::create_dir_all(&dest)?;
    let tmp = base().join(format!(".lib-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let r = (|| -> Result<()> {
        for (prefix, libs) in debs {
            let (file, sha) = pin.files.iter().find(|f| f.0.starts_with(prefix)).with_context(|| format!("tools/dev/pins.toml [lldb_libs] has no {prefix}*"))?;
            let url = format!("{}/{file}", pin.url);
            let deb = tmp.join(file);
            say(&format!("== swift lldb: download {file} ({} for lldb, from Ubuntu 24.04)", libs.join(", ")));
            let ok = Command::new("curl")
                .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3", "--connect-timeout", "30", "--speed-limit", "1024", "--speed-time", "60", "-o"])
                .arg(&deb)
                .arg(&url)
                .status()?
                .success();
            ensure!(ok, "downloading {url} failed");
            let got = crate::ocr::sha256_file(&deb)?;
            ensure!(got == *sha, "{file}: sha256 {got}, expected {sha}");
            let out = tmp.join(prefix.trim_end_matches('_'));
            std::fs::create_dir_all(&out)?;
            let tar = out.join("data.tar");
            std::fs::write(&tar, deb_data(&std::fs::read(&deb)?)?)?;
            ensure!(Command::new("tar").arg("-xf").arg(&tar).arg("-C").arg(&out).status()?.success(), "unpacking {file} failed");
            let lib = out.join("usr/lib/x86_64-linux-gnu");
            // each soname and the file it links to, as packaged
            for e in std::fs::read_dir(&lib)?.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if libs.iter().any(|l| n == *l || n.starts_with(&format!("{l}."))) {
                    let to = dest.join(&n);
                    let _ = std::fs::remove_file(&to);
                    std::fs::rename(e.path(), &to)?;
                }
            }
            ensure!(libs.iter().all(|l| dest.join(l).exists()), "{file} has no {}", libs.join(", "));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r.map(|_| Some(dest))
}

/// The data.tar of a Debian package (an ar archive): its data.tar.zst / .xz / .gz member, uncompressed
fn deb_data(deb: &[u8]) -> Result<Vec<u8>> {
    ensure!(deb.starts_with(b"!<arch>\n"), "not a Debian package");
    let mut o = 8;
    while o + 60 <= deb.len() {
        let h = &deb[o..o + 60];
        let name = String::from_utf8_lossy(&h[..16]).trim().trim_end_matches('/').to_string();
        let size: usize = String::from_utf8_lossy(&h[48..58]).trim().parse().context("a bad ar member header")?;
        let body = deb.get(o + 60..o + 60 + size).context("a cut-off package")?;
        if let Some(kind) = name.strip_prefix("data.tar") {
            use std::io::Read;
            let mut out = vec![];
            match kind {
                "" => out.extend_from_slice(body),
                ".zst" => out = zstd::stream::decode_all(body)?,
                ".xz" => {
                    liblzma::read::XzDecoder::new(body).read_to_end(&mut out)?;
                }
                ".gz" => {
                    flate2::read::GzDecoder::new(body).read_to_end(&mut out)?;
                }
                k => bail!("data.tar{k}: an unknown compression"),
            }
            return Ok(out);
        }
        o += 60 + size + (size & 1);
    }
    bail!("no data.tar in the package")
}

/// <base>/toolchain/usr: copies of lldb, lldb-dap and liblldb whose usr/lib/swift is the Darwin resource dir
fn make_shadow(usr: &Path, lib: &Path, res: &Path, say: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    use std::os::unix::fs::symlink;
    let root = base().join("toolchain");
    let tmp = base().join("toolchain.tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    say(&format!("== swift lldb: toolchain view with the Darwin resource dir in {}", root.display()));
    let (b, l) = (tmp.join("usr/bin"), tmp.join("usr/lib"));
    std::fs::create_dir_all(&b)?;
    std::fs::create_dir_all(&l)?;
    // lldb finds its resource dir from liblldb's resolved path, and each binary loads liblldb through $ORIGIN: copies
    let copy = |from: &Path, to: &Path| -> Result<()> {
        let o = Command::new("cp").arg("--reflink=auto").arg(from).arg(to).output()?;
        ensure!(o.status.success(), "copying {} failed: {}", from.display(), String::from_utf8_lossy(&o.stderr).trim());
        Ok(())
    };
    for e in std::fs::read_dir(usr.join("bin"))?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        match n.as_str() {
            "lldb" | "lldb-dap" => copy(&e.path(), &b.join(&n))?,
            _ if n.starts_with("lldb") || n == "repl_swift" => symlink(e.path(), b.join(&n))?,
            _ => {}
        }
    }
    let name = lib.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // liblldb.so.21.0.0 -> its soname liblldb.so.21.0
    let soname = name.match_indices('.').nth(3).map(|(i, _)| name[..i].to_string()).unwrap_or(name.clone());
    copy(lib, &l.join(&soname))?;
    if soname != "liblldb.so" {
        symlink(&soname, l.join("liblldb.so"))?;
    }
    symlink(res, l.join("swift"))?;
    for e in std::fs::read_dir(usr.join("lib"))?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n == "clang" || n == "lldb" || (n.starts_with("lib") && !n.starts_with("liblldb")) {
            symlink(e.path(), l.join(&n))?;
        }
    }
    // lldb's Python package, which lldb imports at startup from a place fixed at build time relative to liblldb
    // (usr/local/lib64/python3.x on the Ubuntu builds, usr/lib64/python3.9 on ubi9): copies, since its _lldb is a
    // relative link to ../lib/liblldb.so, which must be the view's copy
    let mut py = vec![PathBuf::from("local")];
    for d in ["lib", "lib64"] {
        py.extend(
            std::fs::read_dir(usr.join(d))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("python") && e.path().is_dir())
                .map(|e| Path::new(d).join(e.file_name())),
        );
    }
    for p in py.iter().filter(|p| usr.join(p).is_dir()) {
        std::fs::create_dir_all(tmp.join("usr").join(p).parent().unwrap_or(Path::new("")))?;
        ensure!(Command::new("cp").arg("-a").arg(usr.join(p)).arg(tmp.join("usr").join(p)).status()?.success(), "copying {} failed", usr.join(p).display());
    }
    let _ = std::fs::remove_dir_all(&root);
    std::fs::rename(&tmp, &root)?;
    Ok(root.join("usr"))
}

/// Sets up the newest usable toolchain's lldb (the others when one fails)
pub fn setup(say: &mut dyn FnMut(&str)) -> Result<SwiftLldb> {
    let tcs = toolchains();
    ensure!(!tcs.is_empty(), "no Swift toolchain with lldb found (x86sim dev setup swift, or a swift package)");
    let mut errors = vec![];
    for usr in tcs {
        match setup_one(&usr, say) {
            Ok(i) => return Ok(i),
            Err(e) => {
                say(&format!("   {}: {e:#}", usr.display()));
                errors.push(format!("{}: {e:#}", usr.display()));
            }
        }
    }
    bail!("{}", errors.join("; "))
}

fn setup_one(usr: &Path, say: &mut dyn FnMut(&str)) -> Result<SwiftLldb> {
    let lib = liblldb(usr).context("no liblldb")?;
    let ver = python_needed(&lib);
    say(&format!("== swift lldb: {} (liblldb needs {})", usr.join("bin/lldb").display(), ver.as_deref().map_or("no Python".into(), |v| format!("libpython{v}"))));
    let mut info = SwiftLldb {
        version: STAMP_VERSION,
        toolchain: usr.to_path_buf(),
        liblldb: file_key(&lib)?,
        python_home: None,
        ld_library_path: vec![],
        resource_dir: None,
        lldb: usr.join("bin/lldb"),
        lldb_dap: Some(usr.join("bin/lldb-dap")).filter(|p| p.is_file()),
        lldb_version: String::new(),
    };
    // liblldb needs libswiftCore (its RUNPATH points into the view, whose lib/swift is the Darwin dir)
    let swift_libs = [usr.join("lib/swift/linux"), usr.join("lib/swift/host/compiler")];
    // what the host lacks of the libraries it was built against (libxml2.so.2 beside libxml2 2.14+): from Ubuntu 24.04's
    // packages; a library a package brings may need another (libxml2.so.2: ICU 74), hence a few rounds
    for _ in 0..3 {
        let missing = missing_libs(&usr.join("bin/lldb"), &[info.ld_library_path.as_slice(), swift_libs.as_slice()].concat());
        match install_compat(&missing, say)? {
            Some(d) if !info.ld_library_path.contains(&d) => info.ld_library_path.push(d),
            Some(_) => {}
            None => break,
        }
    }
    if let Some(ver) = &ver {
        let mut c = Command::new(usr.join("bin/lldb"));
        c.arg("--version");
        SwiftLldb::apply_env(Some(&SwiftLldb { python_home: None, ..info.clone() }), &mut c);
        if !runs(c).0 {
            let py = install_python(ver, say)?;
            info.ld_library_path.insert(0, py.join("lib"));
            info.python_home = Some(py);
        }
    }
    match darwin_resource_dir() {
        Some(res) => {
            let view = make_shadow(usr, &lib, &res, say)?;
            info.lldb = view.join("bin/lldb");
            info.lldb_dap = Some(view.join("bin/lldb-dap")).filter(|p| p.is_file());
            info.resource_dir = Some(res);
        }
        None => say("   no Darwin Swift resource dir (the SDK bundle of `x86sim dev setup`): frame variable works, po / expression of Swift values do not"),
    }
    info.ld_library_path.extend(swift_libs);
    let mut c = Command::new(&info.lldb);
    c.arg("--version");
    SwiftLldb::apply_env(Some(&info), &mut c);
    let (ok, out, errs) = runs(c);
    if !(ok && out.contains("Swift")) {
        // name what the loader does not find (a library this host lacks that no pinned package brings)
        let missing = missing_libs(&info.lldb, &info.ld_library_path);
        ensure!(
            missing.is_empty(),
            "lldb does not start: this system lacks {} (install the package that has it){}",
            missing.join(", "),
            if errs.is_empty() { String::new() } else { format!(": {errs}") }
        );
        bail!("lldb does not start: {errs}");
    }
    info.lldb_version = out.split_whitespace().collect::<Vec<_>>().join(" ");
    std::fs::create_dir_all(base())?;
    std::fs::write(base().join("stamp.json"), serde_json::to_string_pretty(&info)?)?;
    say(&format!("Swift lldb ready: {} ({})", info.lldb.display(), info.lldb_version));
    Ok(info)
}

/// The set-up Swift lldb if it is still valid
pub fn load() -> Option<SwiftLldb> {
    let info: SwiftLldb = serde_json::from_slice(&std::fs::read(base().join("stamp.json")).ok()?).ok()?;
    let valid = info.version == STAMP_VERSION
        && file_key(&info.liblldb.0).ok().as_ref() == Some(&info.liblldb)
        && info.lldb.is_file()
        && info.python_home.as_ref().is_none_or(|p| p.is_dir())
        // the libraries from Ubuntu's packages, when it uses them
        && (!info.ld_library_path.contains(&base().join("lib")) || base().join("lib").is_dir())
        // the SDK bundle arrived (or went) since: set up again
        && info.resource_dir.as_ref().map_or(darwin_resource_dir().is_none(), |d| d.is_dir())
        // a preferred toolchain appeared (x86sim dev setup swift)
        && toolchains().first().is_none_or(|t| *t == info.toolchain);
    valid.then_some(info)
}

/// load() or setup(); None (the reason said) without a Swift lldb
pub fn ensure(say: &mut dyn FnMut(&str)) -> Option<SwiftLldb> {
    load().or_else(|| setup(say).map_err(|e| say(&format!("Swift lldb unavailable: {e:#}"))).ok())
}

/// (state ok / missing / warn, detail, fix) for `x86sim dev status`
pub fn status() -> (&'static str, String, &'static str) {
    if let Some(i) = load() {
        let po = if i.resource_dir.is_some() { "" } else { "; no Darwin resource dir: po / expression of Swift values do not work" };
        return ("ok", format!("{}{po}", i.lldb_version), "");
    }
    match toolchains().first() {
        None => ("missing", "no Swift toolchain with lldb (x86sim dev setup swift)".into(), "x86sim dev setup swift"),
        Some(t) => ("warn", format!("{}/bin/lldb not set up yet (done on the first x86sim debug)", t.display()), "x86sim dev setup lldb"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn needed_of_an_elf() {
        // this test binary: an ELF64 that links libc
        let me = std::env::current_exe().unwrap();
        assert!(super::elf_needed(&me).unwrap().iter().any(|n| n.starts_with("libc.so")));
        assert_eq!(super::python_needed(&me), None);
    }

    #[test]
    fn ldd_not_found() {
        let out = "\tlinux-vdso.so.1 (0x00007ffd)\n\tlibxml2.so.2 => not found\n\tlibz.so.1 => /usr/lib/libz.so.1 (0x7f)\n\tlibicuuc.so.74 => not found\n";
        assert_eq!(super::not_found(out), vec!["libxml2.so.2", "libicuuc.so.74"]);
    }

    #[test]
    fn deb_members() {
        // an ar archive with a debian-binary and an uncompressed data.tar (odd sizes are padded to even)
        let mut d = b"!<arch>\n".to_vec();
        for (n, body) in [("debian-binary", &b"2.0\n"[..]), ("data.tar", &b"abc"[..])] {
            d.extend(format!("{n:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, body.len()).as_bytes());
            d.extend(body);
            if body.len() % 2 == 1 {
                d.push(b'\n');
            }
        }
        assert_eq!(super::deb_data(&d).unwrap(), b"abc");
        assert!(super::deb_data(b"!<arch>\n").is_err());
        // the pinned packages are named
        let pin = crate::dev::pins::get("lldb_libs");
        for (_, prefix, _) in super::COMPAT {
            assert!(pin.files.keys().any(|f| f.starts_with(prefix)), "{prefix}");
        }
    }
}
