import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readdirSync } from "node:fs";
execFileSync(
  "cargo",
  ["build", "--release", "--locked", "--manifest-path", "kev/Cargo.toml"],
  { stdio: "inherit" },
);
for (const build of ["release", "debug"]) {
  const dest = "src-tauri/target/" + build + "/kev";
  mkdirSync(dest, { recursive: true });
  for (const file of readdirSync("kev/target/release"))
    if (file === "prism-kev.exe" || file.endsWith(".dll"))
      copyFileSync("kev/target/release/" + file, dest + "/" + file);
}
