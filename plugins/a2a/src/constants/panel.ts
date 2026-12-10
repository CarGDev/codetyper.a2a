import { Snapshot } from "../interfaces/panel.interface";

export const EMPTY: Snapshot = {
  dispatcher: false,
  tasks: [],
  progress: { done: 0, total: 0 },
  today: { tokens_in: 0, tokens_out: 0, cost_usd: 0 },
};

export const OPEN = ["submitted", "working", "input-required", "auth-required"];

export const NAMED: Record<string, string> = {
  primary: "#7aa2f7",
  secondary: "#bb9af7",
  accent: "#2ac3de",
  success: "#9ece6a",
  warning: "#e0af68",
  error: "#f7768e",
  info: "#7dcfff",
};

export const PALETTE = [
  "#7aa2f7",
  "#bb9af7",
  "#2ac3de",
  "#9ece6a",
  "#e0af68",
  "#f7768e",
  "#7dcfff",
  "#ff9e64",
];

export const INITIAL_STATE = {
  submitted: "…",
  working: "▶",
  "input-required": "?",
  "auth-required": "?",
  completed: "✓",
  failed: "✗",
  canceled: "–",
  rejected: "–",
};

export const cost = (usd: number): string =>
  `~$${usd.toFixed(usd >= 1 ? 2 : 4)}`;
