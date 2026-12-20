# ADR 0006 — Own the local Android execution environment

Accepted. Supersedes the external provider and milestone ordering of ADR 0005. ADRs 0001–0004 remain background for the host stack, container security and overlays.

ANR owns provisioning, lifecycle, package operations and rendering on the Linux PC. One unrooted instance shares Android services across ordinary profiles. Each account profile maps to a separate Android user. Preserve app UIDs, permissions and private storage. Keep credential entry in official Android activities. Isolate rooted development because overlays affect every user. Selecting another profile must not restart SystemUI.

Reuse AOSP framework services, Binder and appropriate Waydroid components after license and isolation review. Pin revisions and retain upstream notices and corresponding source obligations. An independent Waydroid or emulator is only a comparison baseline. Reject external execution fallback. Any future debug transport must authenticate the ANR-owned instance and default to disabled. Never discover other devices.

Stage immutable system and vendor generations. Check their hashes before activation and keep the last good generation through boot health checks. Operator-supplied hashes establish content identity only. Release provisioning also needs a signed catalog, compatibility metadata and revocation. Keep restricted binaries out of Git.

Retire the external launcher and simulated ADB acceptance. Legacy serials cannot authorize local access. Preserve inventories and saves. Separate host policy RPC from Android startup. Require Android init, live framework probes and verified local processes. Select the dynamic ARM64 backend using real JNI workloads. The arithmetic leaf experiment only tests the compiler.

See the [audit](../EXECUTION_AUDIT.md) and [roadmap](../ROADMAP.md).
