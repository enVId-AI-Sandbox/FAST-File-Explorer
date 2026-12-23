import { afterEach, describe, expect, it, vi } from "vitest";
import { adv } from "../../../src/settings/advanced";
import { getSetting, setSetting } from "../../../src/settings/schema";
import { useStore } from "../../../src/store";
import { computeNoticeBellState } from "../../../src/components/Notices";

const { readFileSync } = (await import(/* @vite-ignore */ "node:" + "fs")) as { readFileSync: (p: URL, enc: string) => string };
const noticesSrc = readFileSync(new URL("../../../src/components/Notices.tsx", import.meta.url), "utf8");

function resetNoticeStore(advanced: Record<string, unknown> = {}) {
  useStore.setState({
    notices: [],
    noticesOpen: false,
    unreadNotices: 0,
    toast: null,
    transfers: {},
    deletes: {},
    finished: {},
    queuedJobs: {},
    shown: {},
    transfersHidden: false,
    settings: {
      general: {} as never,
      appearance: {} as never,
      performance: {} as never,
      transfer: {} as never,
      updates: {} as never,
      search: {} as never,
      contextMenu: {} as never,
      terminal: {} as never,
      advanced: {
        "notify.enabled": true,
        "notify.position": "bottom-right",
        "notify.mode": "popup",
        "notify.size": "normal",
        "notify.seconds": 3,
        "notify.maxPopups": 2,
        "notify.showBadge": true,
        "notify.keep": 30,
        "notify.sound": false,
        ...advanced,
      },
      keys: {},
      customActions: [],
      userCommands: [],
      profiles: [],
      activeProfile: "",
      setupDone: true,
      rememberSshLogins: false,
      rememberSshPassphrase: false,
      macAccess: {} as never,
    },
  });
}

describe("Notices duration, stacking cap, simplified list, and badge toggle", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("auto-dismisses popups and toasts according to notify.seconds and caps simultaneous popups", () => {
    vi.useFakeTimers();
    resetNoticeStore({ "notify.seconds": 2, "notify.maxPopups": 2 });

    useStore.getState().notify("copy", "First", "1 item");
    useStore.getState().notify("copy", "Second", "1 item");
    useStore.getState().notify("copy", "Third", "1 item");

    const notices = useStore.getState().notices;
    expect(notices.map((n) => n.popup)).toEqual([false, true, true]);

    vi.advanceTimersByTime(1999);
    expect(useStore.getState().notices.filter((n) => n.popup)).toHaveLength(2);

    vi.advanceTimersByTime(2);
    expect(useStore.getState().notices.filter((n) => n.popup)).toHaveLength(0);

    useStore.getState().showToast("Saved changes");
    expect(useStore.getState().toast).toBe("Saved changes");
    vi.advanceTimersByTime(2001);
    expect(useStore.getState().toast).toBeNull();
  });

  it("hides unread badge count when notify.showBadge is false while keeping bell visible and syncing settings", () => {
    resetNoticeStore({ "notify.showBadge": true });
    expect(adv<boolean>(useStore.getState().settings, "notify.showBadge")).toBe(true);

    useStore.getState().updateSettings((s) => setSetting(s, "advanced.notify.showBadge", false));
    const afterHide = useStore.getState().settings!;
    expect(getSetting(afterHide, "advanced.notify.showBadge")).toBe(false);

    const hiddenBell = computeNoticeBellState({
      enabled: true,
      bellMode: false,
      showBadge: adv<boolean>(afterHide, "notify.showBadge"),
      unread: 7,
      noticeCount: 3,
      finishedCount: 0,
      hiddenJobs: 0,
    });
    expect(hiddenBell.showBell).toBe(true);
    expect(hiddenBell.unreadBadge).toBeNull();

    useStore.getState().updateSettings((s) => setSetting(s, "advanced.notify.showBadge", true));
    const shownBell = computeNoticeBellState({
      enabled: true,
      bellMode: false,
      showBadge: adv<boolean>(useStore.getState().settings, "notify.showBadge"),
      unread: 12,
      noticeCount: 3,
      finishedCount: 0,
      hiddenJobs: 0,
    });
    expect(shownBell.showBell).toBe(true);
    expect(shownBell.unreadBadge).toBe("9+");
  });

  it("uses simplified single-list popover with inline badge toggle, Escape handling, and no progress meters", () => {
    expect(noticesSrc).toContain("notice-feed");
    expect(noticesSrc).toContain("notice-job-strip");
    expect(noticesSrc).toContain("notice-badge-toggle");
    expect(noticesSrc).toContain('ev.key === "Escape"');
    expect(noticesSrc).not.toContain('role="progressbar"');
  });
});
