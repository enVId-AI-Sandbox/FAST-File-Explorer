import { describe, expect, it } from "vitest";
import { filterPaletteActions, type PaletteAction } from "../../../src/components/CommandPalette";

describe("CommandPalette filterPaletteActions", () => {
  const actions: PaletteAction[] = [
    {
      id: "app.freeMemory",
      label: "Free All Memory (Garbage Collect)",
      group: "Performance",
      aliases: ["gc", "garbage collect", "ram", "memory", "clear cache", "compact", "release", "trim"],
      hotkey: "",
      run: () => {},
    },
    {
      id: "app.metrics",
      label: "Open Metrics & Telemetry",
      group: "Tools",
      aliases: ["cpu", "ram", "performance", "stats"],
      hotkey: "",
      run: () => {},
    },
  ];

  it("finds Free All Memory by gc, garbage collect, ram, and trim aliases", () => {
    for (const q of ["gc", "garbage collect", "free ram", "trim", "compact"]) {
      const hits = filterPaletteActions(actions, q);
      expect(hits.map((a) => a.id), `query="${q}"`).toContain("app.freeMemory");
    }
  });
});
