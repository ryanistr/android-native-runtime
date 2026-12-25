# App-window routing: Play Store stays embedded, launched apps open in their own window

Date: 2026-12-24
Status: Implemented and live-verified (nested KWin, 2026-12-25). Uncommitted working-tree change.

## Implemented outcome (2026-12-25)

- **Foreground event:** root-uid `org.anr.ForegroundObserver` (`crates/graphics-bridge/display/ForegroundObserver.java`, in `display.jar`) uses an `ITaskStackListener` binder callback (change-only, no polling) to emit `ANR_FG=<pkg> task=<taskId>` for the vending display; system-uid `DisplayHost` stays the VirtualDisplay owner and keeps the 1s poll fallback for unrooted profiles.
- **Routing:** `session.rs` `route_vending_foreground` receives the event on the vending session, calls `adopt_window_session` (`Launch::Adopt`), and runs `cmd activity display move-stack <rootTaskId> <newDisplayId>`; it then calls `spawn_presenter` for `anr-window`. Already-active packages move the new task to their existing display. The task is reparented without relaunching the process/game state.
- **Pin gate:** supervisor writes an `op=5` packet to the vending helper's stdin when a foreign package is top; `DisplayHost` drops foreign frames so the embedded Play Store panel stays on its last Play Store frame until the task moves and vending is top again.
- **Window presenter:** `start_display_for_window` requests CPU frames (`cpu: true` → `ANR_FORCE_CPU=1`) because `anr-window` is SDL/CPU only; embedded launcher displays keep dmabuf. `spawn_presenter` forwards `PRESENTER_ENV_ALLOW`.
- **Cleanup:** helpers/observers run in their own process group and are killed as a group (`kill_process_group`), avoiding orphaned `nsenter` children.
- **Verified:** real launcher Play Store tab → search → Honkai: Star Rail Installed page → click Play: task 106 moved display 4 → display 5, `anr-window` PID 2063484 showed its own `com.HoYoverse.hkrpgoversea` toplevel, reached HoYoverse login; Play Store task 105 stayed visible/rendered on display 4 (`display[route]: adopted package=com.HoYoverse.hkrpgoversea task=106 display=5 session=4`). Closing the window ended session 4 and left Play Store session 3 alive. Full workspace gate passed (211 passed / 0 failed; `runtime-core --lib` 42 passed after the process-group fix). Remaining limit: `anr-window` has no dmabuf/EGL import yet; unrooted profiles use the 1s poll fallback and no root observer.

## Desired flow (operator requirement)

Play Store is a permanent surface embedded in the ANR launcher panel. The user downloads and installs an app/game, then clicks **Open/Play**. The embedded panel must **stay on Play Store** (it is part of the launcher chrome). The newly launched app must instead appear instantly in its **own native Wayland compositor toplevel**, exactly like launching an installed app from the ANR launcher's main app menu — installed Android apps behave like native Linux windows. No takeover, no black handoff in the embedded panel, no duplicate windowing/frame/input stack.

## Current architecture (verified)

- Embedded panel: launcher `playstore.rs` `EmbeddedPlay` opens one guest VirtualDisplay for `com.android.vending` via `display.start`; `runtime-core` `start_request` (`crates/runtime-core/src/guest/session.rs:94`) spawns the guest `DisplayHost` helper, `launch_activity` (`session.rs:302`, `am start -W --user 0 --display "$d" --windowingMode 1 …`) starts the package, and `frame_pump`/`presenter_thread` (`session.rs:359,400,491`) relay frames + input over the display socket to the launcher. dmabuf/CPU + input all work here (live-verified with HSR/Play Store, 0 EGL errors).
- External per-app window: `display::spawn_presenter` (`crates/runtime-core/src/guest/display.rs:253`) locates `anr-window` (`ANR_WINDOW_BIN`, else sibling `target/release/anr-window`; `presenter_path` `display.rs:238`) and spawns `anr-window <package> <display.sock>` with stdin null, stdout null, stderr appended to `runtime/display.log`, `process_group(0)`. `anr-window` (`crates/anr-window/src/main.rs` → `crates/graphics-bridge/display/window.c:88 anr_window_main`) connects to the socket, forces `SDL_HINT_VIDEO_DRIVER=wayland` (`window.c:96`), creates an 800x600 resizable toplevel + streaming texture, reads the same 16-byte header + CPU payload protocol, and injects mouse/key input back over the socket. This is the intended "native Linux app window" presenter and already matches the main-menu app-launch model.

## Root causes of the observed wrong behavior

1. **External window presenter fails to init — missing graphical env in the spawned child.**
   `spawn_presenter` (`display.rs:266-271`) inherits the long-lived supervisor's environment. The supervised runtime (`anr runtime supervise …`) is started headless-ish from a host shell with `XDG_RUNTIME_DIR=/run/user/1000` but **without `WAYLAND_DISPLAY`** (verified in `/proc/<supervisor>/environ`: no `WAYLAND_DISPLAY`). `anr-window` then cannot connect to a Wayland compositor: `SDL_Init(SDL_INIT_VIDEO)` or `SDL_CreateWindowAndRenderer` fails and the process exits at `window.c:212-213` printing `display stream or renderer failed: ` with an empty `SDL_GetError()`. `runtime/display.log` shows the matching `launch <pkg> session=N` + `display stream or renderer failed` lines (keyattestation/mpv `anr app launch` tests). The fix is to broker the launcher's graphical session coordinates to the GUI child, not to run a second compositor or embed SDL in egui.

