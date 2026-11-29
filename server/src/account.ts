// What this Worker uses of the shared Lazy account service, over the ACCOUNT service binding.
// These are the methods of AccountRpc in the relay Worker (aytutuna/LazyKit relay/src/account/rpc.ts).
export interface Checked {
  account: string;
  session: string;
  app: string;
  device: string;
  fresh: boolean;
}

export interface Entitlements {
  // Paid-until times, Unix milliseconds.
  relay?: number;
  alazy?: number;
}

export interface AccountPort {
  session(authorization: string | null): Promise<Checked | undefined>;
  alive(account: string, session: string): Promise<boolean>;
  entitlements(account: string): Promise<Entitlements>;
}

export const APP = "alazy";
