// Keep license notices with generated Worker artifacts, not in the public UI.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
const { packages } = JSON.parse(readFileSync("package-lock.json", "utf8"));
const notices = new Map();
for (const [dir, pkg] of Object.entries(packages)) {
  if (!dir || pkg.dev) continue;
  const files = readdirSync(dir).filter(file => /^(license|copyrightnotice)(\.[a-z]+)?$/i.test(file));
  if (!files.length) throw new Error("Missing license in " + dir);
  const text = files.map(file => readFileSync(dir + "/" + file, "utf8").trim()).join("\n");
  const deps = notices.get(text) ?? [];
  deps.push(dir.split("node_modules/").pop() + "@" + pkg.version);
  notices.set(text, deps);
}
writeFileSync("cloud/build/worker-NOTICES.txt",
  Array.from(notices, ([text, deps]) => deps.join(", ") + "\n\n" + text + "\n").join("\n---\n\n"));
