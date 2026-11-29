import { writeFileSync } from "node:fs";
import { viewerPolicy } from "../src/policy.ts";

// The host serves this as the viewer's response header and adds the image
// hosts the person allowed to its img-src.
writeFileSync("dist/viewer.csp", viewerPolicy() + "\n");
