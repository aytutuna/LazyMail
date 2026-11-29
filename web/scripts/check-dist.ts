import { readdirSync, readFileSync } from "node:fs";

// The pages load nothing from outside the app.
const REMOTE = /\b(https?|wss?|ftp):\/\//i;

let bad = 0;
for (const name of readdirSync("dist")) {
  if (REMOTE.test(readFileSync(`dist/${name}`, "utf8"))) {
    console.error(`dist/${name} holds a remote address`);
    bad++;
  }
}
process.exit(bad === 0 ? 0 : 1);
