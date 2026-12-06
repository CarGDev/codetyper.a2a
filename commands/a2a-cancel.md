---
description: Cancel an A2A task by id, or list the open tasks when no id is given.
agent: orchestrator
---

Cancel an A2A task.

Arguments: `$ARGUMENTS`

- With a task id in `$ARGUMENTS`: say in one line which task you are cancelling, then call
  `a2a_cancel_task {id:"<id>", agent:"orchestrator", reason:"cancelled by the user"}`. Ask nothing else, and
  report whether the hub accepted it.
- With no id: call `a2a_list_tasks` for this project, list the open tasks (id, agent, state) and stop.
  Do not cancel anything the user did not name.

The single chat-token rule does not apply here: you are talking to the USER, so answer in full sentences.
