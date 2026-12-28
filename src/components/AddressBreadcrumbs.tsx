// Shared clickable breadcrumb trail used by both the top Toolbar and per-pane split navigation bars.

import { useEffect, useRef } from "react";
import type { Drive, Settings } from "../api";
import { driveName } from "../util/drives";
import {
  disconnectedBannerCopy,
  disconnectedDeviceForPath,
  RECONNECT_COPY_WARNING,
  type DeviceSnapshot,
} from "../util/deviceConnection";
import { THIS_PC, crumbs, isAppLocation, isRemote, parseLocation } from "../util/path";
import { Icon } from "./Icons";

export interface BreadcrumbItem {
  label: string;
  path: string;
  icon?: string;
}

/** Build the ordered breadcrumb items for any app location or folder path. */
export function buildBreadcrumbs({
  location,
  drives,
  appearance,
  thisPcLabel,
  titleFor,
}: {
  location: string;
  drives: Drive[];
  appearance?: Settings["appearance"];
  thisPcLabel: string;
  titleFor: (loc: string) => string;
}): BreadcrumbItem[] {
  const loc = parseLocation(location);
  const folder = loc.kind === "folder" ? loc.path : null;
  const trail: BreadcrumbItem[] = [
    { label: "", path: THIS_PC, icon: "pc" },
    { label: thisPcLabel, path: THIS_PC },
  ];
  if (folder && isRemote(folder)) {
    trail.length = 0;
    trail.push({ label: "", path: THIS_PC, icon: "pc" });
    for (const c of crumbs(folder)) trail.push({ label: c.label, path: c.path });
  } else if (folder) {
    for (const [i, c] of crumbs(folder).entries()) {
      const drive =
        i === 0
          ? drives.find((d) => d.mount === c.path || d.mount.replace(/[\\/]$/, "") === c.path.replace(/[\\/]$/, ""))
          : undefined;
      trail.push({
        label: drive && appearance ? driveName(drive, appearance) : c.label,
        path: c.path,
      });
    }
  } else if (loc.kind !== "thispc") {
    trail.length = 0;
    trail.push({ label: titleFor(location), path: location });
  }
  return trail;
}

export function AddressBreadcrumbs({
  trail,
  deviceSnap,
  onNavigate,
  scrollToEndKey,
}: {
  trail: BreadcrumbItem[];
  deviceSnap: DeviceSnapshot;
  onNavigate: (path: string) => void;
  /** When set, auto-scrolls the breadcrumb strip to the right so the current folder stays visible in narrow panes. */
  scrollToEndKey?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!scrollToEndKey || !ref.current) return;
    ref.current.scrollLeft = ref.current.scrollWidth;
  }, [scrollToEndKey]);

  return (
    <div ref={ref} className="breadcrumbs">
      {trail.map((c, i) => {
        const dis = disconnectedDeviceForPath(c.path, deviceSnap);
        return (
          <span key={`${i}-${c.path}`} className="crumb-wrap">
            <button
              className="crumb"
              data-disconnected={dis ? true : undefined}
              data-drop={isAppLocation(c.path) ? undefined : "folder"}
              data-drop-path={isAppLocation(c.path) ? undefined : c.path}
              aria-label={c.label || "This PC"}
              title={dis ? `${disconnectedBannerCopy(dis).title} — ${RECONNECT_COPY_WARNING}` : c.label || undefined}
              onClick={(e) => {
                e.stopPropagation();
                onNavigate(c.path);
              }}
            >
              {c.icon ? <Icon name={c.icon} size={14} /> : <span className="crumb-label">{c.label}</span>}
            </button>
            {i < trail.length - 1 && <Icon name="chevron" size={10} />}
          </span>
        );
      })}
    </div>
  );
}
