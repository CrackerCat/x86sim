"""x86Sim's own SimulatorHID (host/simhid) against Apple's, offline: the same Indigo messages into both, compared at their
boundary with IOKit (the services they add with every property, the IOHIDEvents they dispatch with every field, what
they leave to the event system's client, GraphicsServices' keyboard calls). No phone: simhidcmp (a guest program) loads a
SimulatorHID.framework in a process of its own under Darling (tests/arm64/run.sh, the iOS runtime).

The messages: tests/indigo/goldens.txt (SimulatorKit's own bytes, from a Mac) after the touchscreen host/indigohid
creates, then cases.c's (every button code, the service operations, the fields and types the goldens do not reach).
Apple's answers are in apple-<platform>.txt, recorded from Apple's SimulatorHID of Xcode 27.2 (CoreSimulator 1174.21);
the tvOS, watchOS and visionOS frameworks run in the iOS runtime with their Mach-O platform set to iOS simulator (a
scratch copy), the same for ours. compare.py says what may differ (Apple's asserts end backboardd; ours logs).
test_malformed_*: ours alone, with cases.c's malformed messages (parents naming themselves or later payloads, a hand
data length past the payload, short payloads, removes of the built-in touchscreen and of fixed services) and a damaged
dynamic services file, freed memory scribbled over (MallocScribble): it must take every message and input must still
work after each.

    python3 tests/simhid/test_simhid.py                 ours vs the recorded answers (host/simhid/arm64*/ built)
    python3 tests/simhid/test_simhid.py --refresh       record Apple's again (needs its parts: x86sim dev setup sdk --xip)
Env: X86SIM_PREFIX (Darling), A64_RUNTIME (the iOS runtime's RuntimeRoot), X86SIM_SCRATCH (work files)."""
import os, plistlib, shutil, struct, subprocess, sys, tempfile, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import compare  # noqa: E402

PLATFORMS = {"ios": ("iphoneos", "arm64", "iPhone17,1"), "tvos": ("appletvos", "arm64-tvos", "AppleTV14,1"),
             "watchos": ("watchos", "arm64-watchos", "Watch7,5"), "xros": ("xros", "arm64-xros", "RealityDevice14,1")}
SCRATCH = os.environ.get("X86SIM_SCRATCH") or os.path.expanduser("~/scratch/x86sim")
APPLESIM = os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "x86sim/applesim/Platforms")


def as_ios(src, dst):
    """A copy of a Mach-O whose LC_BUILD_VERSION says iOS simulator (the iOS runtime's dyld takes only its own)"""
    with open(src, "rb") as f:
        b = bytearray(f.read())
    off = 32
    for _ in range(struct.unpack_from("<I", b, 16)[0]):
        cmd, size = struct.unpack_from("<II", b, off)
        if cmd == 0x32:
            struct.pack_into("<II", b, off + 8, 7, 17 << 16)
        off += size
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    with open(dst, "wb") as f:
        f.write(b)
    shutil.copy(os.path.join(os.path.dirname(src), "Info.plist"), os.path.dirname(dst))
    return dst


