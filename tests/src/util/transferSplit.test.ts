import { describe, expect, it } from "vitest";
import { computeTransferTimeSplit } from "../../../src/util/transferSplit";

describe("computeTransferTimeSplit", () => {
  it("reports metadata-bound measured splits accurately when small files dominate", () => {
    const split = computeTransferTimeSplit({
      overheadShare: 0.2,
      dataSecs: 0.5,
      metaSecs: 4.5,
      metaBreakdown: { dirsSecs: 0.5, openCloseSecs: 3.5, attrsSecs: 0.5 },
      timeSplitMeasured: true,
    });
    expect(split.measured).toBe(true);
    expect(split.dataPct).toBe(10);
    expect(split.metaPct).toBe(90);
    expect(split.dataPct + split.metaPct).toBe(100);
    expect(split.metadataBound).toBe(true);
    expect(split.summary).toContain("10% file data");
    expect(split.summary).toContain("90% file metadata");
    expect(split.breakdown).toContain("Folders 500 ms");
    expect(split.breakdown).toContain("Open/close/stat 3.5 s");
    expect(split.breakdown).toContain("Attributes 500 ms");
  });

  it("reports data-bound measured splits accurately for large payloads", () => {
    const split = computeTransferTimeSplit({
      overheadShare: 0.5,
      dataSecs: 9.2,
      metaSecs: 0.8,
      metaBreakdown: { dirsSecs: 0.05, openCloseSecs: 0.65, attrsSecs: 0.1 },
      timeSplitMeasured: true,
    });
    expect(split.measured).toBe(true);
    expect(split.dataPct).toBe(92);
    expect(split.metaPct).toBe(8);
    expect(split.metadataBound).toBe(false);
  });

  it("falls back to overheadShare estimate before real measurements arrive", () => {
    const split = computeTransferTimeSplit({
      overheadShare: 0.65,
      dataSecs: 0,
      metaSecs: 0,
      timeSplitMeasured: false,
    });
    expect(split.measured).toBe(false);
    expect(split.dataPct).toBe(35);
    expect(split.metaPct).toBe(65);
    expect(split.summary).toContain("estimated");
    expect(split.breakdown).toBeNull();
  });
});
