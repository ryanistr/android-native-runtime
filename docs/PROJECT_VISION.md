# Project vision

Build a game-independent Linux x86-64 desktop runtime for unmodified Android software, prioritizing ARM64 games and integrated GPUs. Honkai: Star Rail is a research target. There is no verified HSR compatibility result.

Each isolated profile should reuse one headless Android userspace across independent applications. Android owns framework services, package identity, data, permissions and supported authentication. Rust manages the host lifecycle, desktop integration and observations. Preserve official delivery and allow licensed external Google services. Keep optional guest root and module state separate from the default profile. Do not modify games, bypass integrity controls or weaken host confinement.

Success means supported apps can install, run concurrently with accelerated graphics, retain saves, update through official channels without manual porting, and recover safely. Lower overhead than Proton is a hypothesis. See [architecture](ARCHITECTURE.md), [roadmap](ROADMAP.md) and [current evidence](READINESS.md).
