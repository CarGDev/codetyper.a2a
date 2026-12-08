export type Effect = "allow" | "ask" | "deny";

export type PermissionRule = {
  action: string;
  resource: string;
  effect: Effect;
};

export type AgentInfo = {
  id?: string;
  name?: string;
  tools?: Record<string, boolean>;
  permissions?: PermissionRule[];
};
