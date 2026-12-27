// Give the fixture its own package scope so self-references can't mask missing
// files in the npm archive. Keep the existing relative path to hello/pkg.
import { execFileSync } from "node:child_process";
import { copyFile, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";

const root = await mkdtemp("./.consumer-");
const fixture = join(root, "fixture.ts");
const npm = (...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args], {
  encoding: "utf8",
});

try {
  const [{ filename }] = JSON.parse(npm("pack", "--json", "--pack-destination", root));
  await writeFile(join(root, "package.json"), '{"private":true,"type":"module"}');
  npm("install", "--prefix", root, "--no-audit", "--no-fund", "--ignore-scripts",
    "--no-save", join(root, filename));
  await copyFile("adapters/fixture.ts", fixture);
  execFileSync(process.execPath, ["node_modules/typescript/bin/tsc", "--noEmit",
    "--strict", "--module", "nodenext", "--target", "esnext", fixture], { stdio: "inherit" });
  execFileSync(process.execPath, ["adapters/check.mjs", fixture], { stdio: "inherit" });
} finally {
  await rm(root, { recursive: true, force: true });
}
