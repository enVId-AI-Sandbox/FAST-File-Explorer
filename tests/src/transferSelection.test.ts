import { beforeEach, describe, expect, it } from "vitest";
import type { Progress } from "../../src/api";
import { useStore } from "../../src/store";
import { clearFolderSelections, getFolderSelection, rememberFolderSelection } from "../../src/util/folderSelection";

function makeDoneProgress(id: number, op: "copy" | "move", destDir: string, count: number): Progress {
  return {
    id,
    op,
    destDir,
    phase: "done",
    filesDone: count,
    filesTotal: count,
    bytesDone: 100,
    bytesTotal: 100,
    bytesPerSec: 100,
    filesPerSec: count,
    avgBytesPerSec: 100,
    avgFilesPerSec: count,
    elapsedSecs: 0.2,
    etaSecs: 0,
    current: "",
    errorCount: 0,
    errors: [],
    skipped: 0,
    fraction: 1,
    method: "native",
    conflict: null,
  } as unknown as Progress;
}

describe("transfer completion selection preservation", () => {
  beforeEach(() => {
    clearFolderSelections();
    useStore.setState({
      specs: {},
      transfers: {},
      shown: {},
      series: {},
      selection: [],
      pendingSelect: null,
      pendingSelectMore: [],
    });
  });

  it("selects moved items in the destination folder and removes them from the source", () => {
    const src = "A:\\src";
    const dest = "A:\\dest";
    const sources = ["A:\\src\\alpha.txt", "A:\\src\\beta.png"];
    rememberFolderSelection(src, ["alpha.txt", "beta.png"]);
    useStore.setState({
      selection: sources,
      specs: {
        7: { sources, destDir: dest, op: "move", conflict: "ask", skipIdentical: false },
      },
    });

    useStore.getState().onProgress(makeDoneProgress(7, "move", dest, 2));

    expect([...getFolderSelection(src)]).toEqual([]);
    expect([...getFolderSelection(dest)]).toEqual(["alpha.txt", "beta.png"]);
    expect(useStore.getState().pendingSelect).toBe("A:\\dest\\alpha.txt");
    expect(useStore.getState().pendingSelectMore).toEqual(["A:\\dest\\beta.png"]);
  });

  it("selects copied items in another destination folder", () => {
    const dest = "A:\\dest";
    const sources = ["A:\\src\\doc.pdf"];
    useStore.setState({
      specs: {
        8: { sources, destDir: dest, op: "copy", conflict: "ask", skipIdentical: false },
      },
    });

    useStore.getState().onProgress(makeDoneProgress(8, "copy", dest, 1));

    expect([...getFolderSelection(dest)]).toEqual(["doc.pdf"]);
    expect(useStore.getState().pendingSelect).toBe("A:\\dest\\doc.pdf");
    expect(useStore.getState().pendingSelectMore).toEqual([]);
  });

  it("does not overwrite destination selection for a same-folder copy", () => {
    const dir = "A:\\src";
    const sources = ["A:\\src\\doc.pdf"];
    useStore.setState({
      specs: {
        9: { sources, destDir: dir, op: "copy", conflict: "ask", skipIdentical: false },
      },
    });

    useStore.getState().onProgress(makeDoneProgress(9, "copy", dir, 1));

    expect([...getFolderSelection(dir)]).toEqual([]);
    expect(useStore.getState().pendingSelect).toBeNull();
  });

  it("keeps replaced files selected when conflict policy is replace (single or multiple)", () => {
    const dest = "A:\\dest";
    const sources = ["A:\\src\\one.txt", "A:\\src\\two.txt"];
    useStore.setState({
      specs: {
        10: { sources, destDir: dest, op: "copy", conflict: "overwrite", skipIdentical: false },
      },
    });

    useStore.getState().onProgress(makeDoneProgress(10, "copy", dest, 2));

    expect([...getFolderSelection(dest)]).toEqual(["one.txt", "two.txt"]);
    expect(useStore.getState().pendingSelect).toBe("A:\\dest\\one.txt");
    expect(useStore.getState().pendingSelectMore).toEqual(["A:\\dest\\two.txt"]);
  });
});
