import { Plugin } from "@opencode/plugin/tui";
import { createMemo, createResource, For, Show } from "solid-js";
import { AgentInfo } from "./interfaces/types";
import { ACTIONS, EFFECT_MARK } from "./constants";
import { resolveEffect } from "./utils/fn";

export default Plugin.define({
  id: "agent-capabilities",
  setup(context: any) {
    const dispose = context.ui.slot({
      append: "sidebar.content",
      render: ({ sessionID }: any) => {
        const agentID = createMemo(
          () => context.data.session.get(sessionID)?.agent,
        );

        const [agent] = createResource(agentID, async (id) => {
          const result = await context.client.agent.get({ agentID: id });
          return result.data as AgentInfo;
        });

        return (
          <Show when={agent()}>
            {(a) => (
              <box>
                <text>
                  <b>Agent capabilities</b>
                </text>
                <text>{a().id ?? a().name ?? agentID()}</text>
                <For each={ACTIONS}>
                  {(item) => (
                    <text>
                      {EFFECT_MARK[resolveEffect(a(), item.action)]}{" "}
                      {item.label}
                    </text>
                  )}
                </For>
              </box>
            )}
          </Show>
        );
      },
    });
    return () => dispose();
  },
});
