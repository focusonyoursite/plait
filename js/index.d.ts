export interface PlaitObservation {
  ok: boolean;
  elapsed_ms: number;
  items: Record<string, Record<string, unknown>>;
  diff: string;
  notes: string[];
  text: string;
}

export class PlaitSession {
  eval(code: string, opts?: { strict?: boolean }): PlaitObservation;
  inspect(): PlaitObservation;
  tx(action: "checkpoint" | "rollback" | "undo" | "reset", tag?: string): string;
  exportBytes(
    format: string,
    opts?: { target?: string; size?: number; bundle?: boolean }
  ): Uint8Array;
  free(): void;
}

export interface PlaitEngine {
  spec(opts?: { gbnf?: boolean }): string;
  specTopic(topic: string): string;
  createSession(): PlaitSession;
}

export function loadPlait(wasmSource?: string | URL | Uint8Array | ArrayBuffer): Promise<PlaitEngine>;
