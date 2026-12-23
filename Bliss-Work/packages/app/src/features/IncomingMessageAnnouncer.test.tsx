// @vitest-environment jsdom
/** A-08: new incoming chat messages are announced through a polite log; history, own, pending and prepended messages are not. */
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { IncomingMessageAnnouncer, type AnnounceableMessage } from "./IncomingMessageAnnouncer";

const msg = (id: string, over: Partial<AnnounceableMessage> = {}): AnnounceableMessage => ({
  id,
  senderId: "peer",
  senderName: "Asha",
  body: `body ${id}`,
  ...over,
});

const ui = (messages: AnnounceableMessage[], threadId = "t1") => (
  <IncomingMessageAnnouncer threadId={threadId} messages={messages} meId="me" />
);
const log = () => screen.getByRole("log");

describe("IncomingMessageAnnouncer", () => {
  it("is a polite, additions-only log that is not visible on screen", () => {
    render(ui([msg("a")]));
    expect(log()).toHaveAttribute("aria-live", "polite");
    expect(log()).toHaveAttribute("aria-relevant", "additions");
    expect(log()).toHaveClass("sr-only");
  });

  it("does not announce history present on first render", () => {
    render(ui([msg("a"), msg("b")]));
    expect(log()).toBeEmptyDOMElement();
  });

  it("does not announce history that arrives after an empty (loading) first render", () => {
    const { rerender } = render(ui([]));
    rerender(ui([msg("a"), msg("b"), msg("c")]));
    expect(log()).toBeEmptyDOMElement();
  });

  it("announces a newly appended message from someone else, with the sender", () => {
    const base = [msg("a")];
    const { rerender } = render(ui(base));
    rerender(ui([...base, msg("b", { body: "Lunch at one?" })]));
    expect(log()).toHaveTextContent("Asha");
    expect(log()).toHaveTextContent("Lunch at one?");
    expect(log().querySelectorAll("p")).toHaveLength(1);
  });

  it("does not announce the user's own message, a pending send, a deleted tombstone or a system notice", () => {
    const base = [msg("a")];
    const { rerender } = render(ui(base));
    rerender(
      ui([
        ...base,
        msg("m1", { senderId: "me", body: "mine" }),
        msg("m2", { pending: true, body: "pending" }),
        msg("m3", { deletedForAll: true, body: "gone" }),
        msg("m4", { kind: "call_missed", body: "missed call" }),
      ]),
    );
    expect(log()).toBeEmptyDOMElement();
  });

  it("does not announce older history prepended above the existing messages", () => {
    const base = [msg("b"), msg("c")];
    const { rerender } = render(ui(base));
    rerender(ui([msg("x"), msg("y"), ...base]));
    expect(log()).toBeEmptyDOMElement();
  });

  it("does not announce a burst when the whole list is replaced", () => {
    const { rerender } = render(ui([msg("a"), msg("b")]));
    rerender(ui([msg("p"), msg("q"), msg("r")]));
    expect(log()).toBeEmptyDOMElement();
  });

  it("switching conversation adopts the new history silently and clears old announcements", () => {
    const { rerender } = render(ui([msg("a")], "t1"));
    rerender(ui([msg("a"), msg("b")], "t1"));
    expect(log().querySelectorAll("p")).toHaveLength(1);
    rerender(ui([msg("z1"), msg("z2")], "t2"));
    expect(log()).toBeEmptyDOMElement();
    rerender(ui([msg("z1"), msg("z2"), msg("z3", { body: "hello again" })], "t2"));
    expect(log()).toHaveTextContent("hello again");
  });

  it("keeps only the latest few lines so the log cannot grow without bound", () => {
    let list = [msg("a")];
    const { rerender } = render(ui(list));
    for (const id of ["b", "c", "d", "e", "f"]) {
      list = [...list, msg(id)];
      rerender(ui(list));
    }
    expect(log().querySelectorAll("p")).toHaveLength(3);
  });
});
