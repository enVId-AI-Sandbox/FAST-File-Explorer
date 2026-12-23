import { beforeEach, describe, expect, it, vi } from "vitest";

describe("crashTrail noisy command filtering", () => {
  beforeEach(() => {
    vi.resetModules();
  });

  it("excludes background polling commands while still tracing real operations", async () => {
    const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
    vi.doMock("@tauri-apps/api/core", () => ({
      invoke: vi.fn((cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, args });
        return Promise.resolve(null);
      }),
    }));

    const { NOISY_COMMANDS, tracedInvoke, flushTrail } = await import("../../../src/util/crashTrail");

    const backgroundPollers = [
      "network_hint_set",
      "network_link",
      "network_status",
      "activity_log",
      "resource_usage",
      "get_data_limits_status",
      "share_list",
      "index_status",
      "prefetch",
      "window_set_background",
    ];
    for (const cmd of backgroundPollers) {
      expect(NOISY_COMMANDS.has(cmd)).toBe(true);
      await tracedInvoke(cmd);
    }

    await tracedInvoke("list_dir", { path: "C:/test" });
    flushTrail();

    const noteCall = calls.find((c) => c.cmd === "crash_note");
    expect(noteCall).toBeDefined();
    const lines = (noteCall?.args?.lines as string[] | undefined) ?? [];
    expect(lines.some((l) => l.includes("-> list_dir"))).toBe(true);
    expect(lines.some((l) => l.includes("<- list_dir"))).toBe(true);
    for (const cmd of backgroundPollers) {
      expect(lines.some((l) => l.includes(cmd))).toBe(false);
    }
  });

  it("emits zero heartbeat or context IPC calls while dormant in tray or hidden", async () => {
    vi.useFakeTimers();
    const calls: { cmd: string; args?: Record<string, unknown> }[] = [];
    vi.doMock("@tauri-apps/api/core", () => ({
      invoke: vi.fn((cmd: string, args?: Record<string, unknown>) => {
        calls.push({ cmd, args });
        return Promise.resolve(null);
      }),
    }));

    const { setupUiTestEnv, teardownUiTestEnv } = await import("../../helpers/uiTestHarness");
    setupUiTestEnv("windows");
    const doc = globalThis.document as unknown as { visibilityState: string };
    Object.defineProperty(doc, "visibilityState", { value: "visible", configurable: true });

    const { installTrail, setTrayDormant, isTrayDormant } = await import("../../../src/util/crashTrail");
    const stop = installTrail(() => "tab=/test", () => {}, () => true);

    vi.advanceTimersByTime(3100);
    const activeBeats = calls.filter((c) => c.cmd === "crash_heartbeat").length;
    const activeCtx = calls.filter((c) => c.cmd === "crash_context").length;
    expect(activeBeats).toBeGreaterThanOrEqual(3);
    expect(activeCtx).toBeGreaterThanOrEqual(1);

    calls.length = 0;
    setTrayDormant(true);
    expect(isTrayDormant()).toBe(true);
    vi.advanceTimersByTime(10_000);
    expect(calls.filter((c) => c.cmd === "crash_heartbeat" || c.cmd === "crash_context")).toHaveLength(0);

    setTrayDormant(false);
    expect(isTrayDormant()).toBe(false);
    Object.defineProperty(doc, "visibilityState", { value: "hidden", configurable: true });
    vi.advanceTimersByTime(10_000);
    expect(calls.filter((c) => c.cmd === "crash_heartbeat" || c.cmd === "crash_context")).toHaveLength(0);

    stop();
    teardownUiTestEnv();
    vi.useRealTimers();
  });
});
