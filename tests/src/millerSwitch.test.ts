import { describe, expect, it } from "vitest";
import { useStore } from "../../src/store";

describe("Miller columns view switch-away", () => {
  it("clears view.miller when setViewLevel picks any standard view including the current viewLevel", () => {
    useStore.setState({
      settings: {
        general: { showHidden: false, showExtensions: true, foldersFirst: true, confirmDelete: true, deleteToTrash: true, terminalOpen: false, homeRecent: true, homeFrequent: true, singleClickOpen: false } as never,
        appearance: { viewLevel: 0 } as never,
        advanced: { "view.miller": true, "files.perFolderView": false },
      } as never,
    });

    useStore.getState().setViewLevel(0);
    expect(useStore.getState().settings?.advanced["view.miller"]).toBe(false);

    useStore.getState().updateSettings((s) => {
      s.advanced["view.miller"] = true;
    });
    useStore.getState().setViewLevel(2);
    expect(useStore.getState().settings?.advanced["view.miller"]).toBe(false);
    expect(useStore.getState().settings?.appearance.viewLevel).toBe(2);
  });
});
