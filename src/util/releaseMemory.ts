// Manual full "garbage collector" helper shared by Settings and the Command Palette.
// Drops every non-essential RAM cache in both JS and Rust (even when full-RAM caching is enabled)
// while flushing and keeping persistent disk caches intact.

import { api } from "../api";
import { clearSessionSizes } from "../components/FileView";
import { dropThumbCache } from "../components/Thumb";
import { useStore } from "../store";
import { clearFolderFillCache } from "./folderFill";
import { clearInstantListingCache } from "./instantListingCache";
import { clearOpenerCache } from "./opener";
import { forgetSniffed } from "./sniffCache";

export function clearJsMemoryCaches(): void {
  dropThumbCache();
  clearFolderFillCache();
  forgetSniffed();
  clearOpenerCache();
  clearSessionSizes();
  clearInstantListingCache();
  useStore.getState().trimMemory("all");
}

export async function releaseAllMemory(aggressive = true): Promise<[number, number]> {
  clearJsMemoryCaches();
  return api.compactMemory(aggressive);
}
