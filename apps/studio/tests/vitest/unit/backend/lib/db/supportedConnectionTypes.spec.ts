import { describe, it, expect } from "vitest";
import { supportedConnectionTypes } from "@/backend/lib/db/client";
import { SupportedConnectionTypeValues, SupportedConnectionTypes } from "@/lib/db/types";

describe("supported connection types", () => {
  it("offers exactly the engines that have a driver", () => {
    expect([...SupportedConnectionTypeValues].sort()).toEqual([...supportedConnectionTypes].sort());
  });

  it("has a display name for every supported engine", () => {
    expect(SupportedConnectionTypes.map((t) => t.value).sort()).toEqual([...supportedConnectionTypes].sort());
  });
});
