#!/usr/bin/env python3
"""x86Sim: Apple's Metal toolchain (the `metal` compiler and `metallib` linker) straight from Apple, no Mac, no Apple ID.

    build/metal-toolchain.py list            the Metal toolchains in Apple's catalogue (the one Xcode reads)
    build/metal-toolchain.py fetch [BUILD]   download BUILD (default: the pinned one): x86sim dev setup metal [BUILD]
    build/metal-toolchain.py path            the installed toolchain dir (exit 1 if none)

Xcode 26+ no longer ships the Metal compiler: `xcodebuild -downloadComponent MetalToolchain` fetches it as a MobileAsset,
exactly like the simulator runtimes (`x86sim runtime`): the catalogue lists it under
otherDownloadables (assetType metalToolchain, downloadMethod mobileAsset), gdmf.apple.com answers the asset query with
an updates.cdn-apple.com URL to an encrypted Apple Archive and its key. Inside: a cryptex disk image holding
Metal.xctoolchain. Only what compiling and linking need is kept (usr/metal/<n>/bin/metal, air-lld = metallib,
lib/clang, lib/metalfe: about 360 MB), the binaries thinned to x86_64: `x86sim tool metal|metallib` (and
build/linux-metal.sh, which runs it) runs them under Darling. Plus build/metal-shim.c built here (two symbols the
toolchain imports that Darling's libSystem / libc++ lack).

The download and install are x86sim's (core dev/setup/metal.rs, `x86sim dev setup metal`, which the AppImage has
too): `fetch` runs it. It installs into $XDG_DATA_HOME/omarchy-apple-dev/metal/metal-<BUILD> (`current` points at
it); `path` also finds an install an older version of this script made in sdks/metal-<BUILD>.
The toolchain is Apple's: never committed, fetched per machine.
"""
import os
import plistlib
import subprocess
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# the download, check and unpack: x86sim dev setup metal, so this needs tools/launcher built (cargo build --release)
X86SIM = os.path.join(ROOT, "tools", "launcher", "target", "release", "x86sim")
INDEX = "https://devimages-cdn.apple.com/downloads/xcode/simulators/index2.dvtdownloadableindex"


def x86sim(*args, **kw):
    if not os.access(X86SIM, os.X_OK):
        sys.exit("metal-toolchain: build the launcher first: cd tools/launcher && cargo build --release")
    return subprocess.run([X86SIM, *args], **kw)


# Xcode 27.2's toolchain (the SDKs and runtimes in use are 27.2)
PINNED = "27B47"


def catalogue():
    with urllib.request.urlopen(INDEX) as r:
        d = plistlib.loads(r.read())
    return [x for x in d.get("otherDownloadables", []) if x.get("assetType") == "metalToolchain"]


def installed():
    """as core dev/setup/metal.rs installed(): $X86SIM_METAL_TOOLCHAIN, the data dir's current (or newest metal-*),
    an older install's sdks/metal-*"""
    has = lambda d: os.path.isfile(os.path.join(d, "bin", "metal"))
    want = os.environ.get("X86SIM_METAL_TOOLCHAIN")
    if want and has(want):
        return want
    data = os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share")
    md = os.path.join(data, "omarchy-apple-dev", "metal")
    if has(os.path.join(md, "current")):
        return os.path.realpath(os.path.join(md, "current"))
    for base in (md, os.path.join(ROOT, "sdks")):
        names = sorted((d for d in os.listdir(base) if d.startswith("metal-")) if os.path.isdir(base) else [], reverse=True)
        for d in ["metal-" + PINNED, "metal-toolchain-" + PINNED] + names:
            if has(os.path.join(base, d)):
                return os.path.join(base, d)
    return None


def main():
    a = sys.argv[1:] or ["list"]
    if a[0] == "list":
        d = installed()
        have = os.path.basename(d) if d else None
        for x in catalogue():
            b = x["assetBuildUpdate"]
            print(f"{b:12} {x['name']}{'  (installed)' if have in ('metal-' + b, 'metal-toolchain-' + b) else ''}")
    elif a[0] == "fetch":
        rc = x86sim("dev", "setup", "metal", a[1] if len(a) > 1 else PINNED).returncode
        if rc == 0:
            print(installed())
        sys.exit(rc)
    elif a[0] == "path":
        d = installed()
        if not d:
            sys.exit(1)
        print(d)
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