class Rig:
    def __init__(self):
        os.makedirs(SCRATCH, exist_ok=True)
        self.dir = tempfile.mkdtemp(prefix="simhid-", dir=SCRATCH)
        self.env = dict(os.environ, TMPDIR=self.dir, A64_DPREFIX=os.environ.get("A64_DPREFIX") or os.path.join(SCRATCH, "simhid-prefix"))
        home = os.path.join(SCRATCH, "a64home")
        os.makedirs(os.path.join(home, "var/run"), exist_ok=True)
        self.dyn = os.path.join(home, "var/run/SimHIDDynamicServices.plist")
        sh = ". build/linux-env.sh && $SIMCC_ARM64 -fno-objc-arc -O1 -Wall -framework Foundation -framework IOKit -o %s tests/simhid/simhidcmp.m" % os.path.join(self.dir, "simhidcmp")
        subprocess.run(["bash", "-c", sh], cwd=ROOT, env=dict(self.env, X86SIM_ROOT=ROOT), check=True)
        cc = os.environ.get("CC") or shutil.which("cc") or "gcc"
        subprocess.run([cc, "-O1", "-Wall", "-Werror", "-o", os.path.join(self.dir, "cases"), os.path.join(HERE, "cases.c"), "-lm"], check=True)

    def cases(self, plat, malformed=False):
        p = os.path.join(self.dir, "cases-%s%s.txt" % (plat, "-bad" if malformed else ""))
        if malformed:
            with open(p, "w") as f:
                f.write(subprocess.run([os.path.join(self.dir, "cases"), plat, "--malformed"], capture_output=True, text=True, check=True).stdout)
            return p
        with open(p, "w") as f:
            if plat != "tvos":   # host/indigohid makes no touchscreen on an Apple TV
                f.write("create-digitizers\n")
            with open(os.path.join(ROOT, "tests/indigo/goldens.txt")) as g:
                f.write(g.read())
            f.write(subprocess.run([os.path.join(self.dir, "cases"), plat], capture_output=True, text=True, check=True).stdout)
        return p

    def run(self, plat, framework, malformed=False, services=None):
        """simhidcmp's output for this framework binary (malformed: the malformed cases, freed memory scribbled over;
        services: the dynamic services file it finds, as a dict)"""
        if os.path.exists(self.dyn):
            os.unlink(self.dyn)   # the dynamic services of the run before
        if services is not None:
            with open(self.dyn, "wb") as f:
                plistlib.dump(services, f)
        fw = framework if plat == "ios" else as_ios(framework, os.path.join(self.dir, plat, "SimulatorHID.framework/SimulatorHID"))
        for attempt in range(2):
            r = subprocess.run([os.path.join(ROOT, "tests/arm64/run.sh"), os.path.join(self.dir, "simhidcmp"),
                                "SIMULATOR_MODEL_IDENTIFIER=" + PLATFORMS[plat][2], "SIMULATOR_BOOT_TIME=1000"]
                               + (["MallocScribble=1"] if malformed else [])
                               + ["/Volumes/SystemRoot" + fw, "/Volumes/SystemRoot" + self.cases(plat, malformed)],
                               capture_output=True, text=True, env=dict(self.env, TIMEOUT="900"))
            # a run killed from outside (Darling's container of the run before going away as this one starts): again
            if r.returncode >= 0 or attempt:
                break
        self.stderr = r.stderr
        if r.returncode or "== end" not in r.stdout:
            raise RuntimeError("simhidcmp %s: exit %d\n%s" % (fw, r.returncode, r.stderr[-3000:]))
        return r.stdout

    def close(self):
        shutil.rmtree(self.dir, ignore_errors=True)


def recorded(text):
    """the lines compare.py reads (no NSArray dumps of assertions)"""
    keep = ("== ", "add ", "remove ", "terminate ", "event ", "client ", "assert ", "gskb ", "registered ", "notify-register ")
    return "".join(l + "\n" for l in text.splitlines() if l.startswith(keep))