2. **Play-Store-initiated launches hijack the embedded VirtualDisplay.**
   Clicking Install/Open/Play *inside* Play Store is an in-guest `startActivity` from `com.android.vending`. Android starts the new activity on the caller's display (the vending VirtualDisplay id). It never crosses the host `app.launch` / `display.start` / `spawn_presenter` path, so no dedicated display or `anr-window` is created. `DisplayHost` keeps capturing that surface; the supervisor logs `display[N] closed package=com.android.vending display=M frames=…` as the foreground package changes, and the launcher panel follows the surface through the black transition into the game. The embedded session is package-scoped to vending but the display content is not pinned to it.

## Target design (optimal, event-driven, zero added per-frame overhead)

Reuse the existing VirtualDisplay + display-socket + `anr-window` + dmabuf/CPU/input relay. Add only control-plane routing; the data plane is unchanged.

1. **Graphical-env broker (host).** The launcher already runs in the graphical session and knows `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `DISPLAY`, `XAUTHORITY`. Send these in the `display.start`/app-launch request (or a small `presenter.env` companion) over the existing Unix-socket JSON-RPC. `start_request` stores them in `Shared`; `spawn_presenter` applies them to the `anr-window` `Command` via `Command::env` (only the four allow-listed vars). The headless supervisor stays headless; every GUI child targets the same compositor the launcher is on. No polling, no new frame path.

2. **Foreground-package signal (guest, event-driven).** Give `DisplayHost`/the guest root runtime a lightweight package-change event over the existing display control channel — prefer a privileged `AccessibilityService`/`TYPE_WINDOW_STATE_CHANGED` (or, if already available, the root/anr-modules activity-task callback) that reports the foreground package only on change. No polling loop. The vending display reports `com.android.vending` → `<other>` transitions to the supervisor.

3. **Supervisor routing policy (host), single owner of launch decisions.** On a non-vending foreground transition on the embedded vending display:
   - Keep the embedded vending display alive and pinned to Play Store: if vending was backgrounded/its stack moved, relaunch/bring `com.android.vending` back on the persistent embedded display (`launch_activity` on the same vending display id) so the launcher panel never leaves Play Store.
   - Start a dedicated per-app display for the new package with the existing `display.start` + `launch_activity` on a **new** display id (`--windowingMode 1`), and hand its session to `spawn_presenter` so `anr-window <pkg> <socket>` pops one independent Wayland toplevel. Reuse `display.start`/`launch_activity`/`spawn_presenter` unchanged — no new frame, input, or windowing implementation.
   - Game/app display sockets are consumed only by `anr-window`; the embedded launcher never consumes them.

4. **Launcher pinning (embedded panel).** `EmbeddedPlay` (`crates/launcher/src/playstore.rs`) is bound to the vending session. On vending display close/EOF it must not follow a new package or settle on a black frame; it requests/reconnects the persistent vending embedded display (Play Store always). Launched app windows are separate toplevels and do not mutate the embedded view.

This yields: Play Store = permanent launcher chrome; every installed app/game = its own native-resizable Wayland window; one capture/relay/input stack (no egui viewport duplication, no SDL-in-launcher), dmabuf zero-copy where available with the existing CPU fallback.

## Ordered implementation increments (each buildable + testable)

1. **Presenter env broker + window proof.** Allow-list and thread `WAYLAND_DISPLAY/XDG_RUNTIME_DIR/DISPLAY/XAUTHORITY` from launcher request → `Shared` → `spawn_presenter` `Command::env`. Build `anr-window` + `anr-cli`/`runtime-core`. Verify in the isolated nested KWin (`kwin_wayland --virtual --socket anr-kwin`, private `XDG_RUNTIME_DIR`): run the existing `anr app launch io.github.vvb2060.keyattestation` with the brokered env and capture a separate toplevel via `spectacle`; expect `anr-window` to log `<pkg> display=… frame=…` and no `display stream or renderer failed`. Host unit tests for env allow-list/override.
2. **Guest foreground-package event.** Add the event-only package callback + control-channel message; rebuild `display.jar` (`crates/graphics-bridge/display/build.sh`, `ANDROID_HOME=/opt/android-sdk ANDROID_NDK_HOME=…/android-ndk-r27c`); supervisor restart stages the jar (no RomTools image rebuild for jar-only changes; `libanrfd.so` unchanged). Test: Play Store → Open reports vending→game once, no spam.
3. **Supervisor routing + vending pin + per-app window spawn.** Implement the policy above using `display.start`/`launch_activity`/`spawn_presenter`; ensure vending is relaunched/pinned and the game gets a new display + `anr-window`. Extend `runtime-core` display/session tests (routing decision, vending pin, presenter env, no embedded socket takeover).
4. **Launcher embedded pinning.** `playstore.rs`: keep `EmbeddedPlay` on vending across display close/package change; never black/follow; request vending reconnect. Launcher tests + nested KWin end-to-end: Play Store → Installed → Play/Open → separate game window pops while Play Store remains embedded and interactive.
5. **Full gate + evidence.** `cargo check --locked --offline --workspace --all-targets`, `cargo test --locked --offline --workspace --no-fail-fast`, launcher smoke `--smoke-test --verify-views`; nested screenshots/logs for both the persistent Play panel and the popped app window. Update `docs/READINESS.md` + `.operator/specs/dmabuf-display.md` / module specs with observed evidence.

## Constraints

- No GPL-3.0 code (Magisk/KernelSU/APatch/waydroid_script); clean-room only. Guest root uid maps to unprivileged host uid via userns; untrusted module scripts never run on host. No APK re-signing. No external device/emulator/Waydroid; nested KWin + fakeinput is the safe isolated test route (never hijack the shared live `wayland-1` desktop).
- RomTools image output only to `/mnt/project/RomTools/output`; mind disk (`/mnt/project` ~94%, ~15 G free). Jar-only guest changes are host-staged and do not require an image repack; `libanrfd.so`/system changes do.
- All work stays uncommitted until the operator explicitly asks to commit; no AI/agent commit trailers.
