// Dedicated Web Worker thread for sorting, filtering, and facet extraction on large listings
// so main-thread scrolling, clicking, tab switching, and minimizing never block behind list recomputation.

import { runListingPipelineSync, type ListingPipelineInput } from "../util/listingPipeline";

self.addEventListener("message", (event: MessageEvent<ListingPipelineInput>) => {
  const result = runListingPipelineSync(event.data);
  self.postMessage(result);
});
