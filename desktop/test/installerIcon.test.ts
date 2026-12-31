import { describe, expect, it } from "vitest";
import pkg from "../package.json";
import conf from "../src-tauri/tauri.conf.json";

// Imported, not read with node:fs: the public repository type-checks this
// folder without Node's types.
describe("the Windows installer", () => {
  it("carries Clipy's icon instead of the NSIS globe", () => {
    const { bundle } = conf;
    // `pnpm tauri:icon` writes it before every Windows build, from app-icon.svg.
    expect(bundle.windows.nsis.installerIcon).toBe("icons/icon.ico");
    expect(bundle.icon).toContain(bundle.windows.nsis.installerIcon);
    expect(pkg.scripts["tauri:icon"]).toContain("tauri icon src-tauri/app-icon.svg");
  });
});
