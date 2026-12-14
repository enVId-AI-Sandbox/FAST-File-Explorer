import { emitStrictErrorLog } from "./strictConsole";

/** Runs `fn` and logs any thrown error via `[STRICT-ERROR]` before rethrowing. */
export function runStrict<T>(context: string, fn: () => T): T {
  try {
    return fn();
  } catch (err) {
    emitStrictErrorLog(`${context}: ${err instanceof Error ? err.stack ?? err.message : String(err)}`);
    throw err;
  }
}

/** Measures `fn` and fails loudly with a `[STRICT-ERROR]` log if it throws or exceeds `maxMs`. */
export function assertPerformanceTarget<T>(context: string, maxMs: number, fn: () => T): T {
  const t0 = performance.now();
  const value = runStrict(context, fn);
  const elapsed = performance.now() - t0;
  if (elapsed > maxMs) {
    const msg = `${context}: elapsed ${elapsed.toFixed(2)}ms exceeded strict budget ${maxMs}ms`;
    emitStrictErrorLog(msg);
    throw new Error(msg);
  }
  return value;
}

/** Asserts that `fn` does not exceed `maxHeapDeltaMb` of live heap growth and logs on failure. */
export function assertMemoryCeiling<T>(context: string, maxHeapDeltaMb: number, fn: () => T): T {
  const proc = (globalThis as { process?: { memoryUsage?: () => { heapUsed: number } } }).process;
  const before = proc?.memoryUsage?.().heapUsed ?? 0;
  const value = runStrict(context, fn);
  const after = proc?.memoryUsage?.().heapUsed ?? 0;
  const deltaMb = Math.max(0, after - before) / (1024 * 1024);
  if (proc?.memoryUsage && deltaMb > maxHeapDeltaMb) {
    const msg = `${context}: heap delta ${deltaMb.toFixed(2)} MB exceeded budget ${maxHeapDeltaMb} MB`;
    emitStrictErrorLog(msg);
    throw new Error(msg);
  }
  return value;
}
