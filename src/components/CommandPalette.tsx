import { useEffect, useMemo, useRef, useState } from "react";
import type { Settings, UserCommand } from "../api";
import { activeKey, comboOf, KEY_COMMANDS, offList, type KeyCommand } from "../settings/keys";
import { adv } from "../settings/advanced";
import { activeLocation, useStore } from "../store";
import { formatSize } from "../util/format";
import { analyzeLocation, clearLocation, HOME, THIS_PC, TRASH } from "../util/path";
import { releaseAllMemory } from "../util/releaseMemory";
import { Icon } from "./Icons";
import { runUserCommand } from "./UserCommands";

export interface PaletteAction {
  id: string;
  label: string;
  group: string;
  aliases: string[];
  hotkey: string;
  /** Command ID inside `settings.keys` when hotkey can be customized inline. */
  keyCommand?: KeyCommand;
  run: () => void;
}

const PINS_KEY = "fast.palettePins";
const RECENT_KEY = "fast.paletteRecent";

function loadIdList(key: string): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem(key) ?? "[]");
    return Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function saveIdList(key: string, list: string[]) {
  try {
    localStorage.setItem(key, JSON.stringify(list));
  } catch {
    /* ignore */
  }
}

export function filterPaletteActions(actions: PaletteAction[], query: string): PaletteAction[] {
  const q = query.trim().toLowerCase();
  if (!q) return actions;
  const terms = q.split(/\s+/).filter(Boolean);
  return actions.filter((a) => {
    const hay = `${a.label} ${a.group} ${a.id} ${a.aliases.join(" ")} ${a.hotkey}`.toLowerCase();
    return terms.every((t) => hay.includes(t));
  });
}

