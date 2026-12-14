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

    const { NOISY_COMMANDS, tracedInvoke, flushTrail } = await import("./crashTrail");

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
});
