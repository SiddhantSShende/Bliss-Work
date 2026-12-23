import type { ReactNode } from "react";
import { MotionConfig } from "framer-motion";

/**
 * framer-motion does not look at `prefers-reduced-motion` by itself: unless told, every `motion.*`
 * element animates its transforms for a user who has asked the OS for less motion (A-11 / WCAG
 * 2.3.3). `reducedMotion="user"` makes all of them skip transform/layout animation when the OS
 * setting is on, while opacity fades (not vestibular triggers) still run. Mounted once at the app
 * root; the CSS keyframes in theme.css and the Tailwind pulse/ping/bounce utilities have their own
 * `prefers-reduced-motion` guards.
 */
export function ReducedMotionProvider({ children }: { children: ReactNode }) {
  return <MotionConfig reducedMotion="user">{children}</MotionConfig>;
}
