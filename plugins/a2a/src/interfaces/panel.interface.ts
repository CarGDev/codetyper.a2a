export interface Question {
  text: string;
  options: string[];
}

export interface Task {
  id: string;
  short: string;
  context: string;
  from: string;
  to: string;
  state: string;
  updated_at: string;
  directory: string | null;
  question: Question | null;
  hop_capped: boolean;
  /** Last lines of the running headless turn (absent for opencode runs, which write no log). */
  log?: string[];
}

export interface Snapshot {
  dispatcher: boolean;
  tasks: Task[];
  progress: { done: number; total: number };
  today: { tokens_in: number; tokens_out: number; cost_usd: number };
  /** Results waiting for an orchestrator session (absent in an older `oc status --json`). */
  pending?: { waiting: number };
}
