// Right-click menu: Windows 10's flat, complete list (no "Show more
// options"), drawn with Windows 11's rounded, translucent look.

import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { usePhoneChrome } from "../util/chrome";
import { useMobile } from "../util/device";
import { getAppZoom, toZoomCss } from "../util/appZoom";
import { Icon } from "./Icons";

export interface MenuItem {
  /** Stable id; users can hide items by id in Settings > Right-click menu. */
  id: string;
  label: string;
  shortcut?: string;
  /** Quiet extra words after the label (the program "Open" will use). */
  hint?: string;
  disabled?: boolean;
  danger?: boolean;
  separatorBefore?: boolean;
  /** Small picture shown at the left (a data: URL from the system). */
  iconUrl?: string;
  /** Name of a built-in icon from Icons.tsx. */
  icon?: string;
  /** Shows a tick, for options you can switch on and off. */
  checked?: boolean;
  /** A submenu; `run` is ignored when present. */
  children?: MenuItem[];
  run?: () => void;
}

export interface MenuState {
  x: number;
  y: number;
  items: MenuItem[];
}

/** Compute an initial viewport-clamped position before DOM measurement. */
export function clampMenuPos(
  x: number,
  y: number,
  width: number,
  height: number,
  winW: number,
  winH: number,
  depth = 0,
  anchorLeft?: number,
  margin = 4,
): { x: number; y: number } {
  let nx = x;
  if (depth > 0 && x + width > winW - margin && anchorLeft != null) nx = anchorLeft - width + 2;
  return {
    x: Math.max(margin, Math.min(nx, Math.max(margin, winW - width - margin))),
    y: Math.max(margin, Math.min(y, Math.max(margin, winH - height - margin))),
  };
}

/** Decide how many side-by-side columns keep all menu entries visible without scrolling when viewport height is tight. */
export function chooseMenuColumns(
  itemCount: number,
  winW: number,
  winH: number,
  depth: number,
  estimatedRowH = 30,
  colWidth = 240,
  margin = 10,
): number {
  if (depth > 0 || itemCount <= 12) return 1;
  const maxAvailH = Math.max(180, winH - margin * 2 - 12);
  const maxRowsPerCol = Math.max(8, Math.floor(maxAvailH / estimatedRowH));
  if (itemCount <= maxRowsPerCol) return 1;
  const needed = Math.min(3, Math.ceil(itemCount / maxRowsPerCol));
  const maxFitCols = Math.max(1, Math.floor((winW - margin * 2) / colWidth));
  return Math.max(1, Math.min(needed, maxFitCols));
}

/** Partition menu items into balanced columns, preferring existing group separators near split points. */
export function splitMenuColumns(items: MenuItem[], cols: number): MenuItem[][] {
  if (cols <= 1 || items.length <= 1) return [items];
  const out: MenuItem[][] = [];
  const target = Math.ceil(items.length / cols);
  let start = 0;
  for (let c = 0; c < cols - 1 && start < items.length; c++) {
    let cut = Math.min(items.length - (cols - 1 - c), start + target);
    const searchFrom = Math.max(start + 4, cut - 3);
    const searchTo = Math.min(items.length - (cols - 1 - c), cut + 3);
    for (let i = cut; i <= searchTo; i++) {
      if (items[i]?.separatorBefore) { cut = i; break; }
    }
    if (!items[cut]?.separatorBefore) {
      for (let i = cut - 1; i >= searchFrom; i--) {
        if (items[i]?.separatorBefore) { cut = i; break; }
      }
    }
    out.push(items.slice(start, cut));
    start = cut;
  }
  if (start < items.length) out.push(items.slice(start));
  return out.filter((col) => col.length > 0);
}

let globalMenu: MenuState | null = null;
const menuListeners = new Set<() => void>();
const notifyMenu = () => menuListeners.forEach((fn) => fn());

/** Open the app-wide context menu immediately without re-rendering the caller view. */
export function openGlobalContextMenu(x: number, y: number, items: MenuItem[]): void {
  globalMenu = { x, y, items };
  notifyMenu();
}

/** Enrich the currently open global context menu (e.g., when async shell items arrive). */
export function updateGlobalContextMenu(items: MenuItem[]): void {
  if (!globalMenu) return;
  globalMenu = { ...globalMenu, items };
  notifyMenu();
}

export function closeGlobalContextMenu(): void {
  if (!globalMenu) return;
  globalMenu = null;
  notifyMenu();
}

