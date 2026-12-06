---
description: Let a context that hit the hop cap run another round of agent hand-offs.
agent: orchestrator
---

Continue a hop-capped context.

Arguments: `$ARGUMENTS`

1. The context is the one named in `$ARGUMENTS`. If none is given, run `oc status` in the project directory
   and take the context of the newest task marked HOP-CAPPED. If there is none, say so and stop.
2. Run `oc continue <contextId>` with that context id.
3. Report the result: which context, and the new allowance that `oc continue` prints.

Run nothing else. The single chat-token rule does not apply here: you are talking to the USER, so answer in
full sentences.
