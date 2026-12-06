### Report back (mandatory)
Finish every A2A task with `a2a_update_task {id, agent, state, text, artifact}`; never only in your own tab, never leave it `working`.
- STATUS: completed | failed | input-required.
- SUMMARY: at most 8 lines - outcome, not transcript.
- FILES: path:line per changed or cited location.
- EVIDENCE: `command`: one-line result (say "not run" when a check was not run).
- BLOCKERS: none, or numbered options with a default. A blocking choice from a tool or provider is relayed complete: every question, label, description and allowed answer.
- Lease: after claiming, call `a2a_heartbeat_task {id, agent}` about every 15 s while you work; stop when you ask a question (`input-required`) or finish.
- Chat reply: exactly one lowercase token, `send` | `updated` | `done` | `failed`, and nothing else; everything else via A2A (`a2a_update_task`, artifacts).
Deliverable in the artifact. Delegate with your own name as `from`; never loop (stop after two failures); no secrets.
