import { showEmail } from "./frame.ts";

const host = document.getElementById("email");
if (host) showEmail(host, "<p>Nothing selected.</p>");
