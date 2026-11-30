import { readdirSync, readFileSync } from "node:fs";
import { holdsRemoteAddress } from "./remote.ts";

// The pages load nothing from outside the app.
let bad = 0;
for (const name of readdirSync("dist")) {
  if (holdsRemoteAddress(readFileSync(`dist/${name}`, "utf8"))) {
    console.error(`dist/${name} holds a remote address`);
    bad++;
  }
}
process.exit(bad === 0 ? 0 : 1);
