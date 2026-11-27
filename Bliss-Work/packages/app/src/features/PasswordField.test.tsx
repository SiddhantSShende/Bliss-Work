/**
 * The visibility toggle: exactly one button / one icon in either state, the
 * input type follows it, and the field opts out of the browser's native reveal
 * control (the real source of the "two eyes" bug in Edge).
 */
import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PasswordField } from "./PasswordField";

function setup() {
  const { container } = render(<PasswordField value="Abcdef1234!" onChange={() => {}} />);
  const input = container.querySelector("input") as HTMLInputElement;
  return { container, input };
}

describe("PasswordField visibility toggle", () => {
  it("renders one toggle with the Eye icon while hidden", () => {
    const { container, input } = setup();
    const toggle = screen.getByRole("button", { name: /show password/i });
    expect(input.type).toBe("password");
    expect(screen.getAllByRole("button")).toHaveLength(1);
    expect(toggle.querySelectorAll("svg")).toHaveLength(1);
    expect(toggle.querySelector("svg")).toHaveClass("lucide-eye");
    // the only eye-ish icon in the whole field
    expect(container.querySelectorAll("svg.lucide-eye, svg.lucide-eye-off")).toHaveLength(1);
    expect(toggle).toHaveAttribute("aria-pressed", "false");
  });

  it("swaps to EyeOff and type=text when revealed, and back again repeatedly", async () => {
    const user = userEvent.setup();
    const { container, input } = setup();
    for (let i = 0; i < 3; i++) {
      await user.click(screen.getByRole("button", { name: /show password/i }));
      const hide = screen.getByRole("button", { name: /hide password/i });
      expect(input.type).toBe("text");
      expect(hide).toHaveAttribute("aria-pressed", "true");
      expect(hide.querySelector("svg")).toHaveClass("lucide-eye-off");
      expect(container.querySelectorAll("svg.lucide-eye, svg.lucide-eye-off")).toHaveLength(1);

      await user.click(hide);
      expect(input.type).toBe("password");
      expect(screen.getAllByRole("button")).toHaveLength(1);
      expect(container.querySelectorAll("svg.lucide-eye, svg.lucide-eye-off")).toHaveLength(1);
    }
  });

  it("is keyboard operable and opts out of the native reveal control", async () => {
    const user = userEvent.setup();
    const { input } = setup();
    expect(input).toHaveAttribute("data-custom-reveal");
    await user.tab(); // input
    await user.tab(); // toggle
    expect(screen.getByRole("button")).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(input.type).toBe("text");
    await user.keyboard(" ");
    expect(input.type).toBe("password");
  });
});
