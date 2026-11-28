interface Secrets {
  ANTHROPIC_API_KEY: string;
}
interface Env extends Secrets {}
declare namespace Cloudflare {
  interface Env extends Secrets {}
}