export function CommandPalette({
  onClose,
  onDispatchKeyCommand,
}: {
  onClose: () => void;
  onDispatchKeyCommand: (id: string) => void;
}) {
  const settings = useStore((s) => s.settings);
  const { updateSettings, navigate, openSettings, openMetrics, openTasks, openGoTo, openQuickSearch, openConnect } =
    useStore.getState();

  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [pins, setPins] = useState<string[]>(() => loadIdList(PINS_KEY));
  const [recents, setRecents] = useState<string[]>(() => loadIdList(RECENT_KEY));
  const [assigning, setAssigning] = useState<KeyCommand | null>(null);
  const [seqFirst, setSeqFirst] = useState("");
  const [captured, setCaptured] = useState("");

  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  const actions = useMemo<PaletteAction[]>(() => {
    const list: PaletteAction[] = [];

    for (const kc of KEY_COMMANDS) {
      if (kc.id === "commandPalette") continue;
      list.push({
        id: kc.id,
        label: kc.label,
        group: kc.group,
        aliases: kc.aliases ?? [],
        hotkey: activeKey(settings, kc.id),
        keyCommand: kc,
        run: () => onDispatchKeyCommand(kc.id),
      });
    }

    const extra: PaletteAction[] = [
      {
        id: "app.quickSearch",
        label: "Open Centered Spotlight Search",
        group: "Search",
        aliases: ["notion", "spotlight", "quick search", "modal search"],
        hotkey: "",
        run: () => openQuickSearch({ scope: activeLocation() || null }),
      },
      {
        id: "app.batchRename",
        label: "Batch Rename Selected Items",
        group: "Files and folders",
        aliases: ["rename many", "multi rename", "uuid", "date rename"],
        hotkey: "",
        run: () => onDispatchKeyCommand("rename"),
      },
      {
        id: "app.connectServer",
        label: "Connect to Remote Server (SFTP / FTP / WebDAV / SMB)",
        group: "Moving between folders",
        aliases: ["smb", "sftp", "ftp", "webdav", "ssh", "network"],
        hotkey: "",
        run: () => openConnect({}),
      },
      {
        id: "app.analyze",
        label: "Analyze Storage Space",
        group: "Tools",
        aliases: ["treemap", "disk usage", "size"],
        hotkey: "",
        run: () => navigate(analyzeLocation(activeLocation() || useStore.getState().info?.home || "")),
      },
      {
        id: "app.smartClear",
        label: "Open Smart Clear",
        group: "Tools",
        aliases: ["cleanup", "junk", "temp", "duplicates"],
        hotkey: "",
        run: () => navigate(clearLocation(null)),
      },
      {
        id: "app.trash",
        label: "Open Trash",
        group: "Moving between folders",
        aliases: ["recycle bin", "deleted"],
        hotkey: "",
        run: () => navigate(TRASH),
      },
      {
        id: "app.tasks",
        label: "Open Scheduled Tasks",
        group: "Tools",
        aliases: ["automation", "schedule", "cron"],
        hotkey: "",
        run: () => openTasks(),
      },
      {
        id: "app.metrics",
        label: "Open Metrics & Telemetry",
        group: "Tools",
        aliases: ["cpu", "ram", "performance", "stats"],
        hotkey: "",
        run: () => openMetrics(),
      },
      {
        id: "app.freeMemory",
        label: "Free All Memory (Garbage Collect)",
        group: "Performance",
        aliases: ["gc", "garbage collect", "ram", "memory", "clear cache", "compact", "release", "trim"],
        hotkey: "",
        run: () => {
          void releaseAllMemory(true)
            .then(([before, after]) => {
              useStore
                .getState()
                .showToast(
                  before > after
                    ? `Freed ${formatSize(before - after)} of memory.`
                    : "All caches cleared and memory trimmed.",
                );
            })
            .catch((e) => useStore.getState().showToast(String(e)));
        },
      },
    ];
    list.push(...extra);

    const userCmds: UserCommand[] = settings?.userCommands ?? [];
    for (const uc of userCmds) {
      list.push({
        id: `user:${uc.id}`,
        label: uc.label || uc.program,
        group: "User commands",
        aliases: [uc.program, uc.params].filter(Boolean),
        hotkey: "",
        run: () => void runUserCommand(uc),
      });
    }

    const pinSet = new Set(pins);
    const recentOrder = new Map(recents.map((id, i) => [id, i]));
    return list.sort((a, b) => {
      const pa = pinSet.has(a.id) ? 0 : 1;
      const pb = pinSet.has(b.id) ? 0 : 1;
      if (pa !== pb) return pa - pb;
      const ra = recentOrder.get(a.id);
      const rb = recentOrder.get(b.id);
      if (ra !== undefined || rb !== undefined) {
        if (ra === undefined) return 1;
        if (rb === undefined) return -1;
        return ra - rb;
      }
      return a.label.localeCompare(b.label);
    });
  }, [settings, pins, recents, onDispatchKeyCommand, openQuickSearch, openConnect, navigate, openTasks, openMetrics]);

  // Also ensure unused-variable lint never trips on optional nav helpers
  void openSettings;
  void openGoTo;
  void adv;
  void HOME;
  void THIS_PC;

  const filtered = useMemo(() => filterPaletteActions(actions, query).slice(0, 60), [actions, query]);

  useEffect(() => {
    setActive(0);
  }, [query]);

  const togglePin = (id: string, e: React.MouseEvent) => {
    e.stopPropagation();
    const next = pins.includes(id) ? pins.filter((p) => p !== id) : [id, ...pins].slice(0, 20);
    setPins(next);
    saveIdList(PINS_KEY, next);
  };

  const execute = (action: PaletteAction) => {
    const nextRecent = [action.id, ...recents.filter((r) => r !== action.id)].slice(0, 12);
    setRecents(nextRecent);
    saveIdList(RECENT_KEY, nextRecent);
    onClose();
    action.run();
  };

  const saveHotkey = (cmd: KeyCommand, binding: string) => {
    updateSettings((draft: Settings) => {
      draft.keys = { ...draft.keys, [cmd.id]: binding };
      const off = offList(draft);
      if (binding) off.delete(cmd.id);
      draft.advanced = { ...draft.advanced, "keys.off": [...off].join(",") };
    });
    setAssigning(null);
    setSeqFirst("");
    setCaptured("");
    setTimeout(() => inputRef.current?.focus(), 0);
  };

  const onCaptureKeyDown = (e: React.KeyboardEvent) => {
    if (!assigning) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") {
      setAssigning(null);
      setSeqFirst("");
      setCaptured("");
      setTimeout(() => inputRef.current?.focus(), 0);
      return;
    }
    if (e.key === "Enter" && captured) {
      saveHotkey(assigning, captured);
      return;
    }
    if ((e.key === "Backspace" || e.key === "Delete") && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      if (captured) {
        setSeqFirst("");
        setCaptured("");
      } else {
        saveHotkey(assigning, "");
      }
      return;
    }
    const combo = comboOf(e.nativeEvent);
    if (!combo) return;
    if (!seqFirst) {
      setSeqFirst(combo);
      setCaptured(combo);
    } else {
      const twoStep = `${seqFirst} ${combo}`;
      setCaptured(twoStep);
      setSeqFirst("");
    }
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (assigning) {
      onCaptureKeyDown(e);
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((i) => (filtered.length ? (i + 1) % filtered.length : 0));
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((i) => (filtered.length ? (i - 1 + filtered.length) % filtered.length : 0));
      return;
    }
    if (e.altKey && e.key.toLowerCase() === "k") {
      e.preventDefault();
      const target = filtered[active]?.keyCommand;
      if (target) {
        setAssigning(target);
        setSeqFirst("");
        setCaptured(activeKey(settings, target.id));
      }
      return;
    }
    if (e.key === "Enter" && filtered[active]) {
      e.preventDefault();
      execute(filtered[active]);
    }
  };

  return (
    <div className="modal-backdrop palette-backdrop" onMouseDown={onClose}>
      <div
        className="dialog palette-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        data-capture-key={assigning ? true : undefined}
        onMouseDown={(e) => e.stopPropagation()}
        onKeyDown={onKeyDown}
      >
        <div className="palette-head">
          <span className="palette-prefix">&gt;</span>
          <input
            ref={inputRef}
            className="palette-input"
            value={query}
            spellCheck={false}
            placeholder="Search a command, action, alias, or hotkey…"
            aria-label="Search commands"
            onChange={(e) => setQuery(e.target.value)}
          />
          <span className="palette-badge">Commands</span>
        </div>

        <div className="palette-list" role="listbox" aria-label="Commands">
          {filtered.length === 0 ? (
            <div className="inspector-empty muted">No matching commands.</div>
          ) : (
            filtered.map((item, idx) => {
              const pinned = pins.includes(item.id);
              return (
                <div
                  key={item.id}
                  role="option"
                  aria-selected={idx === active}
                  data-active={idx === active || undefined}
                  className="palette-row"
                  onMouseEnter={() => setActive(idx)}
                  onClick={() => execute(item)}
                >
                  <button
                    type="button"
                    className="palette-star"
                    data-on={pinned || undefined}
                    title={pinned ? "Unpin command" : "Pin command"}
                    aria-label={pinned ? `Unpin ${item.label}` : `Pin ${item.label}`}
                    onClick={(e) => togglePin(item.id, e)}
                  >
                    ★
                  </button>
                  <span className="palette-row-main">
                    <span className="palette-row-title">{item.label}</span>
                    <span className="palette-row-sub">
                      {item.group}
                      {item.aliases.length > 0 ? ` · ${item.aliases.slice(0, 3).join(", ")}` : ""}
                    </span>
                  </span>
                  {item.keyCommand && (
                    <button
                      type="button"
                      className="palette-kbd"
                      title="Click to assign single key, numpad key, or 2-key sequence (Alt+K)"
                      onClick={(e) => {
                        e.stopPropagation();
                        setAssigning(item.keyCommand!);
                        setSeqFirst("");
                        setCaptured(item.hotkey);
                      }}
                    >
                      {item.hotkey || "+ Key"}
                    </button>
                  )}
                </div>
              );
            })
          )}
        </div>

        {assigning && (
          <div className="palette-capture" tabIndex={0} autoFocus onKeyDown={onCaptureKeyDown}>
            <Icon name="settings" size={14} />
            <span>
              Assign hotkey for <strong>{assigning.label}</strong>:{" "}
              <kbd className="palette-kbd">{captured || "Press keys (or two-key sequence)…"}</kbd>
            </span>
            <span className="grow" />
            <button type="button" className="secondary" onClick={() => saveHotkey(assigning, "")}>
              Clear
            </button>
            <button type="button" className="primary" disabled={!captured} onClick={() => saveHotkey(assigning, captured)}>
              Save
            </button>
          </div>
        )}

        <div className="palette-foot">
          <span><kbd>Enter</kbd> Run</span>
          <span><kbd>Alt+K</kbd> Assign hotkey / sequence</span>
          <span><kbd>Esc</kbd> Close</span>
        </div>
      </div>
    </div>
  );
}
