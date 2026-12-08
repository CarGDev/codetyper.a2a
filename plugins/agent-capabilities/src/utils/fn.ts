import { Effect, AgentInfo } from "../interfaces/types";
import { TOOL_ALIAS } from "../constants";

export const resolveEffect = (
  agent: AgentInfo | undefined,
  action: string,
): Effect => {
  let effect: Effect = "allow";

  if (agent?.tools) {
    for (const [toolName, enabled] of Object.entries(agent.tools)) {
      if (TOOL_ALIAS[toolName] === action && enabled === false) {
        effect = "deny";
      }
    }
  }

  if (agent?.permissions?.length) {
    for (const rule of agent.permissions) {
      if (rule.action === action || rule.action === "*") {
        effect = rule.effect;
      }
    }
  }

  return effect;
};
