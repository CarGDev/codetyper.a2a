import { Snapshot } from "../interfaces/panel.interface";

export const EMPTY: Snapshot = {
  dispatcher: false,
  tasks: [],
  progress: { done: 0, total: 0 },
  today: { tokens_in: 0, tokens_out: 0, cost_usd: 0 },
};

export const OPEN = ["submitted", "working", "input-required", "auth-required"];
