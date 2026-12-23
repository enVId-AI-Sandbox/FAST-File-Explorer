import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "../../src/api";
import { useStore } from "../../src/store";
import { assertPerformanceTarget } from "../helpers/strictHarness";

describe("store history bounds, network hint race guards, and tab lifecycle", () => {
  beforeEach(() => {
    vi.spyOn(api, "saveSession").mockResolvedValue(undefined);
    vi.spyOn(api, "recordVisit").mockResolvedValue([]);
    vi.spyOn(api, "networkLink").mockResolvedValue("wired");
    useStore.setState({
      tabs: [{ id: "root", location: "A:\\Start", history: ["A:\\Start"], historyIndex: 0, groupId: null }],
      activeTab: "root",
      closedTabs: [],
      groups: [],
      selection: [],
      toast: null,
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("caps tab history at 100 entries across 250 navigations and clamps back/forward safely", () => {
    const { navigate, back, forward } = useStore.getState();
    assertPerformanceTarget("store.250_nav_history_cap", 80, () => {
      for (let i = 1; i <= 250; i++) {
        navigate(`A:\\Dir\\sub_${i}`);
      }
    });

    const tab = useStore.getState().tabs.find((t) => t.id === "root")!;
    expect(tab.history.length).toBe(100);
    expect(tab.historyIndex).toBe(99);
    expect(tab.location).toBe("A:\\Dir\\sub_250");

    // Going backward past 0 and forward past end must remain clamped and safe.
    for (let i = 0; i < 120; i++) back();
    const atStart = useStore.getState().tabs.find((t) => t.id === "root")!;
    expect(atStart.historyIndex).toBe(0);

    for (let i = 0; i < 120; i++) forward();
    const atEnd = useStore.getState().tabs.find((t) => t.id === "root")!;
    expect(atEnd.historyIndex).toBe(99);
    expect(atEnd.location).toBe("A:\\Dir\\sub_250");
  });

  it("deduplicates repeated network hints and rolls back on failure", async () => {
    vi.stubGlobal("navigator", {
      onLine: true,
      connection: { type: "ethernet", effectiveType: "4g" },
    });
    const hintSpy = vi.spyOn(api, "networkHintSet");
    hintSpy.mockResolvedValueOnce(undefined);

    for (let i = 0; i < 20; i++) {
      useStore.getState().refreshLink();
    }
    await Promise.resolve();
    expect(hintSpy).toHaveBeenCalledTimes(1);
    expect(hintSpy).toHaveBeenCalledWith("wired", false, false);

    // Flip connection type and inject rejection: cached hint rolls back so retry succeeds.
    vi.stubGlobal("navigator", {
      onLine: true,
      connection: { type: "wifi", effectiveType: "4g", saveData: true },
    });
    hintSpy.mockRejectedValueOnce(new Error("transient"));
    hintSpy.mockResolvedValueOnce(undefined);

    useStore.getState().refreshLink();
    await new Promise((r) => setTimeout(r, 5));
    useStore.getState().refreshLink();
    await Promise.resolve();
    expect(hintSpy).toHaveBeenCalledTimes(3);
    expect(hintSpy).toHaveBeenLastCalledWith("wifi", true, false);
  });

  it("handles unknown closeTab IDs cleanly and restores closed last tab via reopenTab", () => {
    const st = useStore.getState();
    st.closeTab("missing-tab-id");
    expect(useStore.getState().tabs.length).toBe(1);

    st.navigate("A:\\Important");
    st.closeTab("root");
    // Reopen must restore the exact closed tab rather than keeping the fallback blank tab.
    st.reopenTab();
    const restored = useStore.getState().tabs.find((t) => t.id === "root");
    expect(restored?.location).toBe("A:\\Important");
  });
});
