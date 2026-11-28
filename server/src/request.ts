export interface Message {
  role: "user" | "assistant";
  text: string;
}

export interface Complete {
  task: string;
  system: string;
  messages: Message[];
  schema?: Record<string, unknown>;
  maxOutput: number;
}

export const MAX_BODY = 256 * 1024;
const MAX_OUTPUT = 16_384;
const MAX_MESSAGES = 200;
const TASK = /^[a-z][a-z0-9_]{0,31}$/;

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

// Returns the request, or a short reason it is not one. The reasons never repeat any of the input.
export function parse(raw: string): Complete | string {
  let body: unknown;
  try {
    body = JSON.parse(raw);
  } catch {
    return "the body is not JSON";
  }
  if (!isObject(body)) return "the body is not an object";
  const { task, system, messages, schema, max_output_tokens: maxOutput } = body;
  if (typeof task !== "string" || !TASK.test(task)) return "task is missing or not a short lowercase name";
  if (typeof system !== "string") return "system is missing";
  if (!Array.isArray(messages) || messages.length === 0 || messages.length > MAX_MESSAGES) return "messages is missing or too long";
  const list: Message[] = [];
  for (const m of messages) {
    if (!isObject(m) || (m.role !== "user" && m.role !== "assistant") || typeof m.text !== "string") return "a message is not role and text";
    list.push({ role: m.role, text: m.text });
  }
  if (list[list.length - 1].role !== "user") return "the last message must be from the user";
  if (schema !== undefined && schema !== null && !isObject(schema)) return "schema is not an object";
  if (typeof maxOutput !== "number" || !Number.isInteger(maxOutput) || maxOutput < 1 || maxOutput > MAX_OUTPUT) return "max_output_tokens is out of range";
  return { task, system, messages: list, schema: isObject(schema) ? schema : undefined, maxOutput };
}

// A generous upper bound on the prompt's tokens, for reserving money before the real count is known.
export function estimateInput(r: Complete): number {
  const enc = new TextEncoder();
  let bytes = enc.encode(r.system).length;
  for (const m of r.messages) bytes += enc.encode(m.text).length;
  if (r.schema) bytes += enc.encode(JSON.stringify(r.schema)).length;
  return Math.ceil(bytes / 2) + 64;
}
