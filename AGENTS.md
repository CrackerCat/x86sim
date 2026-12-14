# Rules for agents working in this repository

## Everything builds on Linux

- x86Sim is built on Linux. Every binary, library, test app and resource must build here with the Linux toolchain
  (build/linux-env.sh: clang, ld64.lld, swiftc and the SDKs in sdks/). Nothing in the product, the release or the
  setup may depend on copying files or build output from a Mac.
- The Mac ($X86SIM_MAC) is for comparison testing and validation: running the same app, check or input on Apple's
  simulator to see what Apple does (tests/apps/sdkcov/ref-mac.sh), and validating x86Sim's results against it. It
  is not a build machine and not a source of files for the product. If something really cannot be built here, say
  so in the change, explain why, and find the Linux path before adding a Mac dependency.
- What is not built here and why (docs/LINUX-BUILD.md has the full audit):
  - Apple's own pieces are downloaded on Linux, never copied from a Mac: runtimes (`x86sim runtime fetch`) and the Metal
    toolchain (`x86sim dev setup metal`) without an Apple ID; XCTest's frameworks and the device SDK come from
    Xcode.xip (a free Apple ID), unpacked on Linux by `x86sim dev setup sdk --xip`. Apple publishes no XCTest without one.
  - The FoundationModels relay (`X86SIM_FM_RELAY`, off by default) is a runtime service, not a build: Apple's on-device
    model runs only on a Mac with Apple Intelligence, so the relay forwards the guest's requests there.
  - `tests/apps/XCTestDemo/build.sh` runs `xcodebuild` on the Mac on purpose: the fixture checks that bundles made by
    Xcode itself run in `x86sim test` (comparison). Linux-built tests are covered by `x86sim test --spm`.
  - Fixtures only an Apple framework can write are made by guest programs built here and run on a phone (sdkcov's
    `res/*.mov` / `res/sdkcovGK.sks`: `tests/apps/sdkcov/res/sdkcovRes.sh`).
  - Simulator device types (`cli/lib/devicetype*.json`) come from Xcode.xip too (its XcodeSystemResources.pkg), read
    on Linux by core `devicetypes.rs` (`x86sim ctl xip devicetypes`); which ones a runtime takes comes from the runtime's profile.
  - The iPhone Duo's 3D model (Xcode DeviceHub's `V68.usdz`, Apple's) is never committed or shipped: each user's own
    Xcode.xip gives it (core `devicemodel.rs`, run by `account download-xcode` / `dev setup sdk
    --xip`) into ~/.local/share/x86sim/devicemodels; without it the launcher and web page show the Duo flat.
  - What the phones run of CoreSimulator's own in-device parts (SimulatorHID, CoreSimulatorBridge, ...) is Apple's, from
    each user's Xcode.xip (core `applesim.rs`, run by `account download-xcode` / `dev setup sdk --xip`,
    into ~/.local/share/x86sim/applesim), never committed; x86Sim's code only talks to them (`host/indigohid`). Without
    it a phone falls back to x86Sim's own SimulatorHID (`host/simhid`, built here), chosen at each boot (core
    `applesim::hid`, `X86SIM_HID=auto|apple|own|0`), and simctl's app commands to x86Sim's own in-device code
    (`host/openurl/own.m`) in place of Apple's CoreSimulatorBridge (`applesim::bridge`, `X86SIM_BRIDGE=auto|apple|own|0`).

## Stopping processes

- Kill by PID, never by pattern. Keep the PID of what you start (`$!`, a pidfile, the `pid` a tool returns) and
  `kill <pid>`. Never `pkill -f`/`killall`: a pattern also matches your own shell's command line (which contains the
  pattern) and kills it, and it can hit the user's processes (another phone, a running build).
- To stop a phone, use its own stop (`x86sim` / the MCP `sim_stop phone=<name>`), not a signal to Darling processes.

## Temporary files

- Don't put your work files in /tmp. It is RAM (tmpfs), and what you leave there stays in memory or swap until
  reboot. Use a directory of your own under ~/scratch (one per task, e.g. ~/scratch/<task>) for downloads, logs,
  rigs, browser profiles and build output.
- Point tools that write to the temp dir at it too: `export TMPDIR=~/scratch/<task>/tmp` before headless Chrome,
  cargo/skia builds, AppImage runs, test harnesses and the like. Each of these leaves 100+ MB per run in /tmp otherwise.
- Use /tmp only with a real reason (a socket path that must be short, something small that has to be in RAM),
  and remove it as soon as you're done.
- Clean up after yourself: delete your ~/scratch directory and anything you made in /tmp when the task ends,
  including after a failed or abandoned run. Delete only what you created; never clear other people's files in /tmp.

## The hub's web UI

- Any change to tools/launcher/web (the hub page) follows .claude/skills/hub-ui/SKILL.md: accessible to people and
  AI agents (WCAG 2.2 AA, checked by tests/hub-web/a11y.mjs), Tailwind defaults, strict CSP, conventional Dioxus.

## Credit AI agents

- Every commit made with an AI agent's help ends its message with a `Co-Authored-By:` trailer naming the agent and
  model actually used, e.g. `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. One trailer per agent that
  wrote part of it; a commit no agent touched has none.
- Every pull request made with an AI agent's help says so at the end of its description, naming the agent (e.g.
  "🤖 Generated with [Claude Code](https://claude.com/claude-code)").
- This applies to contributors' pull requests too. One whose commits or description lack the credit is labelled
  `waiting: author` and not merged until the commits are amended (`git commit --amend` / `git rebase -i`, adding the
  trailer), force-pushed and the description updated. Reviewing it can go ahead meanwhile.