export function GlobalContextMenu() {
  const menu = useSyncExternalStore(
    (cb) => {
      menuListeners.add(cb);
      return () => menuListeners.delete(cb);
    },
    () => globalMenu,
  );
  if (!menu) return null;
  return <ContextMenu menu={menu} onClose={closeGlobalContextMenu} />;
}

/**
 * One column of the menu. Submenus are separate fixed-position panels placed
 * beside the row that opened them, so a long submenu can scroll without being
 * clipped by its parent.
 */
function Panel({
  items,
  x,
  y,
  depth,
  onClose,
  closeAll,
  anchorLeft,
}: {
  items: MenuItem[];
  x: number;
  y: number;
  depth: number;
  onClose: () => void;
  /** Closes the whole menu, for when an entry in a submenu is chosen (defaults to `onClose`). */
  closeAll?: () => void;
  /** Where to flip to if there is no room on the right (the parent's left edge). */
  anchorLeft?: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const focusedOnce = useRef(false);
  const [open, setOpen] = useState<{ id: string; top: number; right: number; left: number } | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const [winSize, setWinSize] = useState(() =>
    typeof window !== "undefined" ? { w: window.innerWidth, h: window.innerHeight } : { w: 1280, h: 800 },
  );

  // Position directly in the DOM before paint (avoids a second synchronous React render) and re-clamp on resize/async updates.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const position = () => {
      const z = getAppZoom();
      const availCssH = Math.max(180, (window.innerHeight - 20) / z);
      el.style.maxHeight = `${Math.floor(availCssH)}px`;
      const { width, height } = el.getBoundingClientRect();
      const clamped = clampMenuPos(x, y, width, height, window.innerWidth, window.innerHeight, depth, anchorLeft, 10);
      el.style.left = `${toZoomCss(clamped.x, z)}px`;
      el.style.top = `${toZoomCss(clamped.y, z)}px`;
      if (depth > 0 && clamped.x < x - 2) el.setAttribute("data-flip", "left");
      else el.removeAttribute("data-flip");
    };
    position();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(position) : null;
    ro?.observe(el);
    window.addEventListener("resize", position);
    if (depth === 0 && !focusedOnce.current) {
      focusedOnce.current = true;
      el.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus({ preventScroll: true });
    }
    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", position);
    };
  }, [x, y, depth, anchorLeft, items]);

  useEffect(() => {
    const onResize = () => setWinSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => {
      clearTimeout(timer.current);
      window.removeEventListener("resize", onResize);
    };
  }, []);

  const onKeyDown = (e: React.KeyboardEvent) => {
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button.menu-item:not(:disabled)") ?? [])];
    const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "ArrowDown") buttons[(i + 1) % buttons.length]?.focus();
    else if (e.key === "ArrowUp") buttons[(i - 1 + buttons.length) % buttons.length]?.focus();
    else if (e.key === "ArrowRight" && i >= 0) buttons[i].dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    else if (e.key === "ArrowLeft" && depth > 0) onClose();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  const openChild = (item: MenuItem, row: HTMLElement, delay: number) => {
    clearTimeout(timer.current);
    const show = () => {
      const r = row.getBoundingClientRect();
      setOpen({ id: item.id, top: r.top - 4, right: r.right, left: r.left });
    };
    if (delay) timer.current = setTimeout(show, delay);
    else show();
  };

  const active = open && items.find((i) => i.id === open.id && i.children);
  const z = getAppZoom();
  const cols = chooseMenuColumns(items.length, winSize.w / z, winSize.h / z, depth);
  const columns = splitMenuColumns(items, cols);
  const estHeight = Math.min(Math.ceil(items.length / cols) * 30 + 12, winSize.h - 20);
  const initPos =
    typeof window !== "undefined"
      ? clampMenuPos(x, y, 240 * cols, estHeight, window.innerWidth, window.innerHeight, depth, anchorLeft, 10)
      : { x, y };
  const renderEntry = (item: MenuItem, idxInCol: number) => (
    <div key={item.id} role="none">
      {item.separatorBefore && idxInCol > 0 && <div className="menu-separator" role="separator" />}
      <button
        role="menuitem"
        className="menu-item"
        data-menu-id={item.id}
        data-danger={item.danger || undefined}
        data-open={open?.id === item.id || undefined}
        aria-haspopup={item.children ? "menu" : undefined}
        disabled={item.disabled}
        onMouseEnter={(e) => {
          if (item.children && !item.disabled) openChild(item, e.currentTarget, 140);
          else {
            clearTimeout(timer.current);
            setOpen(null);
          }
        }}
        onMouseOver={(e) => item.children && e.target === e.currentTarget && openChild(item, e.currentTarget, 0)}
        onClick={(e) => {
          if (item.children) return openChild(item, e.currentTarget, 0);
          (closeAll ?? onClose)();
          item.run?.();
        }}
      >
        <span className="menu-icon">
          {item.iconUrl ? (
            <img src={item.iconUrl} width={16} height={16} alt="" draggable={false} />
          ) : item.icon ? (
            <Icon name={item.icon} size={15} />
          ) : typeof item.checked === "boolean" ? (
            <span className="menu-check-box" data-on={item.checked || undefined} aria-hidden="true" />
          ) : null}
        </span>
        <span className="menu-label">
          {item.label}
          {item.hint && <span className="menu-hint">{item.hint}</span>}
        </span>
        {item.shortcut && <kbd>{item.shortcut}</kbd>}
        {item.children && <Icon name="chevron" size={10} />}
      </button>
    </div>
  );
  return (
    <>
      <div
        ref={ref}
        className="context-menu"
        role="menu"
        data-depth={depth}
        data-cols={columns.length > 1 ? columns.length : undefined}
        data-submenu={depth > 0 ? "1" : undefined}
        style={{ left: toZoomCss(initPos.x, z), top: toZoomCss(initPos.y, z) }}
        onKeyDown={onKeyDown}
      >
        {columns.length > 1 ? (
          <div className="context-menu-cols">
            {columns.map((col, ci) => (
              <div key={ci} className="context-menu-col">
                {col.map((it, idx) => renderEntry(it, idx))}
              </div>
            ))}
          </div>
        ) : (
          columns[0]?.map((it, idx) => renderEntry(it, idx))
        )}
      </div>
      {active && active.children && (
        <Panel key={open.id} items={active.children} x={open.right - 2} y={open.top} depth={depth + 1} onClose={() => setOpen(null)} closeAll={closeAll ?? onClose} anchorLeft={open.left} />
      )}
    </>
  );
}

