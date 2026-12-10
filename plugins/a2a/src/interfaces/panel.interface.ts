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
  log?: string[];
}

export interface Snapshot {
  dispatcher: boolean;
  tasks: Task[];
  progress: { done: number; total: number };
  today: { tokens_in: number; tokens_out: number; cost_usd: number };
  pending?: { waiting: number };
}

export interface InitialState {
  submitted: string;
  working: string;
  "input-required": string;
  "auth-required": string;
  completed: string;
  failed: string;
  canceled: string;
  rejected: string;
}
