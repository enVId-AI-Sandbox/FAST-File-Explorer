/** Performance-scaled UI animation tokens and resolver.
 * Keeps every built-in animation strictly GPU-composited (`transform` / `opacity`)
 * while scaling frame pacing and curves cleanly across hardware performance tiers. */

export type AnimationTier = "rough" | "balanced" | "smooth" | "expressive";
export type AnimationLevelPref = "auto" | AnimationTier;

export interface AnimationConfig {
  motion: "on" | "off";
  tier: AnimationTier;
  vars: Record<"--anim-select" | "--anim-fast" | "--anim-mid" | "--anim-slow" | "--anim-ease" | "--anim-spring", string>;
}

const TIER_VARS: Record<AnimationTier, AnimationConfig["vars"]> = {
  rough: {
    "--anim-select": "36ms",
    "--anim-fast": "55ms",
    "--anim-mid": "85ms",
    "--anim-slow": "110ms",
    "--anim-ease": "steps(2, end)",
    "--anim-spring": "steps(3, end)",
  },
  balanced: {
    "--anim-select": "44ms",
    "--anim-fast": "68ms",
    "--anim-mid": "100ms",
    "--anim-slow": "135ms",
    "--anim-ease": "cubic-bezier(0.4, 0, 0.2, 1)",
    "--anim-spring": "cubic-bezier(0.4, 0, 0.15, 1)",
  },
  smooth: {
    "--anim-select": "50ms",
    "--anim-fast": "78ms",
    "--anim-mid": "115ms",
    "--anim-slow": "155ms",
    "--anim-ease": "cubic-bezier(0.4, 0, 0.2, 1)",
    "--anim-spring": "cubic-bezier(0.35, 0, 0.15, 1.04)",
  },
  expressive: {
    "--anim-select": "56ms",
    "--anim-fast": "90ms",
    "--anim-mid": "130ms",
    "--anim-slow": "175ms",
    "--anim-ease": "cubic-bezier(0.4, 0, 0.18, 1)",
    "--anim-spring": "cubic-bezier(0.32, 0, 0.16, 1.08)",
  },
};

const OFF_VARS: AnimationConfig["vars"] = {
  "--anim-select": "0ms",
  "--anim-fast": "0ms",
  "--anim-mid": "0ms",
  "--anim-slow": "0ms",
  "--anim-ease": "linear",
  "--anim-spring": "linear",
};

/** Resolve which animation tier should drive frame curves and durations. */
export function resolveAnimationTier(levelPref: string, budgetIntensity: number): AnimationTier {
  if (levelPref === "rough" || levelPref === "balanced" || levelPref === "smooth" || levelPref === "expressive") {
    return levelPref;
  }
  const intensity = Number.isFinite(budgetIntensity) ? Math.max(0, Math.min(100, budgetIntensity)) : 50;
  if (intensity <= 20) return "rough";
  if (intensity <= 45) return "balanced";
  if (intensity <= 80) return "smooth";
  return "expressive";
}

/** Resolve DOM attributes and CSS custom properties for UI animations. */
export function resolveAnimationConfig(
  animationsOn: boolean,
  levelPref: string,
  budgetIntensity: number,
  onBattery = false,
  lowBattery = false,
): AnimationConfig {
  if (!animationsOn || lowBattery) {
    return { motion: "off", tier: "rough", vars: OFF_VARS };
  }
  const effectiveIntensity = onBattery ? Math.min(budgetIntensity, 20) : budgetIntensity;
  const tier = resolveAnimationTier(levelPref, effectiveIntensity);
  return {
    motion: "on",
    tier,
    vars: TIER_VARS[tier],
  };
}
