import { afterEach, describe, expect, it, vi } from "vitest";
import { type Boot, flushBoot, forCache, forgetBoot, readBoot, writeBoot } from "../../../src/util/bootCache";

function mockStorage(throwOnSet = false) {
  const map = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      if (throwOnSet) throw new Error("QuotaExceededError");
      map.set(k, v);
    },
    removeItem: (k: string) => map.delete(k),
  });
  return map;
}

const sampleBoot = (overrides: Partial<Boot> = {}): Boot =>
  ({
    settings: {
      updates: { token: "ghp_secret_12345" },
    },
    session: {
      tabs: [{ id: "t1", location: "A:\\Work", history: ["A:\\Work"], historyIndex: 0 }],
    },
    info: {
      os: "windows",
      version: __APP_VERSION__,
    },
    places: [{ label: "Docs", path: "A:\\Docs" }],
    servers: [],
    ...overrides,
  }) as unknown as Boot;

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("bootCache secret stripping and schema/corruption guards", () => {
  it("strips update tokens before serializing and roundtrips valid boot snapshots", () => {
    const store = mockStorage();
    const boot = sampleBoot();
    const stripped = forCache(boot);
    expect(stripped.settings.updates.token).toBe("");
    expect(boot.settings.updates.token).toBe("ghp_secret_12345");

    writeBoot(() => boot, 5000);
    flushBoot();
    const raw = store.get("fast.boot.v1") ?? "";
    expect(raw).not.toContain("ghp_secret_12345");

    const restored = readBoot();
    expect(restored?.session.tabs[0].location).toBe("A:\\Work");
    expect(restored?.settings.updates.token).toBe("");

    forgetBoot();
    expect(readBoot()).toBeNull();
  });

  it("rejects corrupt JSON, wrong versions, empty tabs, and tolerates quota errors cleanly", () => {
    const store = mockStorage();
    for (const bad of [
      "{corrupt json",
      "null",
      JSON.stringify(sampleBoot({ session: { tabs: [] } as unknown as Boot["session"] })),
      JSON.stringify(sampleBoot({ info: { os: "windows", version: "0.0.0-stale" } as unknown as Boot["info"] })),
      JSON.stringify(sampleBoot({ info: { os: 123 as unknown as string, version: __APP_VERSION__ } as unknown as Boot["info"] })),
    ]) {
      store.set("fast.boot.v1", bad);
      expect(readBoot()).toBeNull();
    }

    mockStorage(true);
    expect(() => {
      writeBoot(() => sampleBoot(), 1);
      flushBoot();
    }).not.toThrow();
  });
});
