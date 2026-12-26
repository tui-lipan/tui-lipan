declare const element: unique symbol;
export interface Element { readonly [element]: true }
export type Component = () => Element;
export type Effect = void | { readonly focus: string } | { readonly quit: true };

export function focus(id: string): { readonly focus: string };
export function quit(): { readonly quit: true };
export class BridgeError extends Error {}

export interface StackOptions {
  gap?: number;
  padding?: number;
  border?: boolean;
}
export interface InputOptions {
  onSubmit?: (value: string) => Effect;
  placeholder?: string;
  masked?: boolean;
  disabled?: boolean;
}
export interface SliderOptions {
  min?: number;
  max?: number;
  step?: number;
  disabled?: boolean;
}

export function column(children: readonly Element[], options?: StackOptions): Element;
export function row(children: readonly Element[], options?: StackOptions): Element;
export function text(value: string, options?: { bold?: boolean; color?: string }): Element;
export function button(id: string, label: string, onPress: () => Effect,
  options?: { disabled?: boolean }): Element;
export function checkbox(id: string, label: string, checked: boolean,
  onToggle: (checked: boolean) => Effect, options?: { disabled?: boolean }): Element;
export function tabs(id: string, label: string, items: readonly string[], selected: string,
  onSelect: (selected: string) => Effect, options?: { disabled?: boolean }): Element;
export function slider(id: string, label: string, value: number,
  onChange: (value: number) => Effect, options?: SliderOptions): Element;
export function inputField(id: string, label: string, value: string,
  onChange: (value: string) => Effect, options?: InputOptions): Element;

export interface Control {
  readonly id: string;
  readonly role: "button" | "checkbox" | "textbox" | "slider" | "tablist";
  readonly value?: string | number;
  readonly name: string;
  readonly enabled: boolean;
  readonly focused: boolean;
  readonly checked: boolean | null;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}
export interface Frame {
  readonly width: number;
  readonly height: number;
  readonly text: string;
  readonly ansi: string;
  readonly controls: readonly Control[];
  control(id: string): Control;
}

export function run(view: Component): Promise<void>;
export function render(view: Component, width?: number, height?: number): Promise<Frame>;
export class Session {
  private constructor();
  static open(view: Component, width?: number, height?: number): Promise<Session>;
  readonly frame: Frame;
  readonly closed: boolean;
  focus(id: string): Promise<Frame>;
  click(id: string): Promise<Frame>;
  hover(id: string): Promise<Frame>;
  key(key: string): Promise<Frame>;
  typeText(text: string): Promise<Frame>;
  resize(width: number, height: number): Promise<Frame>;
  close(): Promise<void>;
}
