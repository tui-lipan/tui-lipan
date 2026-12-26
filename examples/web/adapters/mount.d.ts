import type { Terminal } from "@xterm/xterm";

export interface WebHandle {
  free(): void;
  resize(cols: number, rows: number): void;
  on_key_down(event: KeyboardEvent): void;
  on_mouse?(x: number, y: number, button: number, phase: number,
    wheel: boolean, shift: boolean, alt: boolean, ctrl: boolean): void;
  prime_clipboard_text?(text: string): void;
}

export interface TerminalProps<H extends WebHandle> {
  handle: new (term: Terminal, cols: number, rows: number) => H;
  className?: string;
  /** Apply current props to a live handle. The adapter owns free(). */
  update?: (app: H) => void;
}
