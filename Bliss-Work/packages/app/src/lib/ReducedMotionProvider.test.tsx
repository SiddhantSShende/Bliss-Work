/** A-11: framer-motion is told to honour the OS "reduce motion" setting for every motion element under the app root. */
import { render } from "@testing-library/react";
import { useContext } from "react";
import { MotionConfigContext } from "framer-motion";
import { describe, expect, it } from "vitest";
import { ReducedMotionProvider } from "./ReducedMotionProvider";
import { readFileSync } from "node:fs";
import { join } from "node:path";

function Probe({ out }: { out: { value?: string } }) {
  out.value = useContext(MotionConfigContext).reducedMotion;
  return null;
}

describe("ReducedMotionProvider", () => {
  it("sets reducedMotion to 'user' for descendants", () => {
    const out: { value?: string } = {};
    render(
      <ReducedMotionProvider>
        <Probe out={out} />
      </ReducedMotionProvider>,
    );
    expect(out.value).toBe("user");
  });

  it("is mounted around the application tree in App.tsx", () => {
    const src = readFileSync(join(process.cwd(), "src/App.tsx"), "utf8");
    expect(src).toMatch(/<ReducedMotionProvider>/);
  });
});