class OwnMatchesApple(unittest.TestCase):
    rig = None

    @classmethod
    def setUpClass(cls):
        darling = os.path.join(os.environ.get("X86SIM_PREFIX") or os.path.join(ROOT, "darling-prefix"), "bin/darling")
        if not os.path.exists(darling):
            raise unittest.SkipTest("no Darling (%s)" % darling)
        cls.rig = Rig()

    @classmethod
    def tearDownClass(cls):
        if cls.rig:
            cls.rig.close()

    def check(self, plat):
        own = os.path.join(ROOT, "host/simhid", PLATFORMS[plat][1], "SimulatorHID.framework/SimulatorHID")
        if not os.path.exists(own):
            self.skipTest("not built: " + own)
        apple = os.path.join(HERE, "apple-%s.txt" % plat)
        ours = os.path.join(self.rig.dir, "ours-%s.txt" % plat)
        with open(ours, "w") as f:
            f.write(recorded(self.rig.run(plat, own)))
        order, bad = compare.compare(apple, ours)
        self.assertGreater(len(order), 100)
        self.assertEqual(bad, [], "\n".join(bad))

    def malformed(self, plat):
        """malformed messages and a damaged services file: ours goes on, and input still works after them"""
        own = os.path.join(ROOT, "host/simhid", PLATFORMS[plat][1], "SimulatorHID.framework/SimulatorHID")
        if not os.path.exists(own):
            self.skipTest("not built: " + own)
        out = self.rig.run(plat, own, malformed=True, services=DAMAGED)
        self.assertNotIn("== hung", out, "stopped taking messages")
        _, c = compare.cases_text(recorded(out))
        self.assertIn("== end", out)
        start = "\n".join(c["(start)"])
        self.assertIn("registered", start)
        # the good entry of the damaged file is restored, the bad ones left out (no keyboard replaced by a mouse)
        self.assertIn("add d/4@x86Sim-display-7", start)
        self.assertEqual(start.count("add 1/2"), 0, start)
        self.assertTrue(any(l.startswith("event 1/6") for l in c["key_after_removes"]), c["key_after_removes"])
        if plat != "tvos":
            for k in ("bad_self_parent", "bad_forward_parent", "bad_parent_out_of_range"):
                self.assertTrue(any(l.startswith("event d/4@x86Sim-main-display") for l in c[k]), (k, c[k]))
            self.assertEqual([l for l in c["touch_after_remove"] if l.startswith(("event", "client"))], [])
            # and it reached no service: 0x32 went with the removed touchscreen (which is freed by then)
            self.assertNotIn("event for the disconnected", self.rig.stderr)
            self.assertTrue(any(l.startswith("event d/4@x86Sim-main-display") for l in c["touch_after_recreate"]))
        want = "event ff00/10" if plat == "tvos" else "event ff00/71"   # tvOS: type 1 is the remote's motion
        self.assertTrue(any(l.startswith(want) for l in c["bad_hand_length"]), c["bad_hand_length"])

    def test_malformed_ios(self): self.malformed("ios")
    def test_malformed_tvos(self): self.malformed("tvos")
    def test_malformed_watchos(self): self.malformed("watchos")
    def test_malformed_xros(self): self.malformed("xros")

    def test_ios(self): self.check("ios")
    def test_tvos(self): self.check("tvos")
    def test_watchos(self): self.check("watchos")
    def test_xros(self): self.check("xros")


# a damaged $HOME/var/run/SimHIDDynamicServices.plist of this boot: one good entry among bad ones
DAMAGED = {"SIMULATOR_BOOT_TIME": "1000", "dynamicServices": {
    "1": "not a dictionary", "2": {"type": "3"}, "3": {"type": 3, "properties": "not a dictionary"},
    "1073741826": {"type": 3, "properties": {"isBuiltIn": True}}, "1073741828": {"type": 3, "properties": {"displayUID": 5}},
    "100": {"type": 1, "properties": {}}, "54": {"type": [1]}, "1073741830": {"type": 9},
    "1073741831": {"type": 3, "properties": {"displayUID": "x86Sim-display-7", "isBuiltIn": False}}}}


def refresh():
    rig = Rig()
    try:
        for plat, (name, _, _) in PLATFORMS.items():
            fw = os.path.join(APPLESIM, name, "Library/Frameworks/SimulatorHID.framework/SimulatorHID")
            with open(os.path.join(HERE, "apple-%s.txt" % plat), "w") as f:
                f.write(recorded(rig.run(plat, fw)))
            print("apple-%s.txt from %s" % (plat, fw))
    finally:
        rig.close()


if __name__ == "__main__":
    if "--refresh" in sys.argv:
        refresh()
    else:
        unittest.main()
