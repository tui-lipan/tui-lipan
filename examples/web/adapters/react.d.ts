import type { ReactElement } from "react";
import type { TerminalProps, WebHandle } from "./mount.js";

export type { TerminalProps, WebHandle };
export function LipanTerminal<H extends WebHandle>(props: TerminalProps<H>): ReactElement;
