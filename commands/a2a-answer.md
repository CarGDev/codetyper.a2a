---
description: Answer an agent's question in your own words; with no text, show what is waiting.
agent: orchestrator
---

Answer a blocked A2A task. You normally do not need this command: answer in the orchestrator chat instead.

Arguments: `$ARGUMENTS`

1. Call `a2a_inbox {agent:"orchestrator", as:"requester", directory:"<project cwd>"}` and keep the tasks that are
   `input-required`.
2. `$ARGUMENTS` is the user's answer, in their own words. It needs no task id and no option number: an explanation,
   a new constraint or "use the default" are all answers.
   - One task is waiting: send the whole text with
     `a2a_send_message {from:"orchestrator", taskId:"<id>", text:"<the user's words, VERBATIM>"}`.
   - Several are waiting: send it to the task it names or clearly answers; if that is not clear, show the questions
     and ask which one it is for.
     A requester reply re-opens the task for its agent.
3. With no `$ARGUMENTS`: show each waiting task with its whole question, every option and the suggested default,
   then stop. The user may reply in plain text.

Never answer a question on the user's behalf here. Never pick an option the user did not name; "use the default"
names it. Add nothing to the user's words except the task they belong to.
The single chat-token rule does not apply here: you are talking to the USER, so answer in full sentences.
