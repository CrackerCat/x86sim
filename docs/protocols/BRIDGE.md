# CoreSimulatorBridge: simctl's device side

With Apple's simulator parts set up, a device runs Apple's own `CoreSimulatorBridge` (from the user's Xcode.xip, core `applesim.rs`: CoreSimulator 1174.21's
`Resources/Platforms/<platform>/usr/libexec/CoreSimulatorBridge`) as its launchd job `com.apple.CoreSimulator.bridge`,
with Apple's plist (`Library/LaunchDaemons/com.apple.CoreSimulator.bridge.plist`: KeepAlive, MachServices
`com.apple.CoreSimulator.host_support`, `.accessibility`, `.SimPasteboardInterface`, `.darwin_notification_bridge`,
`.CoreSimulatorBridge.lifecycle_support`, notifyd launch events). `x86sim ctl mksimdevice` (core mksimdevice.rs) writes it with three
changes: the program path climbed out of the runtime root (as x86Sim's own jobs), `DYLD_FRAMEWORK_PATH` to the
platform's `Library/PrivateFrameworks`, because the Bridge links CoreSimulatorUtilities by its Mac path
(`/Library/Developer/PrivateFrameworks/CoreSimulator.framework/.../CoreSimulatorUtilities`), and its stdout and stderr
to the device's log.

## Without the Bridge: x86Sim's own

Each boot picks the device side of the app commands as it picks the SimulatorHID (core `applesim::bridge`, logged as
`app commands: ...`): Apple's Bridge when its parts are set up for the platform (the binary and its plist), else
x86Sim's own code in the same job, `host/openurl/own.m`. `X86SIM_BRIDGE=auto` (default) | `apple` (only Apple's; without
its parts the app commands fail, saying why) | `own` | `0` (Apple's left out, as before: x86Sim's own) forces one. The
boot hands its choice to mksimdevice (sim.env's `X86SIM_BRIDGE_USE`, beside `X86SIM_HID_USE`), which adds the Bridge's
job only for Apple's and tells `com.x86sim.openurl` which to use (its `X86SIM_BRIDGE=apple|own|none`). Setting up Xcode
later switches to Apple's at the next boot, without re-creating the device.

x86Sim's own does what the Bridge does inside a Mac's device, through the same system services, with the Bridge's
entitlements: `launch` through FrontBoard's open-application service with the Bridge's debug options (arguments,
environment, stdout / stderr, wait-for-debugger, a payload URL, in the background), `terminate` through FrontBoard,
then RunningBoard, `install` / `uninstall` through InstallCoordination, `listapps` / `get_app_container` / `appinfo`
from LaunchServices' records, `openurl` through FrontBoard to the app that claims the scheme (http / https: Safari),
`push` through UserNotifications, `ui` appearance / content size / contrast through UIKitServices and
libAccessibility, `keychain reset` with `SecItemDeleteAll`, `location` with `CLSimulationManager`. Its answers have the
Bridge path's shape, so the host side reads both the same way. `openurl` waits for the device's answer either way and
fails (with simctl's "Simulator device failed to open <url>.") when nothing opened the URL. Input does not depend on
the Bridge (protocols/SIMHID.md). Known differences (iOS 27.2): x86Sim's own opens a URL in whatever app claims its
scheme, so `prefs:` opens Settings where Apple's Bridge refuses it (LaunchServices error 115); errors are otherwise the
Bridge's (an unclaimed scheme: LSApplicationWorkspaceErrorDomain 115, a missing app: NSPOSIXErrorDomain 3, a push to an
app without notification permission: UNErrorDomain 2003, a content-available-only push: UNErrorDomain 1401).

## The Bridge's client

On a Mac, CoreSimulatorService is the Bridge's client: `-[SimDevice launchApplicationWithID:options:pid:error:]` and
the other simctl operations call CoreSimulator.framework's `host_support_mig_*` stubs. Here `host/openurl/bridge.m`
(inside the device, the `com.x86sim.openurl` job) is that client for `x86sim ctl simctl` (core `simctl.rs`), `x86sim test` (core `xctest/`),
`x86sim ctl devctl` (core `devctl.rs`, `openurl.rs`) and the launcher; their requests (`launch`, `terminate`, `container`, `listapps`, `push`, `openurl`, `location`, `ui`, `keychain`,
`install` / `uninstall` / URL lines) keep their names and answers, and `{"cmd": "bridge", "routine": R, "strings": [],
"ints": [], "object": {}}` is a raw call.

## The wire (MIG subsystem 1000, reply id = request + 100)

A request: the header (COPY_SEND to `host_support`, MAKE_SEND_ONCE reply port), complex with one OOL descriptor when
it carries an object, NDR (absent when there are no arguments: the bare 0x18-byte header), then the inline arguments
in order (strings 0x800 bytes, zero filled; ints; doubles), then the OOL's count. An object is an NSKeyedArchiver secure
archive (CoreSimulatorUtilities' `sim_securelyArchivedDataWithRootObject:`). A reply: a plain error (RetCode at 0x20,
for the `q` routines its u64 after it) or complex with its OOL archives (an answer, an NSError or nothing), NDR, ints.

| id | routine | in | out |
|---|---|---|---|
| 1000 | keyboard_layout_set_lang | s | |
| 1001 | open_url | s url | o error |
| 1002 | add_photo | s | o |
| 1003 | install_app | s path, o options | o |
| 1004 | install_app_with_info | s, o | o, o |
| 1005 | uninstall_app | s bundle, o options | o |
| 1006 | launch_app | s bundle, o options (arguments, environment, environment_extra, stdout, stderr, wait_for_debugger, terminate_running_process, activate_suspended, binpref) | o error, i pid |
| 1007 / 1008 / 1009 | darwin_notification_post / set_state / get_state | s (q) | (q) |
| 1010 | icloud_sync | | o |
| 1011 | list_apps | | o {bundle: properties}, o |
| 1012 | app_info | s bundle | o properties, o error |
| 1013 | add_video | s | o |
| 1014-1018 | ids_relay_connect / disconnect / unpair / set_active / remove_unpaired | s (o) | o |
| 1019 | terminate_app | s bundle | o error |
| 1020 | add_media | o | o |
| 1021 | boot_status | | o, i |
| 1022 / 1023 | get / set_status_bar_overrides | (o) | o |
| 1024 | set_carplay_state | i | o |
| 1025 / 1026 | get / set_user_interface_style | (o {CurrentStyle: 1 light, 2 dark}) | o |
| 1027 | send_push_notification | o {BundleID, Payload} | o |
| 1028 / 1029 | set / reset_privacy_access | s, s (i) | o |
| 1030 | add_certificate | s, i | o |
| 1031 | reset_keychain | | o |
| 1032 | install_app_data_container | s | o |
| 1033 / 1034 | get / set_increase_contrast_enabled | (o {CurrentMode: 1 off, 2 on}) | o |
| 1035 / 1036 | get / set_content_size_category | (o {CurrentSizeCategory: 1..12}) | o |
| 1037 | keyboard_set_enabled | i, i | o |
| 1038 / 1039 | get / set_ca_debug_option | i (i) | q (get; set answers nothing) |
| 1040 | get_available_location_scenarios | | o [{name, localizedName}] |
| 1041 | clear_location | | o |
| 1042 / 1043 | set_location_scenario / _path | s | o |
| 1044 | set_location_lat_lon | d, d | o |
| 1045 | set_backlight_active | i | o |
| 1046 | set_location_waypoints | o, d, d, d | o |
| 1047 | is_os_feature_enabled | s, s | q |
| 1048 | send_signal | i, i | o |
| 1049 | app_icon | s, o | o, o |
| 1050 | set_dynamic_island_suppressed | i | o |

simctl formats: an operation's NSError prints as "An error was encountered processing the command (domain=, code=):",
"Simulator device failed to <verb> <bundle>.", the failure reason, then the Bridge's error as "Underlying error"; simctl
exits with the code (launch of an unknown app: FBSOpenApplicationServiceErrorDomain 4, exit 4; terminate of a stopped
one: NSPOSIXErrorDomain 3 "found nothing to terminate", exit 3). `location list` is a table of the scenarios'
localized names and `run` takes those names (unknown: "Could not find scenario 'X'", exit 1), silently.

Still x86Sim's own code inside the device (not yet on the Bridge): privacy (simctl maps its service names to TCC
services on the host side), status bar overrides (the Bridge takes CSBStatusBarOverrides' serialized data), pasteboard
(the Bridge's SimPasteboardInterface is another service), add media, the pairing relay (`host/pairsimhost`), spawn and
the other x86Sim-only requests.

Open (visionOS): FrontBoard's terminate completion never reaches the Bridge here and the Bridge stays blocked in its
terminate handler (every later request hangs), so a visionOS terminate goes to RunningBoard directly (bridge.m) for now.
