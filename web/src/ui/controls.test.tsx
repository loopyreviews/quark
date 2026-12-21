import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Avatar } from "./controls.tsx";

const avatar = (c: HTMLElement) => c.querySelector(".avatar") as HTMLElement;
const img = (c: HTMLElement) => c.querySelector("img.avatar-img") as HTMLImageElement | null;

describe("Avatar", () => {
  it("shows initials on a colour without a picture", () => {
    const { container } = render(<Avatar name="Ada Lovelace" seed="ada" />);
    expect(avatar(container).textContent).toBe("AL");
    expect(avatar(container).style.background).not.toBe("");
    expect(img(container)).toBeNull();
  });

  it("keeps the initials until the picture has loaded, then shows only the picture", () => {
    const { container } = render(<Avatar name="Grace" seed="grace" src="/api/v1/users/grace/avatar?v=1" />);
    expect(avatar(container).textContent).toBe("G");
    expect(avatar(container).classList.contains("has-picture")).toBe(false);
    expect(img(container)?.getAttribute("src")).toBe("/api/v1/users/grace/avatar?v=1");

    fireEvent.load(img(container)!);
    expect(avatar(container).classList.contains("has-picture")).toBe(true);
    expect(avatar(container).textContent).toBe("");
    expect(avatar(container).style.background).toBe("");
  });

  it("falls back to the initials when the picture fails", () => {
    const { container } = render(<Avatar name="Linus" seed="linus" src="/missing" />);
    fireEvent.error(img(container)!);
    expect(img(container)).toBeNull();
    expect(avatar(container).textContent).toBe("L");
    expect(avatar(container).classList.contains("has-picture")).toBe(false);
  });

  it("starts over for a new picture", () => {
    const { container, rerender } = render(<Avatar name="Grace" seed="grace" src="/a" />);
    fireEvent.load(img(container)!);
    rerender(<Avatar name="Grace" seed="grace" src="/b" />);
    // The new picture is loading: the initials are back until it arrives.
    expect(avatar(container).classList.contains("has-picture")).toBe(false);
    expect(avatar(container).textContent).toBe("G");
    fireEvent.error(img(container)!);
    rerender(<Avatar name="Grace" seed="grace" src="/c" />);
    expect(img(container)?.getAttribute("src")).toBe("/c");
  });

  it("is hidden from assistive technology, beside the name it stands for", () => {
    const { container } = render(<Avatar name="Ada" src="/a" />);
    expect(avatar(container).getAttribute("aria-hidden")).toBe("true");
    expect(img(container)?.getAttribute("alt")).toBe("");
  });
});
