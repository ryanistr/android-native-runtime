# Performance validation protocol

The existing `anr bench` command measures synthetic translation work. It has no game frame trace. There is no measured performance advantage over Proton.

Use a Ryzen 7 PRO 4750U with Vega 7 as the first reference and repeat on other machines. Compare native Windows, Windows via Proton, stock Waydroid with a documented legal ARM bridge, and this runtime. Record OS, kernel, Mesa or Windows driver, power mode, temperatures, game and asset revisions, guest build, translator, enabled services, active profile and cache state.

Choose a repeatable scene and camera path, fix render resolution, graphics settings, frame cap and power budget, and document unavoidable differences in assets and effects. Separate cold start, shader compilation and warm play. Alternate run order and collect at least five independent runs per condition. Record load-to-interaction time and equal-duration frame traces. Report excluded runs and reasons. A blocked workload has no FPS result.

Save raw presentation timestamps, CPU/GPU utilization, RAM and GPU memory, power where measurable, compilation latency, translation time and cache hits/misses. Report average FPS as frames divided by elapsed seconds, frame-time percentiles, and 1% and 0.1% lows as 1000 divided by mean milliseconds of the slowest corresponding frames. Report per-run results, median and spread. Verify the renderer, driver and render node and exclude software fallback from hardware comparisons. Publish only reviewed and redacted evidence in the public project.

For each proposed image removal compare identical workloads against a pinned conventional baseline. Record idle and active cgroup memory.current, memory.peak, CPU usage deltas, boot latency, first frame, second app launch, GPU utilization and frame times. Report regressions alongside savings. No such measurements exist yet.
