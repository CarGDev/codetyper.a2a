---
description: Show the questions agents are waiting on and send the answer you name.
agent: orchestrator
---

Answer a blocked A2A task.

Arguments: `$ARGUMENTS`

1. Call `a2a_inbox {agent:"orchestrator", as:"requester", directory:"<project cwd>"}` and keep the tasks that are
   `input-required`.
2. Show each one: task id, then its blocking question with every numbered option and the suggested default,
   copied VERBATIM. Do not summarise or reword them.
3. If `$ARGUMENTS` names a task id and an option number or text, reply with
   `a2a_send_message {from:"orchestrator", taskId:"<id>", text:"<the user's choice>"}`. A requester reply
   re-opens the task for its agent.
4. If no task or no option is named, stop after step 2 and ask which one.

Never answer a question on the user's behalf. Never pick an option the user did not name, not even the default.
The single chat-token rule does not apply here: you are talking to the USER, so answer in full sentences.
