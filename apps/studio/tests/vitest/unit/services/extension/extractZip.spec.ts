import { afterEach, beforeEach, describe, expect, it } from "vitest";
import fs from "fs";
import os from "os";
import path from "path";
import JSZip from "jszip";
import { extractZip } from "@/services/extension/extractZip";

describe("extractZip", () => {
  let root: string;
  let target: string;

  beforeEach(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), "selisik-extract-zip-"));
    target = path.join(root, "target");
  });

  afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

  async function writeZip(fill: (zip: JSZip) => void) {
    const zip = new JSZip();
    fill(zip);
    const file = path.join(root, "archive.zip");
    fs.writeFileSync(file, await zip.generateAsync({ type: "nodebuffer", platform: "UNIX" }));
    return file;
  }

  it("extracts files and folders", async () => {
    const zip = await writeZip((z) => {
      z.file("manifest.json", "{}");
      z.file("dist/index.html", "<p>hi</p>");
    });

    await extractZip(zip, target);

    expect(fs.readFileSync(path.join(target, "manifest.json"), "utf8")).toBe("{}");
    expect(fs.readFileSync(path.join(target, "dist/index.html"), "utf8")).toBe("<p>hi</p>");
  });

  it("rejects an archive that writes outside of the folder through a symlink", async () => {
    const outside = path.join(root, "outside.txt");
    fs.writeFileSync(outside, "original");
    const zip = await writeZip((z) => {
      z.file("link", outside, { unixPermissions: 0o120777 });
      z.file("manifest.json", "{}");
    });

    await expect(extractZip(zip, target)).rejects.toThrow("Archive contains a symlink: link");
    expect(fs.existsSync(path.join(target, "link"))).toBe(false);
    expect(fs.readFileSync(outside, "utf8")).toBe("original");
  });
});