export function ContextMenu({ menu, onClose }: { menu: MenuState; onClose: () => void }) {
  const mobile = useMobile();
  const phoneChrome = usePhoneChrome();
  useEffect(() => {
    const close = () => onClose();
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [onClose]);

  // Drawn straight into the page, not where it was asked for: the macOS toolbar and sidebar blur what is behind them
  // (backdrop-filter), which makes them a box of their own that a menu inside cannot rise out of, so the file list
  // painted over it and its position was measured from the toolbar instead of the window.
  return createPortal(
    <div
      className="menu-backdrop"
      data-mobile={mobile || undefined}
      data-phone={mobile ? phoneChrome : undefined}
      onMouseDown={onClose}
      onContextMenu={(e) => (e.preventDefault(), onClose())}
    >
      <div onMouseDown={(e) => e.stopPropagation()}>
        <Panel items={menu.items} x={menu.x} y={menu.y} depth={0} onClose={onClose} />
      </div>
    </div>,
    document.body,
  );
}

/** Every right-click entry that can be shown or hidden in settings. */
export const MENU_CATALOG: { id: string; label: string }[] = [
  { id: "open", label: "Open" },
  { id: "openNewTab", label: "Open in new tab" },
  { id: "cut", label: "Cut" },
  { id: "copy", label: "Copy" },
  { id: "paste", label: "Paste" },
  { id: "copyPath", label: "Copy as path" },
  { id: "rename", label: "Rename" },
  { id: "delete", label: "Delete" },
  { id: "deletePermanent", label: "Delete permanently" },
  { id: "pin", label: "Pin / Unpin" },
  { id: "terminal", label: "Open terminal here" },
  { id: "terminalAdmin", label: "Open terminal as administrator" },
  { id: "analyze", label: "Analyze disk usage" },
  { id: "newFolder", label: "New folder" },
  { id: "newFile", label: "New file" },
  { id: "refresh", label: "Refresh" },
  { id: "openWith", label: "Open with" },
  { id: "sendTo", label: "Send to" },
  { id: "share", label: "Share" },
  { id: "createShortcut", label: "Create shortcut" },
  { id: "archive", label: "Compress and Extract" },
  { id: "shellExtras", label: "Entries from other programs" },
  { id: "automate", label: "Automate with a task" },
  { id: "permissions", label: "Permissions" },
  { id: "properties", label: "Properties" },
  { id: "settings", label: "Settings" },
  { id: "lock", label: "Lock with passcode" },
];
